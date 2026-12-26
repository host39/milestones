//! What an editor with a changed app can do to a project that somebody shared with them.

use jiff::Timestamp;
use uuid::Uuid;

use super::*;

const TASK: &str = "Dig";

pub struct Forger<'a> {
    pub device: Device<'a>,
    pub space: String,
    pub group: Group,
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
