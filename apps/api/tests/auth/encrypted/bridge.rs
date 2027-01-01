//! The account of an app that asks the engine in JSON, like the Android app.

use milestones_client::{Bridge, Folder};
use rsauth::vault::{OsRandom, RecoveryKey, new_id};

use super::*;

const PASSPHRASE: &str = "seven quiet lanterns over the harbour";

/// A connection that keeps sealed records in files.
struct Phone {
    line: Line,
    folder: Folder,
    downloads: Rc<Cell<usize>>,
}

#[async_trait(?Send)]
impl Server for Phone {
    async fn send(&self, call: Call) -> Option<Reply> {
        if call.path == "/api/v1/sealed/records" {
            self.downloads.set(self.downloads.get() + 1);
        }
        self.line.send(call).await
    }

    async fn kept(&self, space: uuid::Uuid) -> Vec<SealedRecordDto> {
        self.folder.kept(space)
    }

    async fn keep(&self, space: uuid::Uuid, after: i64, records: &[SealedRecordDto]) -> bool {
        self.folder.keep(space, after, records).expect("keeps");
        true
    }

    async fn drop_kept(&self, space: uuid::Uuid) {
        self.folder.drop_kept(space);
    }
}

async fn tell(bridge: &mut Bridge<Phone>, name: &str, args: Value) -> Result<Value, String> {
    let mut answer = bridge.answer(json!({ "name": name, "args": args })).await;
    match answer["code"].as_str() {
        Some(code) => Err(code.to_owned()),
        None => Ok(answer["value"].take()),
    }
}

