//! The program against a real server.

#[cfg(all(target_os = "linux", feature = "backup-acceptance"))]
#[path = "connector/backup_acceptance.rs"]
mod backup_acceptance;

#[path = "connector/tools.rs"]
mod tools;

use std::cell::RefCell;
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use milestones_api::{AppConfig, AppDependencies, LocalAttachments, create_app};
use milestones_client::{Call, Engine, Me, Payload, Seen, Server};
use milestones_database::operations::migrate;
use milestones_database::{DbPool, Env};
use milestones_mcp::commands::{Commands, Terminal};
use milestones_mcp::{Access, Bridge, Changes, Error, Http, Location, Profile};
use rsauth::ports::{RandomTokens, TokenIssuer};
use rsauth::vault::{Access as VaultAccess, Keys, OsRandom, RecoveryKey, VaultError, new_id};
use rsauth::{AuthConfig, EncryptionConfig, RsAuth, Signups, base64url, opaque};
use serde_json::{Value, json};
use uuid::Uuid;
use zeroize::Zeroizing;

const NAME: &str = "gardener";
const PASSWORD: &str = "a disposable test password";
const PASSPHRASE: &str = "seven quiet lanterns over the harbour";
const SECRET: &str = "Rhubarb";

/// Types these answers, in order.
#[derive(Clone, Default)]
struct Typist {
    answers: Rc<RefCell<VecDeque<&'static str>>>,
    said: Rc<RefCell<Vec<String>>>,
}

impl Terminal for Typist {
    fn say(&mut self, text: &str) {
        self.said.borrow_mut().push(text.to_owned());
    }

    fn ask(&mut self, question: &str) -> Result<String, Error> {
        let answer = self.answers.borrow_mut().pop_front();
        Ok(answer
            .unwrap_or_else(|| panic!("asked for {question}"))
            .to_owned())
    }

    fn secret(&mut self, question: &str) -> Result<Zeroizing<String>, Error> {
        self.ask(question).map(Zeroizing::new)
    }
}

struct World {
    pool: DbPool,
    url: String,
    session: Value,
    folder: PathBuf,
}

async fn send(http: &Http, method: &str, path: &str, body: Value) -> Value {
    let call = Call {
        method: method.to_owned(),
        path: path.to_owned(),
        headers: Vec::new(),
        payload: Payload::Json(body.to_string()),
    };
    let reply = http.send(call).await.expect("an answer");
    let text = String::from_utf8_lossy(&reply.body);
    assert!(reply.is_success(), "{method} {path}: {text}");
    serde_json::from_slice(&reply.body).unwrap_or_default()
}

impl World {
    async fn new(pool: DbPool) -> Self {
        Self::with_registration(pool, Signups::Off).await
    }

    async fn with_registration(pool: DbPool, registration: Signups) -> Self {
        Self::in_folder(pool, registration, &std::env::temp_dir()).await
    }

    async fn in_folder(pool: DbPool, registration: Signups, parent: &Path) -> Self {
        migrate::prepare(&pool, true).await.expect("migrate");
        let (setup, key) = (RandomTokens.issue().0, RandomTokens.issue().0);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("port");
        let url = format!("http://{}", listener.local_addr().expect("address"));
        let config = AuthConfig::builder()
            .setup_token(setup.expose())
            .opaque_setup(opaque::generate_setup())
            .registration(registration)
            .public_url(&url)
            .encryption(EncryptionConfig::new(key.expose()).expect("key"))
            .access_tokens(true)
            .build()
            .expect("configuration");
        let auth = RsAuth::builder().pool(pool.clone()).config(config);
        let folder = parent.join(format!("milestones-mcp-{}", Uuid::now_v7()));
        std::fs::create_dir(&folder).expect("folder");
        let files = LocalAttachments::open(&folder.join("server"), pool.clone()).await;
        let config = AppConfig::parse(&Env::from([
            ("ENVIRONMENT", "local"),
            ("DB_HOST", "127.0.0.1"),
            ("DB_PORT", "1"),
            ("DB_NAME", "test"),
            ("DB_USER", "postgres"),
            ("DB_PASSWORD", "test"),
        ]));
        let app = create_app(AppDependencies {
            stream_shutdown: Default::default(),
            config: config.expect("configuration"),
            db: pool.clone(),
            auth: auth.build().await.expect("provider"),
            attachments: Some(Arc::new(files.expect("storage"))),
        });
        tokio::spawn(async move { axum::serve(listener, app).await });

        let session = register(&url, NAME, Some(setup.expose())).await;
        Self {
            pool,
            url,
            session,
            folder,
        }
    }

    fn http(&self) -> Http {
        let token = self.session["data"]["token"].as_str();
        Http::new(&self.url, token).expect("server")
    }

    fn owner(&self) -> Uuid {
        self.session["data"]["user"]["id"]
            .as_str()
            .expect("account ID")
            .parse()
            .expect("UUID")
    }

