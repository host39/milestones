//! Device encryption against the real server: access changes, sharing, files and interrupted sync.

#[path = "encrypted/atomic.rs"]
mod atomic;
#[path = "encrypted/backup_replacement.rs"]
mod backup_replacement;
#[path = "encrypted/backup_transfer.rs"]
mod backup_transfer;
#[path = "encrypted/board_limits.rs"]
mod board_limits;
#[path = "encrypted/bridge.rs"]
mod bridge;
#[path = "encrypted/broken.rs"]
mod broken;
#[path = "encrypted/editor.rs"]
mod editor;
#[path = "encrypted/full_restore.rs"]
mod full_restore;
#[path = "encrypted/groups.rs"]
mod groups;
#[path = "encrypted/hosted_limit.rs"]
mod hosted_limit;
#[path = "encrypted/lies.rs"]
pub(super) mod lies;
#[path = "encrypted/planted.rs"]
mod planted;
#[path = "encrypted/privacy.rs"]
mod privacy;
#[path = "encrypted/recovery.rs"]
mod recovery;
#[path = "encrypted/removals.rs"]
mod removals;
#[path = "encrypted/targets.rs"]
mod targets;
#[path = "encrypted/taskies.rs"]
mod taskies;

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::Arc;

use async_trait::async_trait;
use axum::http::StatusCode;
use milestones_client::{Call, Engine, Fault, Me, Payload, Reply, Server};
use milestones_contracts::sealed::{SaveSealedRequest, SealedRecordDto};
use milestones_core::domains::mcp::{McpOutcome, McpService};
use milestones_database::DbPool;
use milestones_database::repositories::PgMcpRepository;
use rsauth::vault::{
    Access, Caller, GroupState, HeldGroup, Identity, KeyRing, Keys, PublicKey, Trust,
};
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio::runtime::Handle;
use uuid::Uuid;

use crate::data;
use crate::device::{Session, new_vault};
use crate::providers::chat::{consent, exchange};
use crate::providers::configured;
use crate::resources::{Client, raw_sessions_with_config, raw_sessions_with_storage};
use crate::sealed::{
    Device, DeviceFixture, files as stored, fill, has, open, seal, storage, tables_with,
};
use crate::sharing::account;

const PROJECTS: &str = "/api/v1/projects";
const SECRET: &str = "Rhubarb";

/// Changes the answer to a request for a path.
type Lie = Rc<dyn Fn(&str, &mut Value)>;
/// Answers a request in place of the server.
type Impostor = Rc<dyn Fn(&Call) -> Option<Reply>>;
type Copies = BTreeMap<(String, Uuid), CachedSpace>;

#[derive(Default)]
struct CachedSpace {
    active: BTreeMap<(String, Uuid), SealedRecordDto>,
    checkpoint: Vec<SealedRecordDto>,
}

impl CachedSpace {
    fn rows(&self) -> Vec<SealedRecordDto> {
        let mut records: Vec<_> = self.active.values().cloned().collect();
        records.sort_by_key(|record| record.seq);
        records
    }

    fn saved_at(&self, history: Uuid, seq: i64) -> bool {
        self.checkpoint
            .last()
            .is_some_and(|row| row.cached_history == Some(history) && row.seq == seq)
    }
}

#[derive(Clone, Copy)]
enum InvitationInterruption {
    Request,
    Answer,
}

/// A connection that can break: after `left` requests the server either gets nothing or its answer
/// is lost. The server can also lie.
#[derive(Clone)]
pub struct Line {
    session: Session,
    pub left: Rc<Cell<Option<usize>>>,
    is_answer_lost: bool,
    lie: Rc<RefCell<Option<Lie>>>,
    impostor: Rc<RefCell<Option<Impostor>>>,
    unavailable_once: Rc<RefCell<Option<(String, u16)>>>,
    sharing_write_error: Rc<Cell<Option<u16>>>,
    lose_group_answer: Rc<Cell<bool>>,
    lose_decision_answer: Rc<Cell<Option<Uuid>>>,
    interrupt_invitation: Rc<Cell<Option<(Uuid, InvitationInterruption)>>>,
    /// Each reopened session binds to its own vault history, like the browser.
    identity: Rc<RefCell<String>>,
    /// What the device keeps for its next start.
    copies: Rc<RefCell<Copies>>,
    refuse_cache_once: Rc<Cell<bool>>,
}

impl Line {
    fn cache_key(&self, space: uuid::Uuid) -> (String, uuid::Uuid) {
        (self.identity.borrow().clone(), space)
    }
}

#[async_trait(?Send)]
impl Server for Line {
    async fn send(&self, call: Call) -> Option<Reply> {
        let answer = self.impostor.borrow().as_ref().and_then(|asks| asks(&call));
        if answer.is_some() {
            return answer;
        }
        let sharing = if call.method == "POST"
            && matches!(
                call.path.as_str(),
                "/api/v1/sealed/changes" | "/api/v1/sealed/restore"
            )
            && (self.lose_decision_answer.get().is_some()
                || self.interrupt_invitation.get().is_some()
                || self.lose_group_answer.get()
                || self.sharing_write_error.get().is_some())
        {
            let Payload::Json(body) = &call.payload else {
                panic!("expected a sealed write")
            };
            serde_json::from_str::<SaveSealedRequest>(body)
                .expect("sealed write")
                .sharing
        } else {
            None
        };
        let group_write = sharing
            .as_ref()
            .is_some_and(|change| change.groups.is_some());
        if let Some(person) = sharing.as_ref().and_then(|change| change.removed.first())
            && let Some(account) = self.lose_decision_answer.take()
        {
            assert_ne!(person.account_id, account);
            assert!(group_write);
            let reply = self.session.send(call).await.expect("decision response");
            assert_eq!(reply.status, 200, "removal must commit");
            return None;
        }
        if let Some(invite) = sharing.as_ref().and_then(|change| change.invited.first())
            && let Some((account, interruption)) = self.interrupt_invitation.take()
        {
            assert_eq!(invite.account_id, account);
            assert!(group_write);
            if matches!(interruption, InvitationInterruption::Answer) {
                let reply = self.session.send(call).await.expect("invitation response");
                assert_eq!(reply.status, 200, "invitation must commit");
            }
            return None;
        }
        if group_write && self.lose_group_answer.take() {
            let reply = self.session.send(call).await.expect("group response");
            assert!(reply.is_success(), "group update returned {}", reply.status);
            return None;
        }
        if group_write && let Some(status) = self.sharing_write_error.take() {
            return Some(Reply {
                status,
                headers: Vec::new(),
                body: b"{\"code\":\"TEMPORARILY_UNAVAILABLE\"}".to_vec(),
            });
        }
        if let Some(left) = self.left.get() {
            if left == 0 {
                if self.is_answer_lost {
                    self.session.send(call).await;
                }
                return None;
            }
            self.left.set(Some(left - 1));
        }
        if (call.method == "GET" || call.path == "/api/auth/sharing/people")
            && let Some((_, status)) = self
                .unavailable_once
                .borrow_mut()
                .take_if(|(path, _)| call.path.starts_with(path.as_str()))
        {
            return Some(Reply {
                status,
                headers: Vec::new(),
                body: if status == 429 {
                    b"{\"code\":\"RATE_LIMITED\"}".to_vec()
                } else {
                    b"{\"code\":\"TEMPORARILY_UNAVAILABLE\"}".to_vec()
                },
            });
        }
        let path = call.path.clone();
        let mut reply = self.session.send(call).await?;
        if let Some(lie) = self.lie.borrow().as_ref()
            && let Ok(mut body) = serde_json::from_slice(&reply.body)
        {
            lie(&path, &mut body);
            reply.body = body.to_string().into_bytes();
        }
        Some(reply)
    }

    fn bind_cache(&self, identity: &str) {
        self.identity.replace(identity.to_owned());
    }

    async fn kept(&self, space: Uuid) -> Vec<SealedRecordDto> {
        self.copies
            .borrow()
            .get(&self.cache_key(space))
            .map(CachedSpace::rows)
            .unwrap_or_default()
    }

