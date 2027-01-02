use std::cell::RefCell;
use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::extract::DefaultBodyLimit;
use axum::http::header::CONTENT_TYPE;
use axum::http::{HeaderName, HeaderValue, Method, Request, Uri};
use futures_util::lock::{Mutex, MutexGuard};
use milestones_contracts::SharedKindDto;
use milestones_device::{ObservedOptions, Store, planning};
use milestones_middleware::{Caller, People};
use milestones_planning::Planning;
use milestones_planning::sharing::SavedNames;
use rsauth::vault::{Access, Changes, Header, Keys, RetiredKey, SlotKind};
use tower::ServiceExt;
use uuid::Uuid;

use crate::fault::Fault;
use crate::keys::{Circle, KeyCheck, Ring, Seen, VAULT};
use crate::problem::Problem;
use crate::server::{Api, Call, Payload, Reply, Server};
use crate::share::Action;
use crate::state::State;
use crate::sync::Upload;
use crate::vault;

/// How often a change is repeated when other devices are faster.
const ATTEMPTS: usize = 4;

/// The signed-in account.
#[derive(Clone, Debug, serde::Deserialize)]
pub struct Me {
    pub id: Uuid,
    pub name: String,
    pub username: String,
}

/// An unlocked account.
pub struct Engine<S> {
    pub(crate) server: S,
    pub(crate) store: Store,
    pub(crate) services: Planning,
    router: Option<Router>,
    account: Uuid,
    /// Held while something changes, so changes leave one after the other.
    state: Mutex<State>,
}

impl<S: Server> Engine<S> {
    /// Opens an account with an explicitly unlocked or kept key.
    pub async fn open(server: S, me: Me, keys: Keys, seen: Option<Seen>) -> Result<Self, Fault> {
        Self::open_planning(server, me, keys, seen)
            .await
            .map(Self::with_http)
    }

    /// Silently creates or opens a default vault. Private vaults require an unlocked key.
    pub async fn connect(
        server: S,
        me: Me,
        keys: Option<Keys>,
        seen: Option<Seen>,
    ) -> Result<Self, Fault> {
        Self::connect_planning(server, me, keys, seen)
            .await
            .map(Self::with_http)
    }

    /// Opens the checked key for a caller that uses the planning services directly.
    pub async fn open_planning(
        server: S,
        me: Me,
        keys: Keys,
        seen: Option<Seen>,
    ) -> Result<Self, Fault> {
        let mut seen = seen.unwrap_or_default();
        let (header, retired) = vault::read(&Api(&server)).await?;
        let memory = vault::ready(&keys, &seen.memory, header.as_ref(), &retired)?;
        seen.checked_vault(memory, &keys);
        Self::start(server, me, keys, seen, retired, true, false).await
    }

    /// Connects a caller that uses the planning services directly.
    pub async fn connect_planning(
        server: S,
        me: Me,
        keys: Option<Keys>,
        seen: Option<Seen>,
    ) -> Result<Self, Fault> {
        let mut seen = seen.unwrap_or_default();
        let (keys, memory, retired) =
            vault::connect(&Api(&server), me.id, keys, &seen.memory).await?;
        seen.checked_vault(memory, &keys);
        Self::start(server, me, keys, seen, retired, true, false).await
    }

    /// Reopens an explicitly reviewed older private vault. This is separate from ordinary
    /// unlock and never requests a server-held key.
    pub async fn review_private_restore(
        server: S,
        me: Me,
        keys: Keys,
        mut seen: Seen,
        reviewed: &Header,
    ) -> Result<Self, Fault> {
        let (header, retired) = vault::read(&Api(&server)).await?;
        let memory = vault::review_private_header(&keys, &seen.memory, reviewed, header.as_ref())?;
        seen.reviewed_restore(memory, &keys);
        Self::start(server, me, keys, seen, retired, true, true)
            .await
            .map(Self::with_http)
    }

    /// Builds the same planning engine for one authorized server job, without taking any of a
    /// device's pending actions, running housekeeping, or asking for a server key over HTTP.
    pub async fn open_hosted(server: S, me: Me, keys: Keys) -> Result<Self, Fault> {
        let (header, retired) = vault::read(&Api(&server)).await?;
        let memory = vault::ready(&keys, &Default::default(), header.as_ref(), &retired)?;
        if memory.access() != Some(Access::Server) {
            return Err(rsauth::vault::VaultError::EndToEnd.into());
        }
        let seen = Seen {
            memory,
            ..Seen::default()
        };
        Self::start(server, me, keys, seen, retired, false, false).await
    }