async fn planning(bridge: &mut Bridge<Phone>, method: &str, path: &str, body: Value) -> Value {
    let body = (!body.is_null()).then(|| body.to_string());
    let args = json!({ "method": method, "path": path, "headers": [], "body": body });
    let answer = tell(bridge, "request", args).await.expect("an answer");
    assert!(answer["status"].as_u64() < Some(300), "{answer}");
    serde_json::from_str(answer["body"].as_str().expect("body")).expect("JSON")
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn an_app_unlocks_an_account_and_stays_unlocked(pool: DbPool) {
    let (router, user, _) = raw_sessions_with_storage(pool.clone(), None).await;
    let line = line(&router, &user, false);
    let random = &mut OsRandom;
    let (keys, recovery) = (Keys::generate(random), RecoveryKey::generate(random));
    let ids = [new_id(random), new_id(random)];
    let slots = vec![
        keys.recovery(random, &ids[0], "", &recovery).expect("slot"),
        keys.passphrase(random, &ids[1], "", PASSPHRASE)
            .expect("slot"),
    ];
    let (browser, _) = start(&line, &user).await;
    browser
        .only_my_devices(keys, slots)
        .await
        .expect("private vault");
    let (beds, _) = lies::project(&browser, "Rhubarb beds", "Dig").await;

    let root = std::env::temp_dir();
    let folder = Folder::new(root.join(format!("phone-{}", uuid::Uuid::now_v7())), root);
    let downloads = Rc::new(Cell::new(0));
    let bridge = || {
        let (line, folder, downloads) = (line.clone(), folder.clone(), Rc::clone(&downloads));
        Bridge::new(move |_| Phone {
            line: line.clone(),
            folder: folder.clone(),
            downloads: Rc::clone(&downloads),
        })
    };
    let vault = json!(browser.vault().await.expect("vault"));
    let account = &user["data"]["user"];
    let account = json!({
        "id": account["id"], "name": account["displayName"], "username": account["username"],
    });
    let open = |secret: Value, seen: &Value| json!({ "account": account, "vault": vault, "secret": secret, "seen": seen });

    let mut phone = bridge();
    let list = json!({ "method": "GET", "path": PROJECTS, "headers": [], "body": null });
    let refused = tell(&mut phone, "request", list.clone()).await;
    assert_eq!(refused, Err("ENCRYPTION_LOCKED".to_owned()));
    let wrong = json!({ "kind": "passphrase", "passphrase": "not the right one at all" });
    let refused = tell(&mut phone, "open", open(wrong, &Value::Null)).await;
    assert_eq!(refused, Err("WRONG_SECRET".to_owned()));
    let odd = tell(&mut phone, "open", json!({ "secret": PASSPHRASE })).await;
    assert_eq!(odd, Err("INVALID".to_owned()));
    let recovery = json!({ "kind": "recovery_key", "key": recovery.format().to_string() });
    let opened = tell(&mut phone, "open", open(recovery, &Value::Null)).await;
    opened.expect("the recovery key opens");
    let secret = json!({ "kind": "passphrase", "passphrase": PASSPHRASE });
    let opened = tell(&mut phone, "open", open(secret, &Value::Null)).await;
    let opened = opened.expect("the passphrase opens");
    assert!(downloads.get() > 0);

    let page = planning(&mut phone, "GET", PROJECTS, Value::Null).await;
    assert_eq!(page["items"][0]["title"], "Rhubarb beds");
    planning(
        &mut phone,
        "POST",
        PROJECTS,
        json!({"title":"Rhubarb shed"}),
    )
    .await;
    browser.sync().await.expect("sync");
    assert_eq!(titles(&browser, PROJECTS).await.len(), 2);
    assert_eq!(tables_with(&pool, SECRET).await, Vec::<String>::new());
    let seen = tell(&mut phone, "sync", Value::Null).await.expect("sync");
    let problems = tell(&mut phone, "problems", Value::Null).await;
    assert_eq!(problems, Ok(json!([])));

    // The next start needs no secret, and downloads nothing again.
    let kept = json!({ "kind": "kept", "keys": opened["keys"] });
    downloads.set(0);
    let mut phone = bridge();
    let opened = tell(&mut phone, "open", open(kept.clone(), &seen)).await;
    opened.expect("the kept keys open");
    assert_eq!(downloads.get(), 0);
    let page = planning(&mut phone, "GET", PROJECTS, Value::Null).await;
    assert_eq!(page["total"], 2);

    let turn =
        json!({ "prompt": "Rhubarb?", "model": "m", "destination": "d", "sendPrompt": true });
    let chat = |confirmed: bool| {
        json!({
            "path": format!("/api/v1/ai/projects/{beds}/chat"),
            "body": json!({ "turn": turn, "sendProjectData": confirmed }).to_string(),
        })
    };
    let refused = tell(&mut phone, "chat", chat(false)).await;
    assert_eq!(refused, Err("VALIDATION_ERROR".to_owned()));
    let asked = tell(&mut phone, "chat", chat(true))
        .await
        .expect("a question");
    assert_eq!(asked["path"], "/api/v1/ai/context/chat");
    assert!(
        asked["body"]
            .as_str()
            .expect("body")
            .contains("Rhubarb beds")
    );

    tell(&mut phone, "close", Value::Null).await.expect("locks");
    let refused = tell(&mut phone, "request", list).await;
    assert_eq!(refused, Err("ENCRYPTION_LOCKED".to_owned()));

    // An unproven missing vault cannot turn this bridge into a plain HTTP client.
    line.impostor
        .replace(Some(Rc::new(|call| match call.path.as_str() {
            "/api/v1/sealed" => Some(lies::reply(
                200,
                &json!({"data":{"available":true,"encrypted":false}}),
            )),
            "/api/auth/vault" => Some(lies::reply(404, &json!({"code":"VAULT_MISSING"}))),
            _ => None,
        })));
    let refused = tell(&mut phone, "open", open(kept, &seen)).await;
    assert_eq!(refused, Err("ENCRYPTION_UNPROVEN".to_owned()));
    folder.clear().expect("clears");
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn forty_projects_take_one_request(pool: DbPool) {
    let (router, user, root) = raw_sessions_with_storage(pool, None).await;
    let wires = [&user, &root].map(|session| line(&router, session, false));
    let [(owner, _), (guest, keys)] = lies::friends([&wires[0], &wires[1]], [&user, &root]).await;
    let goal = create(&owner, "/api/v1/goals", json!({"title":"Garden"})).await;
    for index in 1..=40 {
        let title = format!("Bed {index}");
        create(&owner, PROJECTS, json!({"title":title,"goalId":goal})).await;
    }
    super::groups::share_goal(&owner, &goal, &guest).await;

    let folder = tempfile::tempdir().expect("phone folder");
    let downloads = Rc::new(Cell::new(0));
    let mut phone = {
        let line = wires[1].clone();
        let folder = Folder::new(folder.path().join("records"), folder.path().to_owned());
        let downloads = Rc::clone(&downloads);
        Bridge::new(move |_| Phone {
            line: line.clone(),
            folder: folder.clone(),
            downloads: Rc::clone(&downloads),
        })
    };
    let vault = guest.vault().await.expect("guest vault");
    let account = me(&root);
    let open = |seen| {
        json!({
            "account": { "id": account.id, "name": account.name, "username": account.username },
            "vault": vault,
            "secret": { "kind": "kept", "keys": keys.export() },
            "seen": seen,
        })
    };
    tell(&mut phone, "open", open(Value::Null)).await.unwrap();
    assert_eq!(downloads.get(), 1);
    let shared = planning(&mut phone, "GET", "/api/v1/shared", Value::Null).await;
    assert_eq!(shared["data"]["projects"].as_array().unwrap().len(), 40);

    let seen = tell(&mut phone, "sync", Value::Null).await.unwrap();
    tell(&mut phone, "close", Value::Null).await.unwrap();
    downloads.set(0);
    tell(&mut phone, "open", open(seen)).await.unwrap();
    assert_eq!(downloads.get(), 0);
    let shared = planning(&mut phone, "GET", "/api/v1/shared", Value::Null).await;
    assert_eq!(shared["data"]["projects"].as_array().unwrap().len(), 40);
}