    async fn kept_checkpoint(&self, space: Uuid, history: Uuid, seq: i64) -> Vec<SealedRecordDto> {
        self.copies
            .borrow()
            .get(&self.cache_key(space))
            .filter(|copy| copy.saved_at(history, seq))
            .map(|copy| copy.checkpoint.clone())
            .unwrap_or_default()
    }

    async fn keep(&self, space: Uuid, after: i64, records: &[SealedRecordDto]) -> bool {
        self.keep_checkpoint(space, after, records, None).await
    }

    async fn keep_checkpoint(
        &self,
        space: Uuid,
        after: i64,
        records: &[SealedRecordDto],
        checkpoint: Option<(Uuid, i64)>,
    ) -> bool {
        if self.refuse_cache_once.replace(false) {
            return false;
        }
        let mut copies = self.copies.borrow_mut();
        let copy = copies.entry(self.cache_key(space)).or_default();
        let last = copy.active.values().max_by_key(|record| record.seq);
        if after != 0 && last.map(|record| record.seq) != Some(after) {
            return false;
        }
        if let Some((history, seq)) = checkpoint
            && !copy.saved_at(history, seq)
            && last.is_some_and(|row| row.cached_history == Some(history) && row.seq == seq)
        {
            copy.checkpoint = copy.rows();
        }
        if after == 0 {
            copy.active.clear();
        }
        for record in records {
            copy.active
                .insert((record.kind.clone(), record.id), record.clone());
        }
        true
    }

    async fn drop_kept(&self, space: uuid::Uuid) {
        self.copies.borrow_mut().remove(&self.cache_key(space));
    }

    async fn forget_reviewed(&self, expected: &[(uuid::Uuid, Vec<SealedRecordDto>)]) -> bool {
        let mut copies = self.copies.borrow_mut();
        let mut keys = std::collections::HashSet::new();
        if expected.is_empty()
            || expected.iter().any(|(space, rows)| {
                let key = self.cache_key(*space);
                let Some(copy) = copies.get(&key) else {
                    return true;
                };
                rows.is_empty() || copy.rows() != *rows || !keys.insert(key)
            })
        {
            return false;
        }
        for key in keys {
            copies.remove(&key);
        }
        true
    }
}

pub fn line(router: &axum::Router, session: &Value, is_answer_lost: bool) -> Line {
    Line {
        session: Session {
            router: router.clone(),
            token: data(session, "token").to_owned(),
            runtime: Handle::current(),
        },
        left: Rc::new(Cell::new(None)),
        is_answer_lost,
        lie: Rc::default(),
        impostor: Rc::default(),
        unavailable_once: Rc::default(),
        sharing_write_error: Rc::default(),
        lose_group_answer: Rc::default(),
        lose_decision_answer: Rc::default(),
        interrupt_invitation: Rc::default(),
        identity: Rc::default(),
        copies: Rc::default(),
        refuse_cache_once: Rc::default(),
    }
}

pub fn me(session: &Value) -> Me {
    let user = &session["data"]["user"];
    Me {
        id: account(session).parse().expect("account ID"),
        name: user["displayName"].as_str().expect("name").to_owned(),
        username: user["username"].as_str().expect("username").to_owned(),
    }
}

/// A device that silently opened or created the default vault, and its current keys.
pub async fn start(line: &Line, session: &Value) -> (Engine<Line>, Keys) {
    let engine = Engine::connect(line.clone(), me(session), None, None)
        .await
        .expect("the default vault opens");
    let keys = engine.keys().await;
    (engine, keys)
}

async fn start_private(line: &Line, session: &Value) -> (Engine<Line>, Keys) {
    let (device, _) = start(line, session).await;
    let (keys, slots) = new_vault();
    device
        .only_my_devices(keys.clone(), slots)
        .await
        .expect("private vault");
    (device, keys)
}

pub async fn ask(engine: &Engine<Line>, method: &str, path: &str, tag: &str, body: Value) -> Value {
    let reply = try_ask(engine, method, path, tag, body).await;
    let body = String::from_utf8_lossy(&reply.body);
    assert!(reply.is_success(), "{method} {path} {body}");
    serde_json::from_slice(&reply.body).unwrap_or_default()
}

async fn try_ask(engine: &Engine<Line>, method: &str, path: &str, tag: &str, body: Value) -> Reply {
    let mut headers = Vec::new();
    if !tag.is_empty() {
        headers.push(("if-match".to_owned(), format!("\"{tag}\"")));
    }
    let payload = if body.is_null() {
        Payload::Empty
    } else {
        Payload::Json(body.to_string())
    };
    let mut call = Call {
        method: method.to_owned(),
        path: path.to_owned(),
        headers,
        payload,
    };
    if method != "POST" || !(path.ends_with("/members") || path.ends_with("/accept")) {
        return engine.request(call).await;
    }
    let reply = engine.request(call.clone()).await;
    if reply.code() != Some("KEY_CONFIRM") {
        return reply;
    }
    let body: Value = serde_json::from_slice(&reply.body).expect("key prompt");
    crate::device::confirm_contact(&mut call, &body["details"]["key"]);
    engine.request(call).await
}

async fn get(engine: &Engine<Line>, path: &str) -> Value {
    ask(engine, "GET", path, "", Value::Null).await
}

pub async fn create(engine: &Engine<Line>, path: &str, body: Value) -> String {
    let created = ask(engine, "POST", path, "", body).await;
    data(&created, "id").to_owned()
}

pub async fn titles(engine: &Engine<Line>, path: &str) -> Vec<String> {
    let page = get(engine, path).await;
    let items = page["items"].as_array().expect("items").iter();
    items
        .map(|item| item["title"].as_str().expect("title").to_owned())
        .collect()
}

/// Invites the account "root" to a project. Its device is not the app, so it can do what no app does.
async fn join(
    owner: &Engine<Line>,
    user: &Value,
    project: &str,
    member: &mut Device<'_>,
    role: &str,
) -> (String, HeldGroup) {
    let them = member.account.parse().expect("account ID");
    let key = owner.key_of(them).await.expect("key").expect("key");
    let accepted = owner.accept_key(them, &key.code, true).await;
    accepted.expect("accepted");
    let invite = json!({"account":"root","role":role});
    ask(owner, "POST", &format!("{project}/members"), "", invite).await;
    let invitations = member.client.get("/api/v1/sealed/invitations").await.body;
    let invitation = &invitations["items"][0];
    assert_eq!(invitation["role"], role);
    let space = invitation["spaceId"].as_str().expect("shared space");
    let accept = format!("/api/v1/sealed/spaces/{space}/invitation");
    let accept = member.observed(&accept).await;
    let joined = member.client.write("POST", &accept, None, Value::Null);
    assert_eq!(joined.await.status, StatusCode::NO_CONTENT);
    member.take_seat(space).await;
    owner.sync().await.expect("sync");
    let group = shared_group(member, space, account(user)).await;
    (space.to_owned(), group)
}

async fn shared_group(member: &mut Device<'_>, space: &str, manager: &str) -> HeldGroup {
    let reply = member
        .client
        .write(
            "POST",
            "/api/auth/sharing/people",
            None,
            json!({"accounts":[manager]}),
        )
        .await;
    let key: PublicKey =
        serde_json::from_value(reply.body["items"][0]["publicKey"].clone()).expect("owner key");
    member.group(space, manager, &key).await
}

fn read_group(
    identity: &Identity,
    keys: &Keys,
    trust: &mut Trust,
    access: Access,
    id: &str,
    state: GroupState,
) -> Option<HeldGroup> {
    let mut ring = KeyRing::new();
    ring.begin(access, trust);
    let caller = Caller {
        identity,
        keys,
        access,
    };
    ring.retry(caller, trust, vec![(id.to_owned(), Some(state))])
        .ok()?;
    ring.group(id).cloned()
}

