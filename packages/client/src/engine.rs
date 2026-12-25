use std::cell::RefCell;
use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::extract::DefaultBodyLimit;
use axum::http::header::CONTENT_TYPE;
use axum::http::{HeaderName, HeaderValue, Method, Request, Uri};
use futures_util::lock::{Mutex, MutexGuard};
use jiff::Timestamp;
use milestones_contracts::{EncryptionDto, SharedKindDto};
use milestones_device::{ObservedOptions, Store, planning};
use milestones_middleware::{Caller, People};
use milestones_planning::Planning;
use milestones_planning::sharing::SavedNames;
use rsauth::vault::{Changes, Header, Keys, SlotKind};
use tower::ServiceExt;
use uuid::Uuid;

use crate::fault::Fault;
use crate::keys::{Circle, KeyCheck, Seen, VAULT, read_header, unlock};
use crate::problem::Problem;
use crate::server::{Api, Call, Payload, Reply, Server};
use crate::share::Action;
use crate::state::State;
use crate::sync::{SEALED, Upload};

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
    router: Router,
    account: Uuid,
    /// Held while something changes, so changes leave one after the other.
    state: Mutex<State>,
}

impl<S: Server> Engine<S> {
    /// Opens the vault of the account with `keys` and reads its records. `seen` is the last
    /// [`Engine::seen`] of this device.
    ///
    /// When turning encryption on was interrupted, [`Engine::is_encrypted`] answers `false`:
    /// continue with [`Engine::enable`] or [`Engine::disable`].
    pub async fn open(server: S, me: Me, keys: Keys, seen: Option<Seen>) -> Result<Self, Fault> {
        let api = Api(&server);
        let seen = seen.unwrap_or_default();
        let (mut ring, header) = unlock(&api, keys, Some(seen.epoch)).await?;
        server.bind_cache(ring.origin());
        let settled = seen.settled.filter(|kid| *kid == header.kid);
        if settled.is_some() {
            ring.retire();
        }
        let circle = Circle::open(&api, &ring, me.id, seen.sharing.as_ref()).await?;
        let store = Store::default();
        let services = planning(&store, People::new(Arc::new(store.clone())));
        let (router, _) = milestones_planning::router()
            .with_state::<()>(services.clone())
            .split_for_parts();
        // As much as the server takes in one planning request.
        let router = router.layer(DefaultBodyLimit::max(64 * 1024));
        let mut state = State::new(me.id, ring, header.epoch, circle);
        state.settled = settled;
        state.name = me.name;
        state.username = me.username;
        let engine = Self {
            store,
            services,
            router,
            account: me.id,
            state: Mutex::new(state),
            server,
        };
        if engine.is_encrypted().await? {
            engine.start_up().await?;
        }
        Ok(engine)
    }

