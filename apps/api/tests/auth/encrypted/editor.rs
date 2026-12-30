//! What an editor with a changed app can do to a project that somebody shared with them.

use jiff::Timestamp;
use uuid::Uuid;

use super::*;
use crate::resources::raw_sessions_with_auth;

const TASK: &str = "Dig";

pub struct Forger<'a> {
    pub device: Device<'a>,
    pub space: String,
    pub group: HeldGroup,
}

impl Forger<'_> {
    pub async fn record(&self, kind: &str, id: &str) -> (i64, Value) {
        let records = self.device.records(&self.space).await;
        let record = records
            .iter()
            .rfind(|row| row["kind"] == kind && row["id"] == id)
            .expect("record");
        let content = open(self.group.keys(), &self.space, record).expect("opens");
        (record["version"].as_i64().expect("version"), content)
    }

    /// Puts `content` in the place of a record.
    pub async fn write(
        &self,
        kind: &str,
        id: &str,
        content: &Value,
        removed: bool,
        file: Value,
    ) -> (StatusCode, Value) {
        let version = self.record(kind, id).await.0 + 1;
        let content = if removed { &Value::Null } else { content };
        let sealed = seal(self.group.keys(), &self.space, kind, id, version, content);
        let mut change = json!([{"spaceId":self.space,"kind":kind,"id":id,"version":version,
            "content":sealed,"removed":removed,"fileId":file}]);
        if kind == "attachment" {
            let records = self.device.records(&self.space).await;
            change[0]["expectedSeq"] = records.last().expect("record")["seq"].clone();
        }
        let reply = self.device.save(change).await;
        (reply.status, reply.body)
    }
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn a_record_write_waits_for_a_provider_departure(pool: DbPool) {
    let (router, user, root, auth) = raw_sessions_with_auth(pool.clone()).await;
    let (owner, _) = start(&line(&router, &user, false), &user).await;
    let id = create(&owner, PROJECTS, json!({"title":"Beds"})).await;
    let mut device = Device::new(&router, &root).await;
    let project = format!("{PROJECTS}/{id}");
    let (space, group) = join(&owner, &user, &project, &mut device, "editor").await;
    let editor = Forger {
        device,
        space,
        group,
    };
    let (version, progress) = editor.record("progress", &id).await;
    let private = &editor.device.account;
    let private_id = Uuid::now_v7().to_string();
    let private_sealed = seal(
        &editor.device.keys,
        private,
        "project",
        &private_id,
        1,
        &json!({}),
    );
    let shared_sealed = seal(
        editor.group.keys(),
        &editor.space,
        "progress",
        &id,
        version + 1,
        &progress,
    );
    let changes = json!([
        {"spaceId":private,"kind":"project","id":private_id,"version":1,
            "content":private_sealed,"removed":false,"fileId":null},
        {"spaceId":editor.space,"kind":"progress","id":id,"version":version + 1,
            "content":shared_sealed,"removed":false,"fileId":null}
    ]);
    let principal = auth
        .service()
        .verify(data(&root, "token"))
        .await
        .expect("editor");
    let mut leaving = pool.begin().await.expect("provider transaction");
    let blocker: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
        .fetch_one(&mut *leaving)
        .await
        .expect("provider connection");
    auth.sharing_on(&mut leaving)
        .leave(
            &principal,
            editor.space.parse::<Uuid>().expect("group ID").into(),
        )
        .await
        .expect("leave without committing");

    let blocked = async {
        loop {
            let waiting: bool = sqlx::query_scalar(
                "SELECT EXISTS(SELECT FROM pg_stat_activity
                 WHERE datname=current_database() AND $1 = ANY(pg_blocking_pids(pid)))",
            )
            .bind(blocker)
            .fetch_one(&pool)
            .await
            .expect("look for the waiting write");
            if waiting {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    };
    let mut change = std::pin::pin!(editor.device.save(changes));
    let reply = tokio::time::timeout(std::time::Duration::from_secs(8), async {
        tokio::select! {
            response = &mut change => {
                leaving.commit().await.expect("commit departure");
                response
            }
            () = blocked => {
                leaving.commit().await.expect("commit departure");
                change.await
            }
        }
    })
    .await
    .expect("the write finishes after departure");
    assert_eq!(reply.status, StatusCode::CONFLICT);
    assert_eq!(reply.body["code"], "ENCRYPTION_KEY_REPLACED");
    assert_eq!(editor.record("progress", &id).await.0, version);
    assert!(
        editor
            .device
            .records(private)
            .await
            .iter()
            .all(|row| row["id"] != private_id)
    );
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn an_editor_rechecks_project_placement_after_the_write_lock(pool: DbPool) {
    let (router, user, root) = raw_sessions_with_storage(pool.clone(), None).await;
    let (owner, _) = start(&line(&router, &user, false), &user).await;
    let id = create(&owner, PROJECTS, json!({"title":"Beds"})).await;
    let project = format!("{PROJECTS}/{id}");
    let goal = create(&owner, "/api/v1/goals", json!({"title":"Harvest"})).await;
    let mut device = Device::new(&router, &root).await;
    join(
        &owner,
        &user,
        &format!("/api/v1/goals/{goal}"),
        &mut device,
        "viewer",
    )
    .await;
    let (space, group) = join(&owner, &user, &project, &mut device, "editor").await;
    let editor = Forger {
        device,
        space,
        group,
    };
    let (version, progress) = editor.record("progress", &id).await;
    let mut moving = pool.begin().await.expect("move transaction");
    sqlx::query("SELECT owner_id FROM sealed_accounts WHERE owner_id=$1 FOR UPDATE")
        .bind(owner.account())
        .execute(&mut *moving)
        .await
        .expect("hold the write lock");

    let change = editor.write("progress", &id, &progress, false, Value::Null);
    let move_project = async {
        loop {
            let blocked: bool = sqlx::query_scalar(
                "SELECT EXISTS(SELECT FROM pg_stat_activity WHERE datname=current_database()
                 AND wait_event_type='Lock' AND query LIKE 'SELECT owner_id FROM sealed_accounts WHERE owner_id=ANY%')",
            )
            .fetch_one(&pool)
            .await
            .expect("look for the waiting write");
            if blocked {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        sqlx::query("UPDATE sealed_spaces SET goal_id=$1 WHERE id=$2")
            .bind(goal.parse::<Uuid>().expect("goal ID"))
            .bind(editor.space.parse::<Uuid>().expect("project group ID"))
            .execute(&mut *moving)
            .await
            .expect("move the project without changing the direct editor role");
        moving.commit().await.expect("publish new placement");
    };
    let ((status, body), ()) = tokio::time::timeout(std::time::Duration::from_secs(8), async {
        tokio::join!(change, move_project)
    })
    .await
    .expect("the edit observes the new placement");
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(body["code"], "SEALED_CONFLICT");
    assert_eq!(editor.record("progress", &id).await.0, version);

    let (status, _) = editor
        .write("progress", &id, &progress, false, Value::Null)
        .await;
    assert_eq!(status, StatusCode::NO_CONTENT);
    assert_eq!(editor.record("progress", &id).await.0, version + 1);
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn an_editor_changes_the_work_and_not_what_the_project_is(pool: DbPool) {
    let (router, user, root) = raw_sessions_with_storage(pool, None).await;
    let owner_line = line(&router, &user, false);
    let (owner, keys) = start(&owner_line, &user).await;
    let title = json!({"title":"Beds"});
    let id = create(&owner, PROJECTS, title).await;
    let goal = create(&owner, "/api/v1/goals", json!({"title":"Harvest"})).await;
    let project = format!("{PROJECTS}/{id}");
    let tasks = format!("{project}/tasks");
    ask(&owner, "POST", &tasks, "1", json!({"title":TASK})).await;
    let mut device = Device::new(&router, &root).await;
    let them = me(&root).id;
    let (space, group) = join(&owner, &user, &project, &mut device, "editor").await;
    let editor = Forger {
        device,
        space,
        group,
    };

    // The project itself is the owner's, whatever is in the record.
    let (_, row) = editor.record("project", &id).await;
    let forge = |pointer: &str, value: Value| {
        let mut row = row.clone();
        *row.pointer_mut(pointer).expect(pointer) = value;
        row
    };
    let forgeries = [
        json!("unreadable"),
        forge("/header/record/id", json!(Uuid::now_v7())),
        forge("/header/record/owner", json!(them)),
        forge("/header/record/deleted_at", json!(Timestamp::now())),
        forge("/header/goal_id", json!(goal)),
        forge("/assistant_excluded", json!(false)),
    ];
    for content in &forgeries {
        let (status, body) = editor
            .write("project", &id, content, false, Value::Null)
            .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{content} {body}");
    }
    for kind in ["project", "progress"] {
        let (status, body) = editor
            .write(kind, &id, &Value::Null, true, Value::Null)
            .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{kind} {body}");
    }

    // The progress is the editor's to change. Nonsense there does not stop the owner.
    let (_, progress) = editor.record("progress", &id).await;
    let mut far = progress.clone();
    far["revision"] = json!(i64::MAX);
    let mut early = progress.clone();
    early["revision"] = json!(-1);
    let mut late = progress;
    late["updated_at"] = json!("9999-01-01T00:00:00Z");
    for (index, content) in [json!("unreadable"), far, early, late].iter().enumerate() {
        let (status, body) = editor
            .write("progress", &id, content, false, Value::Null)
            .await;
        assert_eq!(status, StatusCode::NO_CONTENT, "{index} {body}");
        let fresh = line(&router, &user, false);
        let fresh = Engine::open(fresh, me(&user), keys.clone(), None).await;
        for (which, device) in [&owner, &fresh.expect("another device")].iter().enumerate() {
            device.sync().await.expect("sync");
            assert_eq!(device.problems().await, []);
            let current = get(device, &project).await;
            assert_eq!(data(&current, "title"), "Beds");
            let body = json!({"title":format!("Row {index} {which}")});
            let revision = data(&current, "revision");
            ask(device, "POST", &tasks, revision, body).await;
        }
    }
    owner.sync().await.expect("sync");
    assert_eq!(titles(&owner, &tasks).await.len(), 9);

    // The owner is still the one who decides who is in it.
    let member = format!("{project}/members/{them}");
    ask(&owner, "DELETE", &member, "", Value::Null).await;
    owner.sync().await.expect("sync");
    assert_eq!(owner.problems().await, []);
    let path = format!("/api/v1/sealed/spaces/{}/records?after=0", editor.space);
    let refused = editor.device.client.get(&path).await;
    assert_eq!(refused.status, StatusCode::NOT_FOUND);
}
