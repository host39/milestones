//! The program against a real server.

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
use rsauth::{AuthConfig, EncryptionConfig, RsAuth, base64url, opaque};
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
        migrate::prepare(&pool, true).await.expect("migrate");
        let (setup, key) = (RandomTokens.issue().0, RandomTokens.issue().0);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("port");
        let url = format!("http://{}", listener.local_addr().expect("address"));
        let config = AuthConfig::builder()
            .setup_token(setup.expose())
            .opaque_setup(opaque::generate_setup())
            .public_url(&url)
            .encryption(EncryptionConfig::new(key.expose()).expect("key"))
            .access_tokens(true)
            .build()
            .expect("configuration");
        let auth = RsAuth::builder().pool(pool.clone()).config(config);
        let folder = std::env::temp_dir().join(format!("milestones-mcp-{}", Uuid::now_v7()));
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

        let http = Http::new(&url, None).expect("server");
        let (registration, request) =
            opaque::Registration::start(PASSWORD, rsauth::Password::DEFAULT_MIN_CHARS)
                .expect("start");
        let body = json!({"username": NAME, "registrationRequest": base64url::encode(&request)});
        let started = send(&http, "POST", "/api/auth/opaque/register/start", body).await;
        let started = &started["data"];
        let response = started["registrationResponse"].as_str().expect("response");
        let response = base64url::decode(response).expect("response");
        let record = registration.finish(PASSWORD, &response).expect("finish");
        let body = json!({
            "registration": started["registration"], "displayName": "Gardener",
            "setupToken": setup.expose(), "registrationRecord": base64url::encode(&record.upload),
        });
        let session = send(&http, "POST", "/api/auth/opaque/register/finish", body).await;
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
        let terminal = Typist::default();
        terminal.answers.borrow_mut().extend(answers);
        let commands = Commands {
            name: "default".to_owned(),
            location: self.location(),
            changes: self.changes(),
            terminal: terminal.clone(),
        };
        let mut words = line.split_whitespace().map(str::to_owned);
        let command = words.next().expect("a command");
        commands.run(&command, &words.collect::<Vec<_>>()).await?;
        assert!(terminal.answers.borrow().is_empty(), "not asked for all");
        Ok(terminal.said.borrow().join("\n"))
    }

    async fn login(&self, options: &str, answers: &[&'static str]) -> Result<String, Error> {
        let line = format!("login --server {} --username {NAME} {options}", self.url);
        self.run(&line, answers).await
    }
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
    let wrong = world
        .login("", &[PASSWORD, "wrong lanterns over the harbour"])
        .await;
    wrong.expect_err("a wrong passphrase");
    let mut bridge = world.bridge();
    let locked = call(&mut bridge, "list_projects", json!({})).await;
    assert!(locked.unwrap_err().contains("locked"));
    world.run("unlock", &[PASSPHRASE]).await.expect("unlocks");

    // Read-only until the person chooses more.
    let create = json!({"title": format!("{SECRET} shed")});
    let refused = call(&mut bridge, "create_project", create.clone()).await;
    assert_eq!(refused.unwrap_err(), "Unknown tool.");
    world.run("access --write", &[]).await.expect("access");
    let project = call(&mut bridge, "create_project", create)
        .await
        .expect("created");
    let task = json!({"projectId": project["id"], "title": format!("{SECRET} roof")});
    let task = call(&mut bridge, "create_task", task)
        .await
        .expect("created");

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
    let read = json!({"taskId": task["id"]});
    let current = call(&mut bridge, "get_task", read.clone())
        .await
        .expect("read");
    assert_eq!(current["title"], "Tiles");

    let file =
        json!({"taskId": task["id"], "fileName": "plan.txt", "text": format!("{SECRET} plan")});
    let file = call(&mut bridge, "add_attachment", file)
        .await
        .expect("added");
    let wanted = json!({"name": "read_attachment", "arguments": {
        "taskId": task["id"], "attachmentId": file["id"],
    }});
    let answer = request(&mut bridge, "tools/call", wanted).await;
    assert_eq!(
        answer["result"]["content"][1]["text"],
        format!("{SECRET} plan")
    );

    let rename = json!({"taskId": task["id"], "revision": current["revision"], "title": "Slate"});
    let renamed = call(&mut bridge, "update_task", rename.clone())
        .await
        .expect("renamed");
    call(&mut bridge, "update_task", rename)
        .await
        .expect_err("an old revision");
    let restricted = format!("access --project {}", Uuid::now_v7());
    world
        .run(&restricted, &[])
        .await
        .expect("read-only access for another project");
    let argument = json!({"changeId":renamed["changeId"]});
    assert_eq!(
        call(&mut bridge, "undo_change", argument)
            .await
            .unwrap_err(),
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
    let current = call(&mut bridge, "get_task", read.clone())
        .await
        .expect("read");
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
    call(&mut bridge, "get_task", read.clone())
        .await
        .expect_err("not selected");
    world.run("access", &[]).await.expect("access");
    call(&mut bridge, "get_task", read.clone())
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
    call(&mut bridge, "get_task", read.clone())
        .await
        .expect_err("private");

    world.run("lock", &[]).await.expect("locks");
    let locked = call(&mut bridge, "get_task", read).await;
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