    pub(crate) fn api(&self) -> Api<'_, S> {
        Api(&self.server)
    }

    pub(crate) fn account(&self) -> Uuid {
        self.account
    }

    pub(crate) async fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().await
    }

    pub async fn is_encrypted(&self) -> Result<bool, Fault> {
        let answer: EncryptionDto = self.api().get(SEALED).await?;
        Ok(answer.encrypted)
    }

    /// Keep this after every synchronization and pass it to the next [`Engine::open`].
    pub async fn seen(&self) -> Seen {
        self.lock().await.seen()
    }

    /// Reads the records and does what a device does once a day.
    pub(crate) async fn start_up(&self) -> Result<(), Fault> {
        let mut state = self.lock().await;
        self.update(&mut state).await?;
        state.reseal(&self.api(), &self.store).await?;
        self.commit_in(&mut state, Upload::Action, async |state| {
            // Daily upkeep writes project records. Recheck paused projects on every retry.
            let paused = state
                .spaces
                .values()
                .filter(|held| held.sharing_pending && held.info.owner.id == self.account)
                .filter_map(|held| held.info.target)
                .filter(|target| target.kind == SharedKindDto::Project)
                .map(|target| target.id)
                .collect();
            Ok(self
                .store
                .catch_up(self.account, Timestamp::now(), &paused)?)
        })
        .await?;
        if state.spaces.len() == 1
            && !state.went_back
            && state.closed.is_empty()
            && !state.has_unreadable()
        {
            // A refused repair must never prevent an account from opening.
            let repair = self
                .commit(&mut state, async || {
                    Ok(self.store.recover_tasks(self.account, Timestamp::now())?)
                })
                .await;
            match repair {
                Ok(count) => state.recovered = count,
                Err(error) => tracing::warn!(code = error.code(), "client.recovery.deferred"),
            }
        }
        Ok(())
    }

    /// Reads what other devices and people changed.
    pub async fn sync(&self) -> Result<(), Fault> {
        let mut state = self.lock().await;
        state.strangers.clear();
        state.left.clear();
        self.update(&mut state).await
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
        Ok(())
    }

    async fn update_once(
        &self,
        state: &mut State,
        observed: &ObservedOptions,
    ) -> Result<bool, Fault> {
        let api = self.api();
        state.refresh_keys(&api).await?;
        state.pull(&api, &self.store).await?;
        state.finish_removals(&api, &self.store).await?;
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
            state.push(&api, &self.store, Upload::Whole).await?;
        }
        Ok(false)
    }

    fn undo(&self, state: &mut State, fault: &Fault) {
        self.store.revert();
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
        upload: Upload,
        change: impl AsyncFn(&State) -> Result<T, Fault>,
    ) -> Result<T, Fault> {
        for attempt in 1.. {
            if state.behind {
                self.update(state).await?;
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
                    self.follow_up(state).await;
                    return Ok(done);
                }
                Err(fault) => {
                    self.undo(state, &fault);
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
        let result = match state.settle(&self.api(), &self.store).await {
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
        let Ok(response) = self.router.clone().oneshot(request).await;
        Ok(Reply::read(response).await)
    }

    /// What the person should know: records that do not open, and people who wait for a key.
    pub async fn problems(&self) -> Vec<Problem> {
        let state = self.lock().await;
        let unreadable = state
            .unreadable()
            .map(|(space, count)| Problem::unreadable(space, count));
        unreadable
            .chain(Problem::tasks("TASKS_RECOVERED", state.recovered))
            .chain(Problem::tasks(
                "TASKS_ORPHANED",
                self.store.orphaned_tasks(self.account),
            ))
            .chain(state.missing_files(&self.store))
            .chain(
                state
                    .went_back
                    .then(|| Problem::went_back(state.private_fork().map(|_| self.account))),
            )
            .chain(state.closed.iter().cloned())
            .chain(state.invitation_problems.iter().cloned())
            .chain(state.waiting.iter().cloned())
            .chain(state.changed_owners())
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
        state
            .accept_key(&self.api(), account, code, verified)
            .await?;
        if let Err(fault) = state.admit(&self.api(), &self.store, target, account).await {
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
        let header = read_header(&self.api()).await?;
        state.ring.current.verify(&header, Some(state.epoch))?;
        state.epoch = header.epoch;
        Ok(header)
    }

    /// Adds, replaces or removes ways to unlock. A recovery key always stays.
    pub async fn change_vault(
        &self,
        change: impl for<'a> FnOnce(Changes<'a>, &Keys) -> Result<Changes<'a>, Fault>,
    ) -> Result<Header, Fault> {
        let mut state = self.lock().await;
        let header = self.read_vault(&mut state).await?;
        let keys = state.ring.current.clone();
        let changes = change(keys.change(&header, Some(state.epoch)), &keys)?;
        let (request, header) = changes.finish()?;
        require_recovery(
            &header
                .slots
                .iter()
                .map(|slot| slot.kind)
                .collect::<Vec<_>>(),
        )?;
        self.api().send("PATCH", VAULT, &request).await?;
        state.epoch = header.epoch;
        Ok(header)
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