async fn sealed_under(pool: &DbPool, space: &str) -> Vec<String> {
    sqlx::query_scalar(
        "SELECT DISTINCT kid FROM sealed_records WHERE space_id=$1::uuid AND NOT removed",
    )
    .bind(space)
    .fetch_all(pool)
    .await
    .expect("sealed records")
}

pub fn code<T>(result: Result<T, Fault>) -> String {
    result.err().expect("refused").code()
}

/// Everything the account shows, whichever way it is stored.
async fn shown(engine: &Engine<Line>, paths: &[String]) -> Vec<Value> {
    let mut shown = Vec::new();
    for path in paths {
        shown.push(get(engine, path).await);
    }
    shown
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn the_default_vault_keeps_planning_private_and_reopens(pool: DbPool) {
    let (folder, files) = storage(&pool).await;
    let limit = Some((Arc::clone(&files), 1 << 20));
    let (router, user, _) = raw_sessions_with_storage(pool.clone(), limit).await;
    let client = Client {
        router: &router,
        token: data(&user, "token"),
    };
    let line = line(&router, &user, false);
    let (first, keys) = start(&line, &user).await;
    let content = fill(&DeviceFixture {
        device: &first,
        session: &user,
    })
    .await;
    let access = PgMcpRepository::new(
        pool.clone(),
        rsauth::sealer(
            &rsauth::EncryptionConfig::new(rsauth::testing::Fakes::ENCRYPTION_KEY)
                .expect("test key"),
            "milestones",
        ),
    );
    let access = McpService::new(Arc::new(access));
    let owner = me(&user).id;
    let change = access.start_action(owner, owner, "update_task", None).await;
    let undo = Some(json!([{"title": SECRET}]));
    access
        .finish_action(
            owner,
            change.expect("logged"),
            None,
            McpOutcome::Succeeded,
            undo,
        )
        .await
        .expect("logged");
    assert_eq!(tables_with(&pool, SECRET).await, Vec::<String>::new());

    assert_eq!(tables_with(&pool, SECRET).await, Vec::<String>::new());
    let on_device = shown(&first, &content.paths).await;
    let second = Engine::open(line.clone(), me(&user), keys, None)
        .await
        .expect("another device opens");
    assert_eq!(shown(&second, &content.paths).await, on_device);

    // The name and content of a file come back on the other device.
    let project = create(&first, PROJECTS, json!({"title":"Rhubarb shed"})).await;
    let tasks = format!("{PROJECTS}/{project}/tasks");
    let task = ask(&first, "POST", &tasks, "1", json!({"title":"Rhubarb roof"})).await;
    let list = format!("{tasks}/{}/attachments", data(&task, "id"));
    let plan = [b"Rhubarb plan ".as_slice(); 20_000].concat();
    let reply = first
        .upload(&list, "Rhubarb plan.txt", "text/plain", &plan)
        .await;
    assert_eq!(reply.status, 201);
    let attachment: Value = serde_json::from_slice(&reply.body).expect("JSON");
    let path = format!("{list}/{}", data(&attachment, "id"));
    second.sync().await.expect("sync");
    let file = second.download(&path).await.expect("the file opens");
    assert_eq!(file.file_name, "Rhubarb plan.txt");
    assert_eq!(file.media_type, "text/plain");
    assert!(file.bytes == plan);
    assert_eq!(tables_with(&pool, SECRET).await, Vec::<String>::new());
    files
        .reconcile()
        .await
        .expect("reconcile attachment storage");
    assert!(stored(&folder).iter().all(|file| !has(file, SECRET)));
    ask(&second, "DELETE", &path, "1", Value::Null).await;
    first
        .sync()
        .await
        .expect("the first device verifies the removal");
    assert!(first.download(&path).await.is_err());
    assert!(first.problems().await.is_empty());
    let id = data(&attachment, "id");
    let marker: bool = sqlx::query_scalar("SELECT removed AND file_id IS NULL FROM sealed_records WHERE space_id=$1 AND id=$2::uuid AND kind='attachment'")
        .bind(project.parse::<Uuid>().expect("project ID"))
        .bind(id)
        .fetch_one(&pool)
        .await
        .expect("attachment marker");
    assert!(marker);

    // Planning can be read on a device with the key. Its server routes are absent.
    let refused = client.get(PROJECTS).await;
    assert_eq!(refused.status, StatusCode::NOT_FOUND);
    let project = format!("{PROJECTS}/{project}");
    let revision = data(&get(&second, &project).await, "revision").to_owned();
    ask(&second, "DELETE", &project, &revision, Value::Null).await;
    first
        .sync()
        .await
        .expect("the first device follows the deletion");
    assert_eq!(
        shown(&first, &content.paths).await,
        shown(&second, &content.paths).await
    );
    assert_eq!(tables_with(&pool, SECRET).await, Vec::<String>::new());
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn the_assistant_gets_only_what_the_device_sends(pool: DbPool) {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("listener");
    let base = format!("http://{}/v1", listener.local_addr().expect("address"));
    let settings = configured(Some(&base));
    let (router, user, _) = raw_sessions_with_config(pool.clone(), None, settings).await;
    let line = line(&router, &user, false);
    let (first, keys) = start(&line, &user).await;
    let project = create(&first, PROJECTS, json!({"title":"Rhubarb shed"})).await;
    let tasks = format!("{PROJECTS}/{project}/tasks");
    ask(&first, "POST", &tasks, "1", json!({"title":"Rhubarb roof"})).await;

    let about = |confirmed: bool| Call {
        method: "POST".to_owned(),
        path: format!("/api/v1/ai/projects/{project}/chat"),
        headers: Vec::new(),
        payload: Payload::Json(
            json!({"turn":consent(&base),"sendProjectData":confirmed}).to_string(),
        ),
    };
    let refused = first.chat(&about(false)).await.expect_err("no consent");
    assert_eq!(refused.status, 400);
    let call = first.chat(&about(true)).await.expect("a request");
    let Payload::Json(body) = call.payload else {
        panic!("the request has a body");
    };
    let client = Client {
        router: &router,
        token: data(&user, "token"),
    };
    let body = serde_json::from_str(&body).expect("JSON");
    let (_, _, sent) = exchange(&client, &call.path, body, &listener).await;
    let question = sent["messages"][1]["content"].as_str().expect("question");
    let question: Value = serde_json::from_str(question).expect("JSON");
    assert_eq!(question["projectData"]["title"], "Rhubarb shed");
    let sampled = &question["projectData"]["sampledTasks"];
    assert_eq!(*sampled, json!([{"title":"Rhubarb roof","status":"todo"}]));

    // The answer is sealed and reaches the other device.
    let history = "/api/v1/ai/history";
    let id = "1277b13d-e260-48db-9d4f-000000000001";
    let answer = json!({"id":id,"prompt":"Rhubarb?","reply":"Rhubarb."});
    ask(&first, "POST", history, "", answer).await;
    let second = Engine::open(line.clone(), me(&user), keys, None)
        .await
        .expect("another device opens");
    assert_eq!(get(&second, history).await["data"][0]["reply"], "Rhubarb.");
    assert_eq!(tables_with(&pool, SECRET).await, Vec::<String>::new());
    ask(&second, "POST", &format!("{history}/clear"), "", json!({})).await;
    first.sync().await.expect("sync");
    assert_eq!(get(&first, history).await["data"], json!([]));

    let privacy = format!("/api/v1/ai/projects/{project}/privacy");
    ask(&first, "PUT", &privacy, "", json!({"excluded":true})).await;
    let excluded = first.chat(&about(true)).await.expect_err("excluded");
    assert_eq!(excluded.code(), Some("PROJECT_ASSISTANT_EXCLUDED"));
}

/// Creates or opens the default vault through a connection that gets one request further each time.
async fn start_interrupted(line: &Line, session: &Value) -> Engine<Line> {
    for limit in 0..100 {
        line.left.set(Some(limit));
        if let Ok(engine) = Engine::connect(line.clone(), me(session), None, None).await {
            assert!(limit > 0);
            line.left.set(None);
            return engine;
        }
    }
    panic!("the default vault failed to open after the connection recovered");
}

/// Replaces the account key while keeping the project's key openable with the current vault.
async fn replace_interrupted(
    pool: &DbPool,
    line: &Line,
    session: &Value,
    mut engine: Engine<Line>,
    mut keys: Keys,
) -> Engine<Line> {
    let paths = [PROJECTS.to_owned(), "/api/v1/search?q=rhubarb".to_owned()];
    let before = shown(&engine, &paths).await;
    let project = engine.owned_projects().into_iter().next().expect("project");
    let client = Client {
        router: &line.session.router,
        token: &line.session.token,
    };
    for limit in 0.. {
        let (next, slots) = new_vault();
        line.left.set(Some(limit));
        let replaced = engine.replace_key(next.clone(), slots).await;
        line.left.set(None);
        match Engine::open(line.clone(), me(session), next.clone(), None).await {
            Ok(opened) => (engine, keys) = (opened, next),
            Err(_) => {
                engine = Engine::open(line.clone(), me(session), keys.clone(), None)
                    .await
                    .expect("the old key is still current");
            }
        }
        assert_eq!(shown(&engine, &paths).await, before);
        let group = planted::group_keys(&client, session, &keys, project).await;
        let used = sealed_under(pool, &project.to_string()).await;
        assert_eq!(used, [group.kid().to_string()]);
        assert_ne!(group.kid(), keys.kid());
        if replaced.is_ok() {
            break;
        }
    }
    engine
}

/// The connection breaks at every possible place, before or after the server did its part.
async fn interrupted(pool: DbPool, is_answer_lost: bool) {
    let (_folder, files) = storage(&pool).await;
    let (router, session, _) =
        raw_sessions_with_storage(pool.clone(), Some((files, 1 << 20))).await;
    let line = line(&router, &session, is_answer_lost);
    let engine = start_interrupted(&line, &session).await;
    create(&engine, PROJECTS, json!({"title":"Rhubarb bed"})).await;
    assert_eq!(tables_with(&pool, SECRET).await, Vec::<String>::new());
    let keys = engine.keys().await;
    let engine = replace_interrupted(&pool, &line, &session, engine, keys).await;
    assert_eq!(titles(&engine, PROJECTS).await, ["Rhubarb bed"]);
    assert_eq!(tables_with(&pool, SECRET).await, Vec::<String>::new());
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn vault_creation_and_renewal_survive_requests_that_never_arrive(pool: DbPool) {
    interrupted(pool, false).await;
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn vault_creation_and_renewal_survive_answers_that_never_arrive(pool: DbPool) {
    interrupted(pool, true).await;
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn goal_and_project_text_accepts_the_escaped_field_limit_on_the_device(pool: DbPool) {
    let (router, user, admin) = raw_sessions_with_storage(pool, None).await;
    let (device, keys) = start(&line(&router, &user, false), &user).await;
    let hosted = Client {
        router: &router,
        token: data(&admin, "token"),
    };
    let limit = milestones_core::domains::hierarchy::MAX_PLANNING_TEXT_BYTES;
    let original = "\u{1}".repeat(limit);
    let edited = "\u{2}".repeat(limit);
    let oversized = format!("{edited}!");
    let mut paths = Vec::new();
    for (collection, fields) in [
        ("/api/v1/goals", &["description", "icon"][..]),
        (PROJECTS, &["description", "icon", "readme"][..]),
    ] {
        let values = |value: &str| {
            let mut input = json!({"title":"Original"});
            for field in fields {
                input[*field] = json!(value);
            }
            input
        };
        let refused = hosted
            .write("POST", collection, None, values(&original))
            .await;
        assert_eq!(refused.status, StatusCode::NOT_FOUND);
        let mut too_long = values(&original);
        too_long["description"] = json!(oversized);
        let refused = try_ask(&device, "POST", collection, "", too_long.clone()).await;
        assert_eq!(refused.status, StatusCode::BAD_REQUEST.as_u16());
        assert!(titles(&device, collection).await.is_empty());

        let created = ask(&device, "POST", collection, "", values(&original)).await;
        for field in fields {
            assert!(data(&created, field) == original, "created {field} differs");
        }
        let path = format!("{collection}/{}", data(&created, "id"));
        let changed = ask(
            &device,
            "PATCH",
            &path,
            data(&created, "revision"),
            values(&edited),
        )
        .await;
        let revision = data(&changed, "revision");
        too_long["title"] = json!("Must not be saved");
        let refused = try_ask(&device, "PATCH", &path, revision, too_long).await;
        assert_eq!(refused.status, StatusCode::BAD_REQUEST.as_u16());
        let error: Value = serde_json::from_slice(&refused.body).expect("field validation");
        assert_eq!(error["field"], "description");
        assert_eq!(data(&get(&device, &path).await, "revision"), revision);
        paths.push((path, fields));
    }

    let fresh = Engine::open(line(&router, &user, false), me(&user), keys, None)
        .await
        .expect("new device opens");
    for (path, fields) in paths {
        let saved = get(&fresh, &path).await;
        assert_eq!(data(&saved, "title"), "Original");
        for field in fields {
            assert!(data(&saved, field) == edited, "saved {field} differs");
        }
    }
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn task_and_subtask_descriptions_accept_the_escaped_field_limit(pool: DbPool) {
    let (router, user, _) = raw_sessions_with_storage(pool, None).await;
    let (device, keys) = start(&line(&router, &user, false), &user).await;
    let project = create(&device, PROJECTS, json!({"title":"Text limits"})).await;
    let project_path = format!("{PROJECTS}/{project}");
    let limit = milestones_core::domains::hierarchy::MAX_PLANNING_TEXT_BYTES;
    let original = "\u{1}".repeat(limit);
    let edited = "\u{2}".repeat(limit);
    let oversized = format!("{edited}!");

    // The bulk PATCH shares the task collection path, but it does not write descriptions.
    let bulk = try_ask(
        &device,
        "PATCH",
        &format!("{project_path}/tasks"),
        "",
        json!({"description":original}),
    )
    .await;
    assert_eq!(bulk.status, StatusCode::PAYLOAD_TOO_LARGE.as_u16());

    let mut parent = project_path;
    let mut saved = Vec::new();
    for (segment, title) in [("tasks", "Task"), ("subtasks", "Subtask")] {
        let collection = format!("{parent}/{segment}");
        let parent_item = get(&device, &parent).await;
        let parent_revision = data(&parent_item, "revision");
        let refused_create = try_ask(
            &device,
            "POST",
            &collection,
            parent_revision,
            json!({"title":"Above the limit","description":oversized}),
        )
        .await;
        assert_eq!(refused_create.status, StatusCode::BAD_REQUEST.as_u16());
        assert!(titles(&device, &collection).await.is_empty());
        let created = ask(
            &device,
            "POST",
            &collection,
            parent_revision,
            json!({"title":title,"description":original}),
        )
        .await;
        assert_eq!(data(&created, "description"), original);
        let item = format!("{collection}/{}", data(&created, "id"));
        let changed = ask(
            &device,
            "PATCH",
            &item,
            data(&created, "revision"),
            json!({"description":edited}),
        )
        .await;
        assert_eq!(data(&changed, "description"), edited);
        let revision = data(&changed, "revision");
        let refused_edit = try_ask(
            &device,
            "PATCH",
            &item,
            revision,
            json!({"title":"Must not be saved","description":oversized}),
        )
        .await;
        assert_eq!(refused_edit.status, StatusCode::BAD_REQUEST.as_u16());
        let error: Value = serde_json::from_slice(&refused_edit.body).expect("field error");
        assert_eq!(error["field"], "description");
        assert_eq!(error["error"], "Use at most 64 KiB of UTF-8 text.");
        assert_eq!(data(&get(&device, &item).await, "revision"), revision);
        saved.push((item.clone(), title));
        parent = item;
    }

    let fresh = Engine::open(line(&router, &user, false), me(&user), keys, None)
        .await
        .expect("new device opens");
    for (item, title) in saved {
        let persisted = get(&fresh, &item).await;
        assert_eq!(data(&persisted, "title"), title);
        assert_eq!(data(&persisted, "description"), edited);
    }
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn edits_survive_conflicts_and_a_broken_connection(pool: DbPool) {
    let (router, user, _) = raw_sessions_with_storage(pool.clone(), None).await;
    let line = line(&router, &user, true);
    let (first, keys) = start(&line, &user).await;
    let second = Engine::open(line.clone(), me(&user), keys.clone(), None)
        .await
        .expect("another device opens");

    // Both write without reading first.
    let project = create(&first, PROJECTS, json!({"title":"Beds"})).await;
    create(&second, PROJECTS, json!({"title":"Paths"})).await;
    let path = format!("{PROJECTS}/{project}");
    second.sync().await.expect("sync");
    ask(&second, "PATCH", &path, "1", json!({"title":"Wide beds"})).await;
    // The first device still shows revision 1, and learns that it is old.
    let stale = try_ask(&first, "PATCH", &path, "1", json!({"title":"Narrow beds"})).await;
    assert_eq!(stale.status, 412);
    assert_eq!(titles(&first, PROJECTS).await.len(), 2);
    let tasks = format!("{path}/tasks");
    for engine in [&first, &second, &first] {
        engine.sync().await.expect("sync");
        let revision = data(&get(engine, &path).await, "revision").to_owned();
        ask(engine, "POST", &tasks, &revision, json!({"title":"Dig"})).await;
    }
    second.sync().await.expect("sync");
    assert_eq!(titles(&second, &tasks).await.len(), 3);

    // The answer to a change is lost: it is undone here, and comes back with the next one.
    let left = Rc::clone(&line.left);
    line.impostor.replace(Some(Rc::new(move |call| {
        // Keep the vault checks online. Lose the answer to the sealed edit itself.
        if call.method == "POST" && call.path == "/api/v1/sealed/changes" {
            assert_eq!(left.replace(Some(0)), None);
        }
        None
    })));
    let lost = try_ask(&first, "POST", PROJECTS, "", json!({"title":"Shed"})).await;
    line.impostor.take();
    assert_eq!(line.left.get(), Some(0), "the edit was sent");
    assert_eq!(lost.code(), Some("OFFLINE"));
    let local = titles(&first, PROJECTS).await;
    assert_eq!(local.len(), 2);
    assert!(!local.iter().any(|title| title == "Shed"));
    line.left.set(None);
    create(&first, PROJECTS, json!({"title":"Pond"})).await;
    let mut current = titles(&first, PROJECTS).await;
    current.sort_unstable();
    assert_eq!(current, ["Paths", "Pond", "Shed", "Wide beds"]);

    // A device with the old key sends nothing.
    let (next, slots) = new_vault();
    first
        .replace_key(next.clone(), slots)
        .await
        .expect("new key");
    let locked = try_ask(&second, "POST", PROJECTS, "", json!({"title":"Late"})).await;
    assert_eq!(locked.code(), Some("ENCRYPTION_LOCKED"));
    first.sync().await.expect("sync");
    let mut after = titles(&first, PROJECTS).await;
    after.sort_unstable();
    assert_eq!(after, current);
    let opened = Engine::open(line.clone(), me(&user), keys, None).await;
    assert_eq!(code(opened), "ENCRYPTION_LOCKED");

    // A record that the server puts in the place of another one does not open, and nothing that
    // would lose it goes on.
    let mixed = "UPDATE sealed_records a SET sealed=b.sealed FROM sealed_records b
         WHERE a.kind='project' AND b.kind='project' AND a.id=$1::uuid AND b.id<>a.id";
    sqlx::query(mixed)
        .bind(&project)
        .execute(&pool)
        .await
        .expect("records mixed up");
    // What the first device kept has the right one.
    let line = self::line(&router, &user, false);
    let third = Engine::open(line, me(&user), next, None)
        .await
        .expect("the others open");
    assert_eq!(titles(&third, PROJECTS).await.len(), 3);
    let problems = third.problems().await;
    assert_eq!((problems[0].code, problems[0].count), ("CLOSED", 1));
    assert_eq!(
        problems[0].target.expect("closed project").id.to_string(),
        project
    );
    assert_eq!(
        try_ask(&third, "GET", &tasks, "", Value::Null).await.status,
        404
    );
    verify_backups_after_project_damage(&third, &project).await;
}

async fn verify_backups_after_project_damage(device: &Engine<Line>, project: &str) {
    let all = milestones_client::BackupChoice {
        projects: None,
        include_attachments: true,
    };
    let archive = device.back_up(&all, None).await.expect("merge-only backup");
    let preview = device.preview_backup(archive, None).await.expect("preview");
    assert_eq!((preview.projects, preview.tasks), (3, 0));
    assert_eq!(
        preview.omissions,
        Some(vec![format!("1 missing (project), first ID {project}")])
    );
    assert!(preview.replacement_token.is_none());

    let archive = device
        .back_up(
            &milestones_client::BackupChoice {
                projects: Some(device.owned_projects().into_iter().collect()),
                include_attachments: true,
            },
            None,
        )
        .await
        .expect("selected backup");
    let preview = device.preview_backup(archive, None).await.expect("preview");
    assert_eq!((preview.projects, preview.tasks), (3, 0));
    assert_eq!(
        preview.omissions,
        Some(vec![format!("1 missing (project), first ID {project}")])
    );
    assert!(preview.replacement_token.is_none());
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn a_failed_invitation_list_does_not_block_own_encrypted_work(pool: DbPool) {
    let (router, user, _) = raw_sessions_with_storage(pool, None).await;
    let connection = line(&router, &user, false);
    let (engine, keys) = start(&connection, &user).await;
    create(&engine, PROJECTS, json!({"title":"Diary"})).await;
    let reads = Rc::new(Cell::new(0));
    let count = reads.clone();
    connection.lie.replace(Some(Rc::new(move |path, body| {
        if path == "/api/v1/sealed/invitations" {
            count.set(count.get() + 1);
            *body = json!({"items": "unavailable"});
        }
    })));
    let opened = Engine::open(connection.clone(), me(&user), keys, None)
        .await
        .expect("opens");
    opened.sync().await.expect("ordinary synchronization");
    assert_eq!(reads.get(), 0);
    let inbox = "/api/v1/invitations";
    assert!(
        !try_ask(&opened, "GET", inbox, "", Value::Null)
            .await
            .is_success()
    );
    assert_eq!(reads.get(), 1);
    assert_eq!(titles(&opened, PROJECTS).await, ["Diary"]);
    connection.lie.replace(None);
    assert_eq!(get(&opened, inbox).await["total"], 0);
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn invitations_without_a_title_can_still_be_declined(pool: DbPool) {
    let (router, user, root) = raw_sessions_with_storage(pool.clone(), None).await;
    let (owner, _) = start(&line(&router, &user, false), &user).await;
    let (recipient, _) = start(&line(&router, &root, false), &root).await;
    let id = create(&owner, PROJECTS, json!({"title":"Beds"})).await;
    let them = me(&root).id;
    let key = owner.key_of(them).await.expect("key").expect("key");
    owner
        .accept_key(them, &key.code, true)
        .await
        .expect("accepted");
    let send = format!("{PROJECTS}/{id}/members");
    ask(
        &owner,
        "POST",
        &send,
        "",
        json!({"account":"root","role":"editor"}),
    )
    .await;
    sqlx::query(
        "UPDATE sealed_members SET title_kid = NULL, sealed_title = NULL WHERE account_id = $1",
    )
    .bind(them)
    .execute(&pool)
    .await
    .expect("no title");
    let inbox = "/api/v1/invitations";
    let list = get(&recipient, inbox).await;
    assert_eq!(list["items"][0]["title"], "An encrypted project");
    let id = list["items"][0]["id"].as_str().expect("invitation");
    ask(
        &recipient,
        "DELETE",
        &format!("{inbox}/{id}"),
        "",
        Value::Null,
    )
    .await;
    assert_eq!(get(&recipient, inbox).await["total"], 0);
    assert!(titles(&recipient, PROJECTS).await.is_empty());
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn stale_private_upload_leaves_no_bytes_and_a_fresh_device_can_attach(pool: DbPool) {
    let (folder, storage) = storage(&pool).await;
    let (router, user, _) = raw_sessions_with_storage(pool.clone(), Some((storage, 1 << 20))).await;
    let wire = line(&router, &user, false);
    let (tab, keys) = start(&wire, &user).await;
    let project = create(&tab, PROJECTS, json!({"title":"Beds"})).await;
    let tasks = format!("{PROJECTS}/{project}/tasks");
    let task = ask(&tab, "POST", &tasks, "1", json!({"title":"Plant"})).await;
    let list = format!("{tasks}/{}/attachments", data(&task, "id"));
    tab.sync().await.expect("saved");
    let before = wire.kept(me(&user).id).await;
    let existing_files = crate::sealed::files(&folder);
    sqlx::query("UPDATE sealed_spaces SET previous_history=history, history=gen_random_uuid(), restore_seq=seq")
        .execute(&pool).await.expect("restore");
    let reply = tab.upload(&list, "plan.txt", "text/plain", b"Plant").await;
    assert_eq!(reply.status, 409);
    assert_eq!(reply.code(), Some("SEALED_HISTORY_CHANGED"));
    assert_eq!(wire.kept(me(&user).id).await, before);
    let allocated: i64 = sqlx::query_scalar(
        "SELECT (SELECT count(*) FROM sealed_files) + (SELECT count(*) FROM attachment_uploads)",
    )
    .fetch_one(&pool)
    .await
    .expect("registered files and reservations");
    assert_eq!(allocated, 0);
    assert_eq!(crate::sealed::files(&folder), existing_files);

    let fresh = Engine::open(line(&router, &user, false), me(&user), keys, None)
        .await
        .expect("new device opens restored account");
    let reply = fresh
        .upload(&list, "plan.txt", "text/plain", b"Plant")
        .await;
    assert_eq!(reply.status, 201);
    let item: Value = serde_json::from_slice(&reply.body).expect("attachment");
    let path = format!("{list}/{}", data(&item, "id"));
    assert_eq!(fresh.download(&path).await.expect("file").bytes, b"Plant");
    std::fs::remove_dir_all(folder).expect("clean up");
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn two_default_vaults_share_a_project_without_a_code_prompt(pool: DbPool) {
    let (router, user, root) = raw_sessions_with_storage(pool, None).await;
    let (owner, _) = start(&line(&router, &user, false), &user).await;
    let (member, _) = start(&line(&router, &root, false), &root).await;
    let (project, tasks) = lies::project(&owner, "Garden", "Dig").await;
    let members = format!("{PROJECTS}/{project}/members");

    // Send each request exactly once. The general helper can answer a contact prompt.
    let invited = owner
        .request(Call {
            method: "POST".to_owned(),
            path: members.clone(),
            headers: Vec::new(),
            payload: Payload::Json(json!({"account":"root","role":"editor"}).to_string()),
        })
        .await;
    assert!(invited.is_success(), "{:?}", invited.code());
    member.sync().await.expect("receive invitation");
    let invitations = get(&member, "/api/v1/invitations").await;
    let invitation = &invitations["items"][0];
    assert_eq!(invitation["title"], "Garden");
    assert_eq!(
        try_ask(&member, "GET", &tasks, "", Value::Null)
            .await
            .status,
        404
    );
    let id = invitation["id"].as_str().expect("invitation");
    let joined = member
        .request(Call {
            method: "POST".to_owned(),
            path: format!("/api/v1/invitations/{id}/accept"),
            headers: Vec::new(),
            payload: Payload::Empty,
        })
        .await;
    assert!(joined.is_success(), "{:?}", joined.code());
    owner.sync().await.expect("joined member");
    let people = get(&owner, &members).await;
    assert!(
        people["items"]
            .as_array()
            .expect("members")
            .iter()
            .any(|person| {
                person["id"] == account(&root)
                    && person["joined"] == true
                    && person["role"] == "editor"
            })
    );
    let reopened = Engine::connect(line(&router, &root, false), me(&root), None, None)
        .await
        .expect("default vault reopens");
    assert_eq!(titles(&reopened, &tasks).await, ["Dig"]);
    assert!(reopened.problems().await.is_empty());
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn people_share_and_stop_sharing_under_group_keys(pool: DbPool) {
    let (_folder, files) = storage(&pool).await;
    let (router, user, root) =
        raw_sessions_with_storage(pool.clone(), Some((files, 1 << 20))).await;
    let (owner, keys) = start_private(&line(&router, &user, false), &user).await;
    let goal = create(&owner, "/api/v1/goals", json!({"title":"Garden"})).await;
    let inside = create(&owner, PROJECTS, json!({"title":"Beds","goalId":goal})).await;
    let outside = create(&owner, PROJECTS, json!({"title":"Diary"})).await;
    let tasks = format!("{PROJECTS}/{inside}/tasks");
    let task = ask(&owner, "POST", &tasks, "1", json!({"title":"Dig"})).await;
    let list = format!("{tasks}/{}/attachments", data(&task, "id"));
    let reply = owner.upload(&list, "Map.txt", "text/plain", b"North").await;
    let attachment: Value = serde_json::from_slice(&reply.body).expect("JSON");
    let file = format!("{list}/{}", data(&attachment, "id"));

    // A registered user needs to initialize their vault before receiving a share.
    let members = format!("/api/v1/goals/{goal}/members");
    let invite = json!({"account":"root","role":"editor"});
    let reply = try_ask(&owner, "POST", &members, "", invite.clone()).await;
    assert_eq!(reply.code(), Some("MEMBER_KEY_UNAVAILABLE"));

    let (member, _) = start_private(&line(&router, &root, false), &root).await;
    let reply = try_ask(&owner, "POST", &members, "", invite.clone()).await;
    assert_eq!((reply.status, reply.code()), (409, Some("KEY_NEW")));
    let answer: Value = serde_json::from_slice(&reply.body).expect("JSON");
    let key = &answer["details"]["key"];
    let (them, us) = (me(&root).id, me(&user).id);
    let theirs = member.key_of(us).await.expect("key").expect("key");
    assert_eq!(key["code"], theirs.own.as_str());
    let wrong = owner.accept_key(them, "00000", true).await;
    assert_eq!(code(wrong), "KEY_CHANGED");
    let their_code = key["code"].as_str().expect("code");
    owner
        .accept_key(them, their_code, true)
        .await
        .expect("accepted");
    ask(&owner, "POST", &members, "", invite).await;

    // The invitation has no title before the member accepts the key of the owner.
    let pending = get(&owner, &members).await;
    assert_eq!(pending["items"][1]["savedName"], "root");
    assert_eq!(pending["items"][1]["username"], Value::Null);
    member.sync().await.expect("sync");
    let open = get(&member, "/api/v1/invitations").await;
    assert_eq!(open["items"][0]["title"], "An encrypted goal");
    assert_eq!(open["items"][0]["owner"], "gardener");
    assert_eq!(open["items"][0]["ownerUsername"], "gardener");
    assert!(open["items"][0].get("savedName").is_none());
    assert_eq!(member.problems().await[0].code, "KEY_NEW");
    member
        .accept_key(us, &theirs.code, false)
        .await
        .expect("accepted");
    let before_join = member.seen().await.sharing;
    let open = get(&member, "/api/v1/invitations").await;
    assert_eq!(open["items"][0]["title"], "Garden");
    assert_eq!(member.seen().await.sharing, before_join);
    let id = open["items"][0]["id"].as_str().expect("invitation");
    assert_eq!(
        try_ask(&member, "GET", &tasks, "", Value::Null)
            .await
            .status,
        404
    );
    ask(
        &member,
        "POST",
        &format!("/api/v1/invitations/{id}/accept"),
        "",
        Value::Null,
    )
    .await;

    // The member reads, downloads and writes, and sees nothing else.
    assert_ne!(member.seen().await.sharing, before_join);
    let people = get(&member, &members).await;
    assert_eq!(people["items"][0]["savedName"], "gardener");
    assert_eq!(people["items"][0]["username"], "gardener");
    assert_eq!(titles(&member, &tasks).await, ["Dig"]);
    assert_eq!(member.download(&file).await.expect("file").bytes, b"North");
    let revision = data(
        &get(&member, &format!("{PROJECTS}/{inside}")).await,
        "revision",
    )
    .to_owned();
    ask(&member, "POST", &tasks, &revision, json!({"title":"Water"})).await;
    let own = member
        .upload(&list, "Notes.txt", "text/plain", b"Wet")
        .await;
    assert_eq!(own.status, 201);
    let comments = format!("{tasks}/{}/comments", data(&task, "id"));
    ask(
        &member,
        "POST",
        &comments,
        "",
        json!({"body":"@gardener please check"}),
    )
    .await;
    let diary = format!("{PROJECTS}/{outside}");
    assert_eq!(
        try_ask(&member, "GET", &diary, "", Value::Null)
            .await
            .status,
        404
    );
    owner.sync().await.expect("sync");
    assert_eq!(titles(&owner, &tasks).await, ["Dig", "Water"]);
    let notices = get(&owner, "/api/v1/notifications").await;
    let notice = &notices["items"][0];
    assert_eq!(notice["actor"], root["data"]["user"]["displayName"]);
    assert_eq!(notice["actorUsername"], "root");
    assert_eq!(notice["savedName"], "root");
    let spaces = "SELECT id::text FROM sealed_spaces WHERE owner_id=$1 AND kind='project'";
    let space: String = sqlx::query_scalar(spaces)
        .bind(us)
        .fetch_one(&pool)
        .await
        .expect("one shared project");
    let old = sealed_under(&pool, &space).await;

    // A task that moves out of the shared project is gone for the member, with its file, and one
    // that moves in is there.
    let taken = format!("{tasks}/{}", data(&task, "id"));
    let kept = format!("{PROJECTS}/{outside}/tasks/{}", data(&task, "id"));
    let revision = |task: &Value| data(task, "revision").to_owned();
    let current = revision(&get(&owner, &taken).await);
    let to = json!({"projectId":outside});
    ask(&owner, "POST", &format!("{taken}/move"), &current, to).await;
    let removed = "SELECT removed FROM sealed_records WHERE space_id=$1::uuid AND id=$2::uuid AND kind='work'";
    let marker = || {
        sqlx::query_scalar::<_, bool>(removed)
            .bind(&space)
            .bind(data(&task, "id"))
            .fetch_one(&pool)
    };
    assert!(marker().await.expect("moved away"));
    member.sync().await.expect("sync");
    assert_eq!(member.problems().await, []);
    assert_eq!(titles(&member, &tasks).await, ["Water"]);
    assert!(member.download(&file).await.is_err());
    let kept_file = file.replace(&taken, &kept);
    let bytes = owner.download(&kept_file).await.expect("file").bytes;
    assert_eq!(bytes, b"North");
    let current = revision(&get(&owner, &kept).await);
    let back = json!({"projectId":inside,"confirmSharing":true});
    ask(&owner, "POST", &format!("{kept}/move"), &current, back).await;
    assert!(!marker().await.expect("moved back"));
    member.sync().await.expect("sync");
    assert_eq!(member.problems().await, []);
    assert_eq!(titles(&member, &tasks).await, ["Dig", "Water"]);
    assert_eq!(member.download(&file).await.expect("file").bytes, b"North");

    // Whoever leaves reads nothing more, and what is written next has another key.
    let leave = format!("{members}/{them}");
    ask(&member, "DELETE", &leave, "", Value::Null).await;
    assert_eq!(
        try_ask(&member, "GET", &tasks, "", Value::Null)
            .await
            .status,
        404
    );
    // The owner retains the spaces under new keys, and no other account has access.
    owner.sync().await.expect("sync");
    assert_eq!(owner.problems().await, []);
    let renewed = sealed_under(&pool, &space).await;
    assert_eq!(renewed.len(), 1);
    assert!(!old.contains(&renewed[0]));
    assert!(!lies::has_key(&pool, space.parse().expect("project"), them).await);
    let own_keys = sealed_under(&pool, account(&user)).await;
    assert!(own_keys.len() == 1 && !old.contains(&own_keys[0]));
    assert_eq!(titles(&owner, &tasks).await, ["Dig", "Water"]);
    assert_eq!(owner.download(&file).await.expect("file").bytes, b"North");
    let listed = get(&owner, &list).await;
    assert_eq!(listed["total"], 2);

    let reopened = Engine::open(line(&router, &user, false), me(&user), keys, None)
        .await
        .expect("private vault reopens with its key");
    assert_eq!(titles(&reopened, &tasks).await, ["Dig", "Water"]);
    assert_eq!(
        reopened.download(&file).await.expect("file").bytes,
        b"North"
    );
}

/// The server lets an editor write to the space, and cannot see what is in it. The owner's device
/// takes only what belongs there.
#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn an_editor_cannot_replace_what_was_not_shared(pool: DbPool) {
    let (router, user, root) = raw_sessions_with_storage(pool.clone(), None).await;
    let device = line(&router, &user, false);
    let (owner, keys) = start(&device, &user).await;
    let private = create(&owner, PROJECTS, json!({"title":"Diary"})).await;
    let tasks = format!("{PROJECTS}/{private}/tasks");
    let secret = ask(&owner, "POST", &tasks, "1", json!({"title":"Secret"})).await;
    let secret = data(&secret, "id").to_owned();
    let project = create(&owner, PROJECTS, json!({"title":"Beds"})).await;
    let shared_tasks = format!("{PROJECTS}/{project}/tasks");
    ask(&owner, "POST", &shared_tasks, "1", json!({"title":"Dig"})).await;

    let mut editor = Device::new(&router, &root).await;
    let them = me(&root).id;
    let key = owner.key_of(them).await.expect("key").expect("key");
    owner
        .accept_key(them, &key.code, true)
        .await
        .expect("accepted");
    let invite = json!({"account":"root","role":"editor"});
    let members = format!("{PROJECTS}/{project}/members");
    ask(&owner, "POST", &members, "", invite).await;
    let invitations = editor.client.get("/api/v1/sealed/invitations").await.body;
    let space = invitations["items"][0]["spaceId"]
        .as_str()
        .expect("space")
        .to_owned();
    let accept = editor
        .observed(&format!("/api/v1/sealed/spaces/{space}/invitation"))
        .await;
    let joined = editor
        .client
        .write("POST", &accept, None, Value::Null)
        .await;
    assert_eq!(joined.status, StatusCode::NO_CONTENT);
    editor.take_seat(&space).await;
    let group = shared_group(&mut editor, &space, account(&user)).await;

    // A task in the place of the private one, one in the private project, one that names another
    // ID than its own, and something that is no task at all.
    let records = editor.records(&space).await;
    let dig = records
        .iter()
        .find(|record| record["kind"] == "work")
        .expect("task");
    let mut row = open(group.keys(), &space, dig).expect("opens");
    row["item"]["record"]["id"] = json!(secret);
    let [new, other] = [(); 2].map(|()| uuid::Uuid::now_v7().to_string());
    let mut moved = row.clone();
    moved["parent"] = json!({"Project": private});
    moved["item"]["record"]["id"] = json!(new);
    let changes = [(&secret, &row), (&new, &moved), (&other, &row)];
    let mut changes: Vec<Value> = changes
        .into_iter()
        .map(|(id, content)| {
            json!({"spaceId":space,"kind":"work","id":id,"version":1,
                "content":seal(group.keys(), &space, "work", id, 1, content),"fileId":null})
        })
        .collect();
    let id = uuid::Uuid::now_v7().to_string();
    changes.push(json!({"spaceId":space,"kind":"work","id":id,"version":1,
        "content":seal(group.keys(), &space, "work", &id, 1, &json!("nonsense")),"fileId":null}));
    let saved = editor.save(json!(changes)).await;
    assert_eq!(saved.status, StatusCode::OK, "{}", saved.body);

    owner.sync().await.expect("sync");
    assert_eq!(titles(&owner, &tasks).await, ["Secret"]);
    assert_eq!(titles(&owner, &shared_tasks).await, ["Dig"]);
    let problems = owner.problems().await;
    assert_eq!((problems[0].code, problems[0].count), ("UNREADABLE", 4));
    // Everything else goes on.
    ask(&owner, "POST", &shared_tasks, "2", json!({"title":"Water"})).await;

    // An assignment to a stranger that cannot be removed automatically. Even a new device
    // can still open the private project and remove this editor.
    let mut exhausted = open(group.keys(), &space, dig).expect("opens");
    exhausted["item"]["record"]["revision"] = json!(i64::MAX);
    exhausted["item"]["assignees"] = json!([uuid::Uuid::now_v7()]);
    let id = dig["id"].as_str().expect("task");
    let version = dig["version"].as_i64().expect("version") + 1;
    let content = seal(group.keys(), &space, "work", id, version, &exhausted);
    let changes = json!([{"spaceId":space,"kind":"work","id":id,"version":version,
        "content":content,"fileId":null}]);
    let saved = editor.save(changes).await;
    assert_eq!(saved.status, StatusCode::OK, "{}", saved.body);
    let known = Engine::open(device, me(&user), keys.clone(), Some(owner.seen().await))
        .await
        .expect("known device");
    let fresh = Engine::open(line(&router, &user, false), me(&user), keys, None)
        .await
        .expect("new device");
    for engine in [&known, &fresh] {
        assert_eq!(titles(engine, &tasks).await, ["Secret"]);
        assert!(
            engine
                .problems()
                .await
                .iter()
                .any(|problem| problem.code == "ASSIGNMENTS_PENDING" && problem.count == 1)
        );
    }
    ask(
        &fresh,
        "DELETE",
        &format!("{members}/{them}"),
        "",
        Value::Null,
    )
    .await;
    fresh.sync().await.expect("sync");
    assert_eq!(titles(&fresh, &tasks).await, ["Secret"]);
    assert_eq!(titles(&fresh, &shared_tasks).await, ["Dig", "Water"]);
}

async fn confirm_private_invitation(owner: &Engine<Line>, path: &str, body: &Value) -> Call {
    let mut call = Call {
        method: "POST".to_owned(),
        path: path.to_owned(),
        headers: Vec::new(),
        payload: Payload::Json(body.to_string()),
    };
    let reply = owner.request(call.clone()).await;
    assert_eq!(reply.code(), Some("KEY_CONFIRM"));
    let prompt: Value = serde_json::from_slice(&reply.body).expect("key confirmation");
    crate::device::confirm_contact(&mut call, &prompt["details"]["key"]);
    call
}

async fn interrupt_membership_invite(
    owner: &Engine<Line>,
    wire: &Line,
    call: Call,
    account: Uuid,
    interruption: InvitationInterruption,
) {
    assert!(
        wire.interrupt_invitation
            .replace(Some((account, interruption)))
            .is_none()
    );
    let reply = owner.request(call).await;
    assert!(
        wire.interrupt_invitation.get().is_none(),
        "no invitation was sent"
    );
    assert_eq!(reply.code(), Some("OFFLINE"));
}

/// Both an undelivered invitation and a lost response can be recovered.
#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn sharing_continues_after_an_interruption(pool: DbPool) {
    let (router, user, root) = raw_sessions_with_storage(pool.clone(), None).await;
    let other = crate::register(&router, "observer", None).await;
    let line = line(&router, &user, false);
    let (owner, _) = start_private(&line, &user).await;
    let mut people = Vec::new();
    for session in [&root, &other] {
        let (engine, keys) = start_private(&self::line(&router, session, false), session).await;
        let (us, them) = (me(&user).id, me(session).id);
        let key = engine.key_of(us).await.expect("key").expect("key");
        engine
            .accept_key(us, &key.code, true)
            .await
            .expect("accepted");
        owner
            .accept_key(them, &key.own, true)
            .await
            .expect("accepted");
        people.push((engine, them, keys));
    }
    let goal = create(&owner, "/api/v1/goals", json!({"title":"Garden"})).await;
    let project = create(&owner, PROJECTS, json!({"title":"Beds","goalId":goal})).await;
    let tasks = format!("{PROJECTS}/{project}/tasks");
    ask(&owner, "POST", &tasks, "1", json!({"title":"Dig"})).await;
    let members = format!("/api/v1/goals/{goal}/members");
    let names = [
        ("root", InvitationInterruption::Request),
        ("observer", InvitationInterruption::Answer),
    ];
    for ((name, interruption), (engine, account, _)) in names.into_iter().zip(&people) {
        let invite = json!({"account":name,"role":"viewer"});
        let confirmed = confirm_private_invitation(&owner, &members, &invite).await;
        interrupt_membership_invite(&owner, &line, confirmed, *account, interruption).await;
        owner
            .sync()
            .await
            .expect("recover the interrupted invitation");
        assert!(owner.problems().await.is_empty());
        assert_eq!(titles(&owner, &tasks).await, ["Dig"]);
        if matches!(interruption, InvitationInterruption::Request) {
            engine.sync().await.expect("no invitation committed");
            assert_eq!(get(engine, "/api/v1/invitations").await["total"], 0);
            ask(&owner, "POST", &members, "", invite).await;
        }
        engine.sync().await.expect("sync");
        let open = get(engine, "/api/v1/invitations").await;
        assert_eq!(open["total"], 1);
        assert_eq!(open["items"][0]["title"], "Garden");
        let id = open["items"][0]["id"].as_str().expect("invitation");
        let accept = format!("/api/v1/invitations/{id}/accept");
        ask(engine, "POST", &accept, "", Value::Null).await;
        assert_eq!(titles(engine, &tasks).await, ["Dig"]);
    }

    // One of two is removed: the other one keeps reading, under a new key.
    let (removed, id, _) = &people[0];
    let old = groups(&pool, me(&user).id).await;
    let removal = format!("{members}/{id}");
    lies::remove_with_lost_decision_answer(&owner, &line, &removal).await;
    owner.sync().await.expect("recover the interrupted removal");
    assert!(!lies::has_key(&pool, goal.parse().expect("goal"), *id).await);
    assert!(owner.problems().await.is_empty());
    let new = groups(&pool, me(&user).id).await;
    assert_eq!(new.len(), 2);
    assert!(new.iter().all(|kid| !old.contains(kid)));
    ask(
        &owner,
        "PATCH",
        &format!("{PROJECTS}/{project}"),
        "2",
        json!({"title":"New beds"}),
    )
    .await;
    let (stays, _, stays_keys) = &people[1];
    stays.sync().await.expect("sync");
    let beds = get(stays, &format!("{PROJECTS}/{project}")).await;
    assert_eq!(data(&beds, "title"), "New beds");
    removed.sync().await.expect("sync");
    assert_eq!(
        get(removed, "/api/v1/shared").await["data"]["goals"],
        json!([])
    );
    assert_eq!(
        try_ask(removed, "GET", &tasks, "", Value::Null)
            .await
            .status,
        404
    );

    let fresh = Engine::open(
        self::line(&router, &other, false),
        me(&other),
        stays_keys.clone(),
        None,
    )
    .await
    .expect("a new device opens the remaining member's vault");
    let shared = get(&fresh, "/api/v1/shared").await;
    assert_eq!(shared["data"]["goals"][0]["goal"]["title"], "Garden");
    assert_eq!(titles(&fresh, &tasks).await, ["Dig"]);
}

/// The current keys of the groups behind the shared spaces of an account.
async fn groups(pool: &DbPool, owner: uuid::Uuid) -> Vec<String> {
    sqlx::query_scalar(
        "SELECT g.kid FROM auth.sharing_groups g JOIN sealed_spaces s ON s.id=g.id
         WHERE s.owner_id=$1",
    )
    .bind(owner)
    .fetch_all(pool)
    .await
    .expect("groups")
}