    async fn device(&self) -> Engine<Http> {
        let me = Me {
            id: self.owner(),
            name: "Gardener".to_owned(),
            username: NAME.to_owned(),
        };
        Engine::connect(self.http(), me, None, None)
            .await
            .expect("opens automatically")
    }

    async fn private(&self, engine: &Engine<Http>) {
        let random = &mut OsRandom;
        let keys = Keys::generate(random);
        let (first, second) = (new_id(random), new_id(random));
        let recovery = RecoveryKey::generate(random);
        let slots = vec![
            keys.recovery(random, &first, "Recovery key", &recovery)
                .expect("recovery key"),
            keys.passphrase(random, &second, "Passphrase", PASSPHRASE)
                .expect("passphrase"),
        ];
        engine
            .only_my_devices(keys, slots)
            .await
            .expect("makes vault private");
    }

    async fn private_device(&self) -> Engine<Http> {
        let engine = self.device().await;
        self.private(&engine).await;
        engine
    }

    fn location(&self) -> Location {
        Location::File(self.folder.join("profile.json"))
    }

    fn changes(&self) -> Changes {
        Changes::new(self.folder.join("changes.json"))
    }

    fn bridge(&self) -> Bridge {
        Bridge::new(self.location(), self.changes())
    }

    async fn run(&self, line: &str, answers: &[&'static str]) -> Result<String, Error> {
        let mut words = line.split_whitespace().map(str::to_owned);
        let command = words.next().expect("a command");
        self.run_at(
            self.location(),
            &command,
            &words.collect::<Vec<_>>(),
            answers,
        )
        .await
    }

    async fn run_at(
        &self,
        location: Location,
        command: &str,
        arguments: &[String],
        answers: &[&'static str],
    ) -> Result<String, Error> {
        let terminal = Typist::default();
        terminal.answers.borrow_mut().extend(answers);
        let commands = Commands {
            name: "default".to_owned(),
            location,
            changes: self.changes(),
            terminal: terminal.clone(),
        };
        commands.run(command, arguments).await?;
        assert!(terminal.answers.borrow().is_empty(), "not asked for all");
        Ok(terminal.said.borrow().join("\n"))
    }

    async fn login(&self, options: &str, answers: &[&'static str]) -> Result<String, Error> {
        let line = format!("login --server {} --username {NAME} {options}", self.url);
        self.run(&line, answers).await
    }
}

async fn register(url: &str, username: &str, setup: Option<&str>) -> Value {
    let http = Http::new(url, None).expect("server");
    let (registration, request) =
        opaque::Registration::start(PASSWORD, rsauth::Password::DEFAULT_MIN_CHARS).expect("start");
    let body = json!({"username": username, "registrationRequest": base64url::encode(&request)});
    let started = send(&http, "POST", "/api/auth/opaque/register/start", body).await;
    let started = &started["data"];
    let response = started["registrationResponse"].as_str().expect("response");
    let response = base64url::decode(response).expect("response");
    let record = registration.finish(PASSWORD, &response).expect("finish");
    let body = json!({
        "registration": started["registration"], "displayName": "Gardener",
        "setupToken": setup, "registrationRecord": base64url::encode(&record.upload),
    });
    send(&http, "POST", "/api/auth/opaque/register/finish", body).await
}

async fn request(bridge: &mut Bridge, method: &str, params: Value) -> Value {
    let message = json!({"jsonrpc": "2.0", "id": 7, "method": method, "params": params});
    let answer = bridge
        .message(&message.to_string())
        .await
        .expect("an answer");
    assert_eq!(answer["id"], 7);
    answer
}

/// The record that a tool returns, or its error.
async fn call(bridge: &mut Bridge, tool: &str, arguments: Value) -> Result<Value, String> {
    let params = json!({"name": tool, "arguments": arguments});
    let answer = request(bridge, "tools/call", params).await;
    tool_result(&answer)
}

fn tool_result(answer: &Value) -> Result<Value, String> {
    if let Some(message) = answer["error"]["message"].as_str() {
        return Err(message.to_owned());
    }
    let text = answer["result"]["content"][0]["text"].as_str();
    let text = text.expect("text");
    if answer["result"]["isError"] == true {
        return Err(text.to_owned());
    }
    Ok(serde_json::from_str(text).expect("a record"))
}

fn has(folder: &Path, needle: &str) -> bool {
    std::fs::read_dir(folder).expect("folder").any(|entry| {
        let path = entry.expect("entry").path();
        if path.is_dir() {
            return has(&path, needle);
        }
        let bytes = std::fs::read(path).expect("file");
        String::from_utf8_lossy(&bytes).contains(needle)
    })
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn first_login_creates_a_vault_without_prompting_for_a_secret(pool: DbPool) {
    let world = World::new(pool).await;
    let mut bridge = world.bridge();
    assert_eq!(
        bridge
            .message(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#)
            .await,
        None
    );
    let hello = request(
        &mut bridge,
        "initialize",
        json!({"protocolVersion": "2025-06-18"}),
    )
    .await;
    assert_eq!(hello["result"]["protocolVersion"], "2025-06-18");
    let signed_out = call(&mut bridge, "list_projects", json!({})).await;
    assert!(signed_out.unwrap_err().starts_with("Not signed in."));

    let said = world.login("--write", &[PASSWORD]).await.expect("signs in");
    assert!(said.contains("mcpServers"));
    let project = call(&mut bridge, "create_project", json!({"title": "Shed"})).await;
    let project = project.expect("created");
    let profile = world.location().load().unwrap().unwrap();
    assert_eq!(
        profile.seen.as_ref().and_then(|seen| seen.memory.access()),
        Some(VaultAccess::Server)
    );
    let other = world.device().await;
    assert_eq!(other.vault().await.unwrap().access(), VaultAccess::Server);
    let log = world.changes().list().expect("local action log");
    assert_eq!(
        log[0].record,
        project["id"].as_str().and_then(|id| id.parse().ok())
    );
    let undo = json!({"changeId": project["changeId"]});
    call(&mut bridge, "undo_change", undo)
        .await
        .expect("undone");

    // The previous server-held key stops working after another device closes access.
    world.private(&other).await;
    let refused = call(&mut bridge, "create_project", json!({"title": SECRET})).await;
    assert!(refused.unwrap_err().contains("locked"));
    assert!(!has(&world.folder, SECRET));
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn an_encrypted_account_is_used_on_this_computer_only(pool: DbPool) {
    let world = World::new(pool).await;
    let other = world.private_device().await;
    let mut bridge = world.bridge();
    let (project, task) = Box::pin(seed_device_only_account(&world, &mut bridge)).await;
    let read = json!({"taskId": task["id"]});
    let current = Box::pin(sync_device_only_edits(
        &other,
        &mut bridge,
        &project,
        &task,
        &read,
    ))
    .await;
    Box::pin(verify_device_only_undo(
        &world,
        &mut bridge,
        &task,
        &current,
        &read,
    ))
    .await;
    Box::pin(verify_device_only_privacy(
        &world,
        &other,
        &mut bridge,
        &project,
        read,
    ))
    .await;
}

async fn seed_device_only_account(world: &World, bridge: &mut Bridge) -> (Value, Value) {
    let wrong = world
        .login("", &[PASSWORD, "wrong lanterns over the harbour"])
        .await;
    wrong.expect_err("a wrong passphrase");
    let locked = call(bridge, "list_projects", json!({})).await;
    assert!(locked.unwrap_err().contains("locked"));
    world.run("unlock", &[PASSPHRASE]).await.expect("unlocks");

    // Read-only until the person chooses more.
    let create = json!({"title": format!("{SECRET} shed")});
    let refused = call(bridge, "create_project", create.clone()).await;
    assert_eq!(refused.unwrap_err(), "Unknown tool.");
    world.run("access --write", &[]).await.expect("access");
    let project = call(bridge, "create_project", create)
        .await
        .expect("created");
    let task = json!({"projectId": project["id"], "title": format!("{SECRET} roof")});
    let task = call(bridge, "create_task", task).await.expect("created");
    (project, task)
}

async fn sync_device_only_edits(
    other: &Engine<Http>,
    bridge: &mut Bridge,
    project: &Value,
    task: &Value,
    read: &Value,
) -> Value {
    // The other device has it, and this one gets what that one changes.
    other.sync().await.expect("sync");
    let path = format!(
        "/api/v1/projects/{}/tasks/{}",
        project["id"].as_str().expect("ID"),
        task["id"].as_str().expect("ID")
    );
    let edit = |revision: &Value, title: &str| Call {
        method: "PATCH".to_owned(),
        path: path.clone(),
        headers: vec![("if-match".to_owned(), format!("\"{revision}\""))],
        payload: Payload::Json(json!({"title": title}).to_string()),
    };
    let reply = other.request(edit(&task["revision"], "Tiles")).await;
    assert!(
        reply.is_success(),
        "{}",
        String::from_utf8_lossy(&reply.body)
    );
    let current = call(bridge, "get_task", read.clone()).await.expect("read");
    assert_eq!(current["title"], "Tiles");

    let file =
        json!({"taskId": task["id"], "fileName": "plan.txt", "text": format!("{SECRET} plan")});
    let file = call(bridge, "add_attachment", file).await.expect("added");
    let wanted = json!({"name": "read_attachment", "arguments": {
        "taskId": task["id"], "attachmentId": file["id"],
    }});
    let answer = request(bridge, "tools/call", wanted).await;
    assert_eq!(
        answer["result"]["content"][1]["text"],
        format!("{SECRET} plan")
    );
    current
}

async fn verify_device_only_undo(
    world: &World,
    bridge: &mut Bridge,
    task: &Value,
    current: &Value,
    read: &Value,
) {
    let rename = json!({"taskId": task["id"], "revision": current["revision"], "title": "Slate"});
    let renamed = call(bridge, "update_task", rename.clone())
        .await
        .expect("renamed");
    call(bridge, "update_task", rename)
        .await
        .expect_err("an old revision");
    let restricted = format!("access --project {}", Uuid::now_v7());
    world
        .run(&restricted, &[])
        .await
        .expect("read-only access for another project");
    let argument = json!({"changeId":renamed["changeId"]});
    assert_eq!(
        call(bridge, "undo_change", argument).await.unwrap_err(),
        "Unknown tool."
    );
    let undo = format!("undo {}", renamed["changeId"].as_str().expect("change"));
    world
        .run(&undo, &[])
        .await
        .expect("owner can undo without restoring AI access");
    world
        .run("access --write", &[])
        .await
        .expect("restore fixture access");
    world.run(&undo, &[]).await.expect_err("undone already");
    let current = call(bridge, "get_task", read.clone()).await.expect("read");
    assert_eq!(current["title"], "Tiles");
    let outcomes: Vec<_> = world
        .changes()
        .list()
        .expect("changes")
        .into_iter()
        .map(|change| (change.tool, change.outcome, change.undone_at.is_some()))
        .collect();
    let expected = [
        ("create_project", "succeeded", false),
        ("create_task", "succeeded", false),
        ("add_attachment", "succeeded", false),
        ("update_task", "succeeded", true),
        ("update_task", "failed", false),
        ("undo_change", "succeeded", false),
        ("undo_change", "failed", false),
    ];
    let expected = expected.map(|(tool, outcome, undone)| (tool.into(), outcome.into(), undone));
    assert_eq!(outcomes, expected);
}

async fn verify_device_only_privacy(
    world: &World,
    other: &Engine<Http>,
    bridge: &mut Bridge,
    project: &Value,
    read: Value,
) {
    // Neither the server nor the files of this program have any content.
    assert!(!has(&world.folder, SECRET));
    assert!(!has(&world.folder, "Tiles"));
    let sealed: String =
        sqlx::query_scalar("SELECT string_agg(to_jsonb(r)::text, '') FROM sealed_records r")
            .fetch_one(&world.pool)
            .await
            .expect("records");
    assert!(!sealed.contains(SECRET));
    let logged: i64 = sqlx::query_scalar("SELECT count(*) FROM mcp_actions")
        .fetch_one(&world.pool)
        .await
        .expect("log");
    assert_eq!(logged, 0);

    // A selected project, and one that is kept out of the Assistant.
    let selected = format!("access --project {}", Uuid::now_v7());
    world.run(&selected, &[]).await.expect("access");
    call(bridge, "get_task", read.clone())
        .await
        .expect_err("not selected");
    world.run("access", &[]).await.expect("access");
    call(bridge, "get_task", read.clone())
        .await
        .expect("selected");
    let project = project["id"].as_str().expect("ID");
    let private = Call {
        method: "PUT".to_owned(),
        path: format!("/api/v1/ai/projects/{project}/privacy"),
        headers: Vec::new(),
        payload: Payload::Json(json!({"excluded": true}).to_string()),
    };
    assert!(other.request(private).await.is_success());
    call(bridge, "get_task", read.clone())
        .await
        .expect_err("private");

    world.run("lock", &[]).await.expect("locks");
    let locked = call(bridge, "get_task", read).await;
    assert!(locked.unwrap_err().contains("locked"));
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn a_missing_private_vault_blocks_writes_even_after_signing_in_again(pool: DbPool) {
    let world = World::new(pool).await;
    world.private_device().await;
    world
        .login("--write", &[PASSWORD, PASSPHRASE])
        .await
        .expect("signs in");
    let mut bridge = world.bridge();
    call(&mut bridge, "list_projects", json!({}))
        .await
        .expect("read");

    sqlx::query("DELETE FROM auth.vaults WHERE user_id = $1")
        .bind(world.owner())
        .execute(&world.pool)
        .await
        .expect("simulate a server withholding the private vault");
    let create = json!({"title": SECRET});
    for mut bridge in [bridge, world.bridge()] {
        let refused = call(&mut bridge, "create_project", create.clone()).await;
        assert!(refused.unwrap_err().contains("cannot prove"));
    }

    // Case and a trailing slash cannot reset this device's memory.
    world.run("logout", &[]).await.expect("signs out");
    let device = world.location().device(&world.url, "Gardener");
    assert!(device.is_some(), "strangers cannot lock this computer out");
    let line = format!("login --server {}/ --username Gardener", world.url);
    let refused = world.run(&line, &[PASSWORD]).await;
    assert!(matches!(refused, Err(Error::Vault(VaultError::Unproven))));
    assert!(
        call(&mut world.bridge(), "create_project", create)
            .await
            .is_err()
    );
    let vaults: i64 = sqlx::query_scalar("SELECT count(*) FROM auth.vaults WHERE user_id = $1")
        .bind(world.owner())
        .fetch_one(&world.pool)
        .await
        .unwrap();
    assert_eq!(vaults, 0);
    assert!(!has(&world.folder, SECRET));
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn a_server_that_goes_back_needs_the_word_of_the_person(pool: DbPool) {
    let world = World::new(pool.clone()).await;
    let other = world.private_device().await;
    let older = other.vault().await.expect("earlier verified vault");
    let extra = Uuid::now_v7();
    let recovery = RecoveryKey::generate(&mut OsRandom);
    let newer = other
        .change_vault(|change, keys| {
            let slot = keys.recovery(
                &mut OsRandom,
                &extra.to_string(),
                "Another recovery key",
                &recovery,
            )?;
            Ok(change.insert(slot))
        })
        .await
        .expect("advance the private vault without changing sharing");

    let secrets = [PASSWORD, PASSPHRASE];
    world.login("", &secrets).await.expect("signs in");
    let list = async || call(&mut world.bridge(), "list_projects", json!({})).await;
    list().await.expect("read");
    let profile = world.location().load().expect("profile").expect("profile");
    let seen = profile.seen.as_ref().expect("seen");
    assert_eq!(seen.memory.epoch(), newer.epoch);
    assert!(seen.sharing.is_some() && seen.settled.is_some());

    let mut restore = pool.begin().await.expect("fixture transaction");
    sqlx::query("DELETE FROM auth.vault_slots WHERE user_id = $1 AND id = $2")
        .bind(world.owner())
        .bind(extra)
        .execute(&mut *restore)
        .await
        .expect("restore slots");
    sqlx::query("UPDATE auth.vaults SET epoch = $2, seal = $3 WHERE user_id = $1")
        .bind(world.owner())
        .bind(older.epoch)
        .bind(&older.seal)
        .execute(&mut *restore)
        .await
        .expect("restore the authentic older header");
    restore.commit().await.expect("restore");

    let refused = list().await.unwrap_err();
    assert!(refused.contains("older keys"), "{refused}");
    world.run("logout", &[]).await.expect("signs out");
    let refused = world.login("", &[PASSWORD]).await;
    assert!(matches!(refused, Err(Error::Older)));
    let refused = world.run("unlock --server-restored", &["yes"]).await;
    assert!(matches!(refused, Err(Error::Refused(_))));
    assert!(list().await.is_err());

    let restored = "unlock --server-restored";
    let answers = ["RESTORED", PASSPHRASE];
    world.run(restored, &answers).await.expect("unlocks");
    list().await.expect("read");
    let profile = world.location().load().unwrap().unwrap();
    let reviewed = profile.seen.as_ref().unwrap();
    assert_eq!(reviewed.memory.epoch(), older.epoch);
    assert_eq!(reviewed.sharing, seen.sharing);
    assert!(reviewed.restored_at.is_some());
}

#[cfg(unix)]
#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn local_backups_follow_consent_and_project_scope(pool: DbPool) {
    check_local_backup(pool, false).await;
}

#[cfg(unix)]
#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn local_backups_work_with_device_only_keys(pool: DbPool) {
    check_local_backup(pool, true).await;
}

#[cfg(unix)]
async fn check_local_backup(pool: DbPool, private: bool) {
    let world = World::with_registration(pool, Signups::Open).await;
    let editor = if private {
        world.private_device().await
    } else {
        world.device().await
    };
    let passwords: &[&str] = if private {
        &[PASSWORD, PASSPHRASE]
    } else {
        &[PASSWORD]
    };
    world
        .login("--write", passwords)
        .await
        .expect("local sign-in");
    let mut bridge = world.bridge();
    check_backup_disabled(&mut bridge).await;
    let projects = seed_backup_scope(&mut bridge, &editor).await;
    let folder = enable_local_backup(&world, &mut bridge, &projects).await;
    let summary = call(&mut bridge, "create_backup", json!({}))
        .await
        .expect("verified backup");
    verify_backup_summary(&summary, &folder);
    let (file, bytes) = verify_scoped_archive(&world, &folder, &projects, &summary);
    Box::pin(restore_backup_fixture(&world.url, bytes.clone())).await;
    let mut restarted =
        check_restarted_backup(&world, &projects, &folder, &file, bytes, &summary).await;
    check_backup_revoked(&world, &mut restarted, &file).await;
    std::fs::remove_dir_all(&world.folder).unwrap();
}

#[cfg(unix)]
struct BackupScope {
    goal: Value,
    allowed: Value,
    hidden: Value,
    other: Value,
}

#[cfg(unix)]
impl BackupScope {
    fn limit(&self) -> String {
        format!(
            "access --project {} --project {}",
            self.allowed["id"].as_str().unwrap(),
            self.hidden["id"].as_str().unwrap()
        )
    }
}

#[cfg(unix)]
async fn check_backup_disabled(bridge: &mut Bridge) {
    let disabled = request(bridge, "tools/list", json!({})).await;
    assert!(!disabled.to_string().contains("create_backup"));
    assert!(!disabled.to_string().contains("get_backup"));
    assert!(call(bridge, "create_backup", json!({})).await.is_err());
}

#[cfg(unix)]
async fn seed_backup_scope(bridge: &mut Bridge, editor: &Engine<Http>) -> BackupScope {
    let goal = call(bridge, "create_goal", json!({"title":"Unselected goal"}))
        .await
        .unwrap();
    let allowed = call(
        bridge,
        "create_project",
        json!({"title":"Allowed planning", "goalId":goal["id"]}),
    )
    .await
    .unwrap();
    let hidden = call(
        bridge,
        "create_project",
        json!({"title":"Withheld planning"}),
    )
    .await
    .unwrap();
    let other = call(
        bridge,
        "create_project",
        json!({"title":"Unselected planning"}),
    )
    .await
    .unwrap();
    let task = call(
        bridge,
        "create_task",
        json!({"projectId":allowed["id"], "title":"Allowed task"}),
    )
    .await
    .unwrap();
    call(
        bridge,
        "add_attachment",
        json!({"taskId":task["id"], "fileName":"plan.txt", "text":"Verified attachment bytes"}),
    )
    .await
    .unwrap();
    editor
        .sync()
        .await
        .expect("read the projects created on the other device");
    let privacy = editor
        .request(Call {
            method: "PUT".to_owned(),
            path: format!(
                "/api/v1/ai/projects/{}/privacy",
                hidden["id"].as_str().unwrap()
            ),
            headers: Vec::new(),
            payload: Payload::Json(json!({"excluded":true}).to_string()),
        })
        .await;
    assert!(privacy.is_success(), "{:?}", privacy.code());
    BackupScope {
        goal,
        allowed,
        hidden,
        other,
    }
}

#[cfg(unix)]
async fn enable_local_backup(
    world: &World,
    bridge: &mut Bridge,
    projects: &BackupScope,
) -> PathBuf {
    world
        .run(&projects.limit(), &[])
        .await
        .expect("read-only access");
    let folder = std::fs::canonicalize(&world.folder)
        .unwrap()
        .join("archives");
    let command = format!("backups --folder {} --no-password", folder.display());
    world.run(&command, &[]).await.expect("consent");
    let enabled = request(bridge, "tools/list", json!({})).await;
    for name in ["create_backup", "get_backup"] {
        assert!(enabled.to_string().contains(name));
    }
    assert!(
        call(bridge, "create_backup", json!({"folder":"/elsewhere"}))
            .await
            .is_err()
    );
    folder
}

#[cfg(unix)]
fn verify_backup_summary(summary: &Value, folder: &Path) {
    assert_eq!(summary["projects"], 1);
    assert_eq!(summary["goals"], 0);
    assert_eq!(summary["tasks"], 1);
    assert_eq!(summary["attachments"], 1);
    assert_eq!(summary["partial"], true);
    assert_eq!(summary["canReplace"], false);
    assert!(!summary["omissions"].as_array().unwrap().is_empty());
    for marker in [
        "Allowed planning",
        "Allowed task",
        "Withheld planning",
        PASSWORD,
        folder.to_str().unwrap(),
    ] {
        assert!(!summary.to_string().contains(marker));
    }
}

#[cfg(unix)]
fn verify_scoped_archive(
    world: &World,
    folder: &Path,
    projects: &BackupScope,
    summary: &Value,
) -> (PathBuf, Vec<u8>) {
    let file = folder.join(summary["filename"].as_str().unwrap());
    let bytes = std::fs::read(&file).unwrap();
    let contains = |needle: &str| {
        bytes
            .windows(needle.len())
            .any(|part| part == needle.as_bytes())
    };
    assert!(contains("Allowed task"));
    assert!(contains("Verified attachment bytes"));
    for marker in [
        "Unselected goal",
        "Withheld planning",
        "Unselected planning",
        projects.goal["id"].as_str().unwrap(),
        projects.hidden["id"].as_str().unwrap(),
        projects.other["id"].as_str().unwrap(),
    ] {
        assert!(!contains(marker), "{marker}");
    }
    let (preview, full) =
        milestones_client::check_saved_backup(bytes.clone(), None, world.owner()).unwrap();
    assert!(!full);
    assert_eq!(
        (preview.projects, preview.tasks, preview.attachments),
        (1, 1, 1)
    );
    (file, bytes)
}

#[cfg(unix)]
async fn check_restarted_backup(
    world: &World,
    projects: &BackupScope,
    folder: &Path,
    file: &Path,
    bytes: Vec<u8>,
    summary: &Value,
) -> Bridge {
    let mut restarted = world.bridge();
    assert_eq!(
        call(&mut restarted, "get_backup", json!({})).await.unwrap(),
        *summary
    );
    for count in 0..19 {
        std::fs::File::create(folder.join(format!("milestones-quota-{count}.zip"))).unwrap();
    }
    let refused = call(&mut restarted, "create_backup", json!({}))
        .await
        .unwrap_err();
    assert!(refused.contains("already 20"));
    assert_eq!(std::fs::read(file).unwrap(), bytes);
    let command = format!(
        "access --project {}",
        projects.other["id"].as_str().unwrap()
    );
    world
        .run(&command, &[])
        .await
        .expect("changed project scope");
    assert!(
        call(&mut restarted, "get_backup", json!({}))
            .await
            .unwrap()
            .is_null()
    );
    world
        .run(&projects.limit(), &[])
        .await
        .expect("original scope");
    let mut changed = bytes;
    changed[0] ^= 1;
    std::fs::write(file, changed).unwrap();
    assert!(call(&mut restarted, "get_backup", json!({})).await.is_err());
    restarted
}

#[cfg(unix)]
async fn check_backup_revoked(world: &World, restarted: &mut Bridge, file: &Path) {
    world.run("backups --off", &[]).await.expect("stop");
    assert!(call(restarted, "get_backup", json!({})).await.is_err());
    assert!(file.is_file());
    let log = world.changes().list().unwrap();
    let mut outcomes = log.iter().filter(|change| change.tool == "create_backup");
    let success = outcomes.next().unwrap();
    assert_eq!(success.outcome, "succeeded");
    assert!(!success.can_undo());
    assert_eq!(outcomes.next().unwrap().outcome, "failed");
    assert!(outcomes.next().is_none());
}

#[cfg(unix)]
#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn local_backups_keep_deleted_assistant_excluded_projects_private(pool: DbPool) {
    let world = World::with_registration(pool, Signups::Open).await;
    let editor = world.device().await;
    world.login("--write", &[PASSWORD]).await.unwrap();
    let mut bridge = world.bridge();
    call(
        &mut bridge,
        "create_project",
        json!({"title":"Visible project"}),
    )
    .await
    .unwrap();
    let folder = std::fs::canonicalize(&world.folder)
        .unwrap()
        .join("archives");
    let consent = format!("backups --folder {} --no-password", folder.display());
    world.run(&consent, &[]).await.unwrap();
    let full = call(&mut bridge, "create_backup", json!({})).await.unwrap();
    assert_eq!(full["canReplace"], true);
    let hidden = call(
        &mut bridge,
        "create_project",
        json!({"title":"Hidden project"}),
    )
    .await
    .unwrap();
    let hidden_id = hidden["id"].as_str().unwrap();
    editor.sync().await.unwrap();

    let privacy = editor
        .request(Call {
            method: "PUT".to_owned(),
            path: format!("/api/v1/ai/projects/{hidden_id}/privacy"),
            headers: Vec::new(),
            payload: Payload::Json(json!({"excluded":true}).to_string()),
        })
        .await;
    assert!(privacy.is_success(), "{:?}", privacy.code());
    let path = format!("/api/v1/projects/{hidden_id}");
    let project = read_backup_fixture(&editor, &path).await;
    let revision = project["data"]["revision"].as_str().unwrap();
    let deleted = editor
        .request(Call {
            method: "DELETE".to_owned(),
            path,
            headers: vec![("if-match".to_owned(), format!("\"{revision}\""))],
            payload: Payload::Empty,
        })
        .await;
    assert!(deleted.is_success(), "{:?}", deleted.code());
    assert!(
        call(&mut bridge, "get_backup", json!({}))
            .await
            .unwrap()
            .is_null()
    );

    let partial = call(&mut bridge, "create_backup", json!({})).await.unwrap();
    assert_eq!(partial["projects"], 1);
    assert_eq!(partial["partial"], true);
    assert_eq!(partial["canReplace"], false);
    let bytes = std::fs::read(folder.join(partial["filename"].as_str().unwrap())).unwrap();
    assert!(
        !bytes
            .windows(hidden_id.len())
            .any(|part| part == hidden_id.as_bytes())
    );
    let (preview, replaces) =
        milestones_client::check_saved_backup(bytes, None, world.owner()).unwrap();
    assert_eq!(preview.projects, 1);
    assert!(!replaces);
    std::fs::remove_dir_all(&world.folder).unwrap();
}

#[cfg(unix)]
async fn restore_backup_fixture(url: &str, bytes: Vec<u8>) {
    let receiver = register(url, "receiver", None).await;
    let receiver_user = &receiver["data"]["user"];
    let token = receiver["data"]["token"].as_str().unwrap();
    let recipient = Engine::connect(
        Http::new(url, Some(token)).unwrap(),
        Me {
            id: receiver_user["id"].as_str().unwrap().parse().unwrap(),
            name: receiver_user["displayName"].as_str().unwrap().to_owned(),
            username: "receiver".to_owned(),
        },
        None,
        None,
    )
    .await
    .unwrap();
    let transfer = recipient
        .preview_backup(bytes.clone(), None)
        .await
        .unwrap()
        .transfer_token
        .expect("a new account can transfer the backed-up project");
    recipient
        .transfer_backup(bytes, None, transfer)
        .await
        .unwrap();
    let projects = read_backup_fixture(&recipient, "/api/v1/projects").await;
    assert_eq!(projects["total"], 1);
    let project = &projects["items"][0];
    assert_eq!(project["title"], "Allowed planning");
    let tasks = format!("/api/v1/projects/{}/tasks", project["id"].as_str().unwrap());
    let saved = read_backup_fixture(&recipient, &tasks).await;
    assert_eq!(saved["total"], 1);
    let task = &saved["items"][0];
    assert_eq!(task["title"], "Allowed task");
    let attachments = format!("{tasks}/{}/attachments", task["id"].as_str().unwrap());
    let saved = read_backup_fixture(&recipient, &attachments).await;
    let file_id = saved["items"][0]["id"].as_str().unwrap();
    let restored = recipient
        .download(&format!("{attachments}/{file_id}"))
        .await
        .unwrap();
    assert_eq!(restored.file_name, "plan.txt");
    assert_eq!(restored.bytes, b"Verified attachment bytes");
}

#[cfg(unix)]
async fn read_backup_fixture(device: &Engine<Http>, path: &str) -> Value {
    let reply = device
        .request(Call {
            method: "GET".to_owned(),
            path: path.to_owned(),
            headers: Vec::new(),
            payload: Payload::Empty,
        })
        .await;
    assert!(reply.is_success(), "{:?}", reply.code());
    serde_json::from_slice(&reply.body).expect("planning response")
}

#[test]
fn what_a_program_saw_does_not_undo_a_lock() {
    let file = std::env::temp_dir().join(format!("milestones-mcp-{}.json", Uuid::now_v7()));
    let location = Location::File(file.clone());
    let mut running = Profile {
        server: "https://example.com".to_owned(),
        username: NAME.to_owned(),
        seen: None,
        account: None,
        token: None,
        keys: Some("key".to_owned()),
        access: Access::default(),
        backups: None,
        backup_cleanup: Vec::new(),
    };
    let mut locked = running.clone();
    locked.keys = None;
    location.save(&locked).expect("saved");
    let seen = Seen {
        settled: Some("checked".to_owned()),
        ..Seen::default()
    };
    location
        .save_seen(&mut running, seen.clone())
        .expect("left alone");
    assert!(location.load().expect("profile") == Some(locked.clone()));
    location.save_seen(&mut locked, seen).expect("saved");
    assert!(location.load().expect("profile") == Some(locked));
    std::fs::remove_file(file).expect("removed");
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn relogin_replaces_only_the_previous_local_session(pool: DbPool) {
    let world = World::new(pool).await;
    world
        .login("--write", &[PASSWORD])
        .await
        .expect("first login");
    let original = world.location().load().unwrap().unwrap();
    let first = original.token.as_deref().expect("previous session");

    let unrelated = send(
        &world.http(),
        "POST",
        "/api/v1/mcp/connections",
        json!({
            "name":"Independent hosted connection", "write":false, "allowDestructive":false, "projectIds":null
        }),
    ).await;
    let setup = world.session["data"]["token"]
        .as_str()
        .expect("independent sign-in");
    let hosted = unrelated["data"]["token"]
        .as_str()
        .expect("independent hosted credential");
    let status = async |token: &str| {
        let http = Http::new(&world.url, Some(token)).unwrap();
        http.send(Call {
            method: "GET".to_owned(),
            path: "/api/auth/me".to_owned(),
            headers: Vec::new(),
            payload: Payload::Empty,
        })
        .await
        .unwrap()
        .status
    };
    let tool_status = async |token: &str| {
        let http = Http::new(&world.url, Some(token)).unwrap();
        let body = json!({"jsonrpc":"2.0","id":1,"method":"tools/list","params":{}});
        http.send(Call {
            method: "POST".to_owned(),
            path: "/mcp".to_owned(),
            headers: vec![(
                "accept".to_owned(),
                "application/json, text/event-stream".to_owned(),
            )],
            payload: Payload::Json(body.to_string()),
        })
        .await
        .unwrap()
        .status
    };
    assert_eq!(status(first).await, 200);
    assert_eq!(
        tool_status(first).await,
        401,
        "a local session does not grant hosted MCP access"
    );
    assert_eq!(tool_status(hosted).await, 200);

    world
        .login("", &["wrong fixture password"])
        .await
        .expect_err("bad password");
    let saved = world.location().load().unwrap().unwrap();
    assert_eq!(saved.token.as_deref(), Some(first));
    assert_eq!(status(first).await, 200);

    world
        .login("", &[PASSWORD])
        .await
        .expect("replacement login");
    let replacement = world.location().load().unwrap().unwrap();
    let second = replacement.token.as_deref().expect("new session");
    assert_ne!(first, second);
    assert_eq!(status(first).await, 401);
    assert_eq!(status(second).await, 200);
    assert_eq!(status(setup).await, 200);
    assert_eq!(tool_status(hosted).await, 200);
    assert_eq!(
        send(&world.http(), "GET", "/api/v1/mcp/connections", Value::Null).await["total"],
        1
    );

    world.run("logout", &[]).await.expect("logout");
    assert_eq!(status(second).await, 401);
    assert_eq!(status(setup).await, 200);
    assert_eq!(tool_status(hosted).await, 200);
}