    async fn start(
        server: S,
        me: Me,
        keys: Keys,
        mut seen: Seen,
        retired: Vec<RetiredKey>,
        device: bool,
        reviewed_restore: bool,
    ) -> Result<Self, Fault> {
        let api = Api(&server);
        let mut ring = Ring::new(keys, &retired)?;
        let identity = match &seen.restored_at {
            Some(review) => format!("{}.restored.{review}", ring.origin()),
            None => ring.origin().to_owned(),
        };
        let access = seen.memory.access().ok_or_else(vault::locked)?;
        let settled = seen
            .settled
            .filter(|kid| *kid == ring.current.kid().to_string());
        let mut circle = Circle::open(&api, &ring, me.id, seen.sharing.as_ref(), access).await?;
        if reviewed_restore {
            circle.trust.accept_restore();
            circle.save(&api, &ring).await?;
        }
        server.bind_cache(&identity);
        let groups = match (access, seen.sealed_groups.as_deref()) {
            (Access::EndToEnd, Some(sealed)) => match ring.checked_groups(me.id, sealed) {
                // Older RSAuth rings authenticate, but their member records lack fingerprints.
                Err(rsauth::vault::VaultError::Seal) => {
                    seen.sealed_groups = None;
                    Default::default()
                }
                result => result?,
            },
            (_, sealed) => ring.cached_groups(me.id, sealed),
        };
        if settled.is_some() {
            ring.retire();
        }
        let store = Store::default();
        let services = planning(&store, People::new(Arc::new(store.clone())));
        let mut state = State::new(me.id, ring, seen.memory, circle);
        state.settled = settled;
        state.restored_at = seen.restored_at;
        state.sealed_groups = seen.sealed_groups;
        state.seen_account_history = seen.account_history;
        state.record_snapshots = seen.record_snapshots;
        state.earlier_group_rings = seen.earlier_group_rings;
        state.lost_copies = seen.lost_copies;
        state.groups = groups;
        state.name = me.name;
        state.username = me.username;
        let engine = Self {
            store,
            services,
            router: None,
            account: me.id,
            state: Mutex::new(state),
            server,
        };
        engine.server.remember(&engine.seen().await).await?;
        if device {
            engine.start_up().await?;
        } else {
            let mut state = engine.lock().await;
            state.pull(&engine.api(), &engine.store).await?;
        }
        Ok(engine)
    }

    fn with_http(mut self) -> Self {
        let (router, _) = milestones_planning::device_router()
            .with_state::<()>(self.services.clone())
            .split_for_parts();
        self.router = Some(router.layer(DefaultBodyLimit::max(64 * 1024)));
        self
    }

    pub(crate) fn api(&self) -> Api<'_, S> {
        Api(&self.server)
    }

    /// The signed-in account that owns this engine.
    pub fn account(&self) -> Uuid {
        self.account
    }

    pub(crate) async fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().await
    }

    /// The unlocked data key, for the platform's secret store.
    pub async fn keys(&self) -> Keys {
        self.lock().await.ring.current.clone()
    }

    /// Keep this after every synchronization and pass it to the next [`Engine::open`].
    pub async fn seen(&self) -> Seen {
        self.lock().await.seen()
    }

    /// Reads the records and does what a device does once a day.
    pub(crate) async fn start_up(&self) -> Result<(), Fault> {
        let mut state = self.lock().await;
        self.update(&mut state).await?;
        match self.upkeep(&mut state).await {
            Err(fault) if fault.is_refusal() => {
                tracing::warn!(code = fault.code(), "client.upkeep.refused");
                self.update(&mut state).await?;
            }
            result => result?,
        }
        state.reseal(&self.api(), &self.store).await?;
        self.server.remember(&state.seen()).await
    }

    /// Runs scheduled iterations and progress sampling through the same encrypted write path.
    pub async fn maintain(&self) -> Result<(), Fault> {
        let mut state = self.lock().await;
        self.upkeep(&mut state).await
    }

    async fn upkeep(&self, state: &mut State) -> Result<(), Fault> {
        self.commit_in(state, Upload::Action, async |state| {
            let paused = state
                .spaces
                .values()
                .filter(|held| held.info.owner.id == self.account && state.writing(held).is_none())
                .filter_map(|held| held.info.target)
                .filter(|target| target.kind == SharedKindDto::Project)
                .map(|target| target.id)
                .collect();
            Ok(self
                .store
                .catch_up(self.account, milestones_core::clock::now(), &paused)?)
        })
        .await
        .map(drop)
    }

    /// Reads what other devices and people changed.
    pub async fn sync(&self) -> Result<(), Fault> {
        let mut state = self.lock().await;
        self.update(&mut state).await?;
        state.reseal(&self.api(), &self.store).await?;
        self.server.remember(&state.seen()).await
    }

    /// Pulls, and does the part of the owner until nothing is left to do.
    pub(crate) async fn update(&self, state: &mut State) -> Result<(), Fault> {
        let observed = self.store.observed_options(self.account);
        for attempt in 1.. {
            match self.update_once(state, &observed).await {
                Ok(true) if attempt < ATTEMPTS => {}
                Ok(_) => break,
                Err(fault) => {
                    self.undo(state, &fault);
                    if !fault.is_behind() || attempt == ATTEMPTS {
                        return Err(fault);
                    }
                }
            }
        }
        self.server.remember(&state.seen()).await
    }

    async fn update_once(
        &self,
        state: &mut State,
        observed: &ObservedOptions,
    ) -> Result<bool, Fault> {
        let api = self.api();
        state.require_current_key(&api).await?;
        state.refresh_keys(&api).await?;
        state.pull(&api, &self.store).await?;
        if self.server.hosted() {
            return Ok(false);
        }
        state.renew(&api).await?;
        state.send_again(&api, &self.store).await?;
        if state.settle(&api, &self.store).await? {
            return Ok(true);
        }
        // A guest or an incomplete device cannot decide what belongs in the owner's graph.
        if !state.went_back
            && state.closed.is_empty()
            && state.unreadable().next().is_none()
            && self.store.reconcile_crossed_edits(self.account, observed)?
        {
            state.push_apart(&api, &self.store, Upload::Whole).await?;
        }
        Ok(false)
    }

    fn undo(&self, state: &mut State, fault: &Fault) {
        self.store.revert();
        state.people.clear();
        state.distrust(fault);
    }

    /// Makes a change here and sends it. When another device was faster, the change starts over on
    /// top of what that one did.
    pub(crate) async fn commit<T>(
        &self,
        state: &mut State,
        change: impl AsyncFn() -> Result<T, Fault>,
    ) -> Result<T, Fault> {
        self.commit_in(state, Upload::Action, async |_| change().await)
            .await
    }

    pub(crate) async fn commit_in<T>(
        &self,
        state: &mut State,
        upload: Upload<'_>,
        change: impl AsyncFn(&State) -> Result<T, Fault>,
    ) -> Result<T, Fault> {
        for attempt in 1.. {
            if state.behind {
                self.update(state).await?;
            } else {
                state.require_current_key(&self.api()).await?;
            }
            let result = match change(state).await {
                Ok(done) => state
                    .push(&self.api(), &self.store, upload)
                    .await
                    .map(|()| done),
                Err(fault) => {
                    self.store.revert();
                    return Err(fault);
                }
            };
            match result {
                Ok(done) => {
                    if !self.server.hosted() {
                        self.follow_up(state).await;
                    }
                    return Ok(done);
                }
                Err(fault) => {
                    // Never replay the same move confirmation after refreshing its audience.
                    let confirmed = self.store.pending_moves().iter().any(|item| item.confirmed);
                    self.undo(state, &fault);
                    if confirmed && fault.is_behind() {
                        return Err(Fault::rule(
                            "Sharing changed at the same time. Read the project again and ask before you move it.",
                            "SHARING_UNAVAILABLE",
                        ));
                    }
                    if !fault.is_behind() || attempt == ATTEMPTS {
                        return Err(fault);
                    }
                }
            }
        }
        unreachable!("the last attempt returns")
    }

    /// The change itself is saved. What sharing needs after it is repeated later if it fails now.
    pub(crate) async fn follow_up(&self, state: &mut State) {
        let result = if state.behind {
            self.update(state).await
        } else {
            match state.settle(&self.api(), &self.store).await {
                Ok(false) => return,
                Ok(true) => self.update(state).await,
                Err(fault) => {
                    self.undo(state, &fault);
                    if fault.is_behind() {
                        self.update(state).await
                    } else {
                        Err(fault)
                    }
                }
            }
        };
        if let Err(fault) = result {
            tracing::warn!(code = fault.code(), "client.sharing.unfinished");
            state.note_unfinished();
        }
    }

    /// The services on the decrypted records. Reading with them is safe. Make changes inside
    /// [`Engine::change`].
    pub fn services(&self) -> &Planning {
        &self.services
    }

    /// The account's own projects that assistants may read, ordered by ID.
    pub fn assistant_projects(&self) -> Vec<Uuid> {
        self.store.assistant_projects(self.account)
    }

    /// All live projects of this account, including those excluded from assistants.
    pub fn owned_projects(&self) -> Vec<Uuid> {
        self.store.owned_projects(self.account)
    }

    /// Makes one change with the services and sends it as a whole. `run` also says whether to keep
    /// what it did, and runs again when another device was faster.
    pub async fn change<T>(&self, run: impl AsyncFn() -> (T, bool)) -> Result<T, Fault> {
        let refused = RefCell::new(None);
        let mut state = self.lock().await;
        let result = self
            .commit(&mut state, async || match run().await {
                (done, true) => Ok(done),
                (done, false) => {
                    refused.replace(Some(done));
                    Err(Fault::rule("The change was not kept.", "NOT_KEPT"))
                }
            })
            .await;
        refused.into_inner().map_or(result, Ok)
    }

    /// Answers a planning request like the server does for other accounts.
    pub async fn request(&self, call: Call) -> Reply {
        match self.answer(&call).await {
            Ok(reply) => reply,
            Err(fault) => fault.into_reply().await,
        }
    }

    async fn answer(&self, call: &Call) -> Result<Reply, Fault> {
        if matches!(call.method.as_str(), "GET" | "HEAD") {
            let path = call.path.split('?').next().unwrap_or_default();
            if path == "/api/v1/invitations"
                || path == "/api/v1/notifications"
                || path.ends_with("/members")
            {
                let mut state = self.lock().await;
                let saved = if path == "/api/v1/invitations" {
                    state.read_invitations(&self.api(), &self.store).await?
                } else {
                    let target = path
                        .strip_suffix("/members")
                        .and_then(|path| path.rsplit('/').next()?.parse::<Uuid>().ok());
                    state.saved_names(&self.store, target)
                };
                return self.local(call, Some(saved)).await;
            }
            return self.local(call, None).await;
        }
        let action = Action::read(call)?;
        let mut state = self.lock().await;
        if let Some(action) = action {
            self.share(&mut state, &action).await?;
            return Ok(Reply {
                status: 204,
                headers: Vec::new(),
                body: Vec::new(),
            });
        }
        self.commit(&mut state, async || {
            let reply = self.local(call, None).await?;
            if reply.is_success() {
                Ok(reply)
            } else {
                Err(Fault::Refused(reply))
            }
        })
        .await
    }

    async fn share(&self, state: &mut State, action: &Action) -> Result<(), Fault> {
        let sharing = &self.services.sharing;
        for attempt in 1.. {
            if state.behind {
                self.update(state).await?;
            } else {
                state.require_current_key(&self.api()).await?;
            }
            match state.act(&self.api(), &self.store, sharing, action).await {
                Ok(()) => break,
                Err(fault) => {
                    self.undo(state, &fault);
                    if !fault.is_behind() || attempt == ATTEMPTS {
                        return Err(fault);
                    }
                }
            }
        }
        // It is done. When the rest fails, the next synchronization repeats it.
        if let Err(fault) = self.update(state).await {
            tracing::warn!(code = fault.code(), "client.sharing.unfinished");
            state.note_unfinished();
        }
        Ok(())
    }

    async fn local(&self, call: &Call, saved: Option<SavedNames>) -> Result<Reply, Fault> {
        let invalid = || Fault::Answer(format!("invalid request {} {}", call.method, call.path));
        let mut request = Request::new(Body::empty());
        *request.method_mut() =
            Method::from_bytes(call.method.as_bytes()).map_err(|_| invalid())?;
        *request.uri_mut() = call.path.parse::<Uri>().map_err(|_| invalid())?;
        for (name, value) in &call.headers {
            let name = HeaderName::from_bytes(name.as_bytes()).map_err(|_| invalid())?;
            let value = HeaderValue::from_str(value).map_err(|_| invalid())?;
            request.headers_mut().append(name, value);
        }
        if let Payload::Json(body) = &call.payload {
            let headers = request.headers_mut();
            headers
                .entry(CONTENT_TYPE)
                .or_insert(HeaderValue::from_static("application/json"));
            *request.body_mut() = Body::from(body.clone());
        }
        request.extensions_mut().insert(Caller {
            user_id: self.account,
        });
        if let Some(saved) = saved {
            request.extensions_mut().insert(saved);
        }
        let router = self.router.clone().ok_or_else(|| {
            Fault::Answer("This engine was opened without the planning HTTP routes".to_owned())
        })?;
        let Ok(response) = router.oneshot(request).await;
        Ok(Reply::read(response).await)
    }

    /// What the person should know: records that do not open, and people who wait for a key.
    pub async fn problems(&self) -> Vec<Problem> {
        let state = self.lock().await;
        let blocked = state.reseal_blocked
            && !state
                .waiting
                .iter()
                .any(|problem| problem.code == "UNFINISHED");
        let unreadable = state
            .unreadable()
            .map(|(space, count)| Problem::unreadable(space, count));
        unreadable
            .chain(Problem::tasks(
                "TASKS_ORPHANED",
                self.store.orphaned_tasks(self.account),
            ))
            .chain(state.missing_files(&self.store))
            .chain((state.went_back || state.restored_at.is_some()).then(|| {
                Problem::went_back((!state.earlier_copies().is_empty()).then_some(self.account))
            }))
            .chain(state.closed.iter().cloned())
            .chain(state.invitation_problems.iter().cloned())
            .chain(state.waiting.iter().cloned())
            .chain(blocked.then(Problem::unfinished))
            .collect()
    }

    /// The key of another account, for the two people to compare. `None` when it has none.
    pub async fn key_of(&self, account: Uuid) -> Result<Option<KeyCheck>, Fault> {
        let state = self.lock().await;
        let found = state.circle.check(&self.api(), account).await?;
        Ok(found.map(|(_, check)| check))
    }

    /// Accepts the key of an account after the person saw its `code`. `verified` says that they
    /// compared it with the other person.
    pub async fn accept_key(&self, account: Uuid, code: &str, verified: bool) -> Result<(), Fault> {
        let mut state = self.lock().await;
        state.require_current_key(&self.api()).await?;
        state
            .accept_key(&self.api(), account, code, verified)
            .await?;
        state
            .invitation_problems
            .retain(|problem| problem.account != Some(account));
        self.update(&mut state).await
    }

    /// Lets someone into the shared goal or project `target`, after the person saw the `code` of
    /// their key. Answers a `MEMBER_NEW` problem.
    pub async fn admit(
        &self,
        target: Uuid,
        account: Uuid,
        code: &str,
        verified: bool,
    ) -> Result<(), Fault> {
        let mut state = self.lock().await;
        state.require_current_key(&self.api()).await?;
        state
            .accept_key(&self.api(), account, code, verified)
            .await?;
        if let Err(fault) = state.admit(&self.api(), target, account).await {
            self.undo(&mut state, &fault);
            return Err(fault);
        }
        self.update(&mut state).await
    }

    /// The vault with its ways to unlock.
    pub async fn vault(&self) -> Result<Header, Fault> {
        let mut state = self.lock().await;
        self.read_vault(&mut state).await
    }

    pub(crate) async fn read_vault(&self, state: &mut State) -> Result<Header, Fault> {
        state.require_current_key(&self.api()).await
    }

    /// Adds, replaces or removes ways to unlock. A recovery key always stays.
    pub async fn change_vault(
        &self,
        change: impl for<'a> FnOnce(Changes<'a>, &Keys) -> Result<Changes<'a>, Fault>,
    ) -> Result<Header, Fault> {
        let mut state = self.lock().await;
        let header = self.read_vault(&mut state).await?;
        let keys = state.ring.current.clone();
        let changes = change(keys.change(&header, state.memory.seen()), &keys)?;
        let (request, header) = changes.finish()?;
        if header.access() == Access::EndToEnd {
            require_recovery(
                &header
                    .slots
                    .iter()
                    .map(|slot| slot.kind)
                    .collect::<Vec<_>>(),
            )?;
        }
        self.api().send("PATCH", VAULT, &request).await?;
        self.read_vault(&mut state).await
    }
}

/// Without a recovery key, one forgotten passphrase loses everything.
pub(crate) fn require_recovery(kinds: &[SlotKind]) -> Result<(), Fault> {
    if kinds.contains(&SlotKind::RecoveryKey) {
        return Ok(());
    }
    Err(Fault::rule(
        "Keep a recovery key. Without one, a forgotten passphrase loses all your data.",
        "RECOVERY_KEY_REQUIRED",
    ))
}
