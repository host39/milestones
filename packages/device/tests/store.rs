//! What the server's own tests cannot reach: daily upkeep, uploads that fail, and speed.
//! The API integration tests also exercise this store through the encrypted device engine.

use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::Router;
use axum::body::Body;
use axum::http::header::{CONTENT_TYPE, ETAG, IF_MATCH};
use axum::http::{Request, StatusCode};
use http_body_util::BodyExt;
use jiff::{Timestamp, ToSpan};
use milestones_core::{
    BackupEvent, Dependency, DependencyId, Edit, Goal, MergeDraft, Record, Role, Shared,
    WorkFields, WorkParent,
};
use milestones_device::rows::{Comment, Concerned, ProjectRow};
use milestones_device::spaces::Space;
use milestones_device::{Store, planning};
use milestones_middleware::{Caller, Directory, HttpError, People, Person};
use serde_json::{Value, json};
use tower::ServiceExt;
use uuid::Uuid;

const OWNER: Uuid = Uuid::from_u128(7);

struct OnlyMe;

#[async_trait::async_trait]
impl Directory for OnlyMe {
    async fn find(&self, handle: &str) -> Result<Option<Uuid>, HttpError> {
        Ok((handle == "neighbor").then_some(Uuid::from_u128(8)))
    }

    async fn known(&self, accounts: &[Uuid]) -> Result<BTreeMap<Uuid, Person>, HttpError> {
        let me = Person {
            name: "Gardener".into(),
            username: "gardener".into(),
        };
        Ok(accounts
            .iter()
            .filter(|id| **id == OWNER)
            .map(|id| (*id, me.clone()))
            .collect())
    }
}

struct Device {
    actor: Uuid,
    store: Store,
    router: Router,
}

struct Reply {
    status: StatusCode,
    tag: String,
    body: Value,
}

impl Reply {
    fn id(&self) -> &str {
        self.body["data"]["id"].as_str().expect("record ID")
    }
}

impl Device {
    fn new() -> Self {
        let store = Store::default();
        store.set_people([("gardener".to_owned(), OWNER)]);
        let services = planning(&store, People::new(Arc::new(OnlyMe)));
        let (router, _) = milestones_planning::router()
            .with_state::<()>(services)
            .split_for_parts();
        Self {
            actor: OWNER,
            store,
            router,
        }
    }

    async fn send(&self, method: &str, path: &str, tag: Option<&str>, body: Value) -> Reply {
        let mut request = Request::builder()
            .method(method)
            .uri(path)
            .extension(Caller {
                user_id: self.actor,
            });
        if let Some(tag) = tag {
            request = request.header(IF_MATCH, tag);
        }
        let body = if body.is_null() {
            Body::empty()
        } else {
            request = request.header(CONTENT_TYPE, "application/json");
            Body::from(body.to_string())
        };
        let request = request.body(body).expect("request");
        let response = self.router.clone().oneshot(request).await.expect("reply");
        let (parts, body) = response.into_parts();
        let body = body.collect().await.expect("body").to_bytes();
        Reply {
            status: parts.status,
            tag: parts
                .headers
                .get(ETAG)
                .map(|tag| tag.to_str().expect("tag").to_owned())
                .unwrap_or_default(),
            body: serde_json::from_slice(&body).unwrap_or_default(),
        }
    }

    async fn get(&self, path: &str) -> Reply {
        let reply = self.send("GET", path, None, Value::Null).await;
        assert_eq!(reply.status, StatusCode::OK, "{path}: {}", reply.body);
        reply
    }

    /// Creates a record. In a project it needs the project's current revision.
    async fn add(&self, parent: Option<&str>, collection: &str, body: Value) -> Reply {
        let tag = match parent {
            Some(parent) => Some(self.get(parent).await.tag),
            None => None,
        };
        let reply = self.send("POST", collection, tag.as_deref(), body).await;
        assert!(reply.status.is_success(), "{collection}: {}", reply.body);
        reply
    }

    async fn change(&self, method: &str, path: &str, body: Value) -> Reply {
        let tag = self.get(path).await.tag;
        let reply = self.send(method, path, Some(&tag), body).await;
        assert!(reply.status.is_success(), "{path}: {}", reply.body);
        reply
    }

    async fn project(&self) -> String {
        let project = self
            .add(None, "/api/v1/projects", json!({"title": "Garden"}))
            .await;
        format!("/api/v1/projects/{}", project.id())
    }

    /// Hands every change to another device.
    fn sync_to(&self, other: &Self) {
        let changes = self.store.pending().expect("changes");
        self.store.confirm();
        other
            .store
            .load(
                changes
                    .iter()
                    .map(|change| (change.kind, change.id, change.content.as_deref())),
            )
            .expect("load");
    }
}

#[tokio::test]
async fn an_edit_places_only_what_it_changed() {
    let device = Device::new();
    let source = device.project().await;
    let target = device.project().await;
    let tasks = format!("{source}/tasks");
    let created = device
        .add(Some(&source), &tasks, json!({"title":"Plant"}))
        .await;
    let task = format!("{tasks}/{}", created.id());
    let label = device
        .add(
            None,
            "/api/v1/labels",
            json!({"name":"Spring","color":[1,2,3]}),
        )
        .await;
    let label_id = label.id().parse::<Uuid>().unwrap();
    device.store.confirm();

    device.change("PATCH", &task, json!({"title":"Sow"})).await;
    assert!(!device.store.moves_others());
    device
        .change("PATCH", &task, json!({"status":"inProgress"}))
        .await;
    assert!(!device.store.moves_others());
    device
        .add(
            None,
            &format!("{task}/comments"),
            json!({"body":"Water first"}),
        )
        .await;
    assert!(!device.store.moves_others());
    let labels = format!("{task}/label-assignments");
    let assignment = device
        .add(None, &labels, json!({"labelId":label.id()}))
        .await;
    let includes_label = || {
        device
            .store
            .edited()
            .iter()
            .any(|row| row.kind == "label" && row.id == label_id)
    };
    assert!(includes_label());
    device.store.confirm();

    let removed = device
        .send(
            "DELETE",
            &format!("{labels}/{}", assignment.id()),
            Some(&assignment.tag),
            Value::Null,
        )
        .await;
    assert!(removed.status.is_success(), "{}", removed.body);
    assert!(includes_label());
    assert!(!device.store.moves_others());
    device.store.confirm();

    device
        .add(Some(&source), &tasks, json!({"title":"Harvest"}))
        .await;
    assert!(!device.store.moves_others());
    device.store.confirm();
    let tag = device.get(&task).await.tag;
    let target_id = target.rsplit('/').next().unwrap();
    let moved = device
        .send(
            "POST",
            &format!("{task}/move"),
            Some(&tag),
            json!({"projectId":target_id}),
        )
        .await;
    assert_eq!(moved.status, StatusCode::OK, "{}", moved.body);
    assert!(device.store.moves_others());
    device.store.confirm();

    let moved = format!("{target}/tasks/{}", created.id());
    device.change("DELETE", &moved, Value::Null).await;
    assert!(device.store.moves_others());
    device.store.confirm();
    device.change("DELETE", &source, Value::Null).await;
    assert!(device.store.moves_others());
    device.store.confirm();

    let goal = device
        .add(None, "/api/v1/goals", json!({"title":"Grow"}))
        .await;
    device.store.confirm();
    device
        .change(
            "DELETE",
            &format!("/api/v1/goals/{}", goal.id()),
            Value::Null,
        )
        .await;
    assert!(device.store.moves_others());
}

#[tokio::test]
async fn every_record_destined_for_a_new_viewer_excludes_private_content() {
    let device = Device::new();
    let project = device.project().await;
    let project_id = project
        .rsplit('/')
        .next()
        .expect("project")
        .parse()
        .expect("UUID");
    let tasks = format!("{project}/tasks");
    let live = device
        .add(Some(&project), &tasks, json!({"title":"Plant beans"}))
        .await;
    let task: Uuid = live.id().parse().expect("task");
    let live = format!("{tasks}/{}", live.id());
    let gone = device
        .add(
            Some(&project),
            &tasks,
            json!({"title":"Private crop","description":"Private details"}),
        )
        .await;
    let gone = format!("{tasks}/{}", gone.id());
    device
        .add(
            None,
            &format!("{gone}/comments"),
            json!({"body":"Private note"}),
        )
        .await;
    for (name, task) in [
        ("Outside", Some(&live)),
        ("Private label", Some(&gone)),
        ("Private unused", None),
    ] {
        let label = device
            .add(None, "/api/v1/labels", json!({"name":name,"color":[5,5,5]}))
            .await;
        if let Some(task) = task {
            device
                .add(
                    None,
                    &format!("{task}/label-assignments"),
                    json!({"labelId":label.id()}),
                )
                .await;
        }
    }
    let link = json!({"app":"taskies","server":"https://private.example","id":"Private reference"});
    device
        .add(Some(&live), &format!("{live}/links"), link)
        .await;
    device.change("DELETE", &gone, Value::Null).await;
    let field = device
        .add(
            Some(&project),
            &format!("{project}/fields"),
            json!({"title":"Private field","type":"text"}),
        )
        .await;
    device
        .change(
            "DELETE",
            &format!("{project}/fields/{}", field.id()),
            json!({"taskCount":0}),
        )
        .await;
    let shared = Uuid::now_v7();
    let own = Space {
        id: OWNER,
        owner: OWNER,
        account: OWNER,
        role: Role::Owner,
        target: None,
        members: Vec::new(),
    };
    let space = Space {
        id: shared,
        target: Some(Shared::Project(project_id)),
        ..own.clone()
    };
    device.store.set_spaces(vec![own, space], Vec::new());
    let snapshot = |space| {
        let mut text = String::new();
        for row in device.store.placed() {
            if row.spaces.is_some_and(|homes| homes.contains(&space)) {
                let content = device
                    .store
                    .content(row.kind, row.id)
                    .expect("serializes")
                    .expect("present");
                text.push_str(std::str::from_utf8(&content.bytes).expect("JSON"));
            }
        }
        text
    };
    let visible = snapshot(shared);
    assert!(visible.contains("Plant beans") && visible.contains("Outside"));
    assert!(!visible.contains("Private") && !visible.contains("private.example"));
    let private = snapshot(OWNER);
    for text in [
        "Private crop",
        "Private details",
        "Private note",
        "Private label",
        "Private unused",
        "Private field",
        "Private reference",
    ] {
        assert!(private.contains(text), "{text}");
    }
    device.change("DELETE", &live, Value::Null).await;
    let after = snapshot(shared);
    assert!(!after.contains("Plant beans") && !after.contains("Outside"));
    assert!(!device.store.may_reshare("work", task, shared));
}

#[tokio::test]
async fn a_foreign_dependency_cannot_prevent_task_or_project_deletion() {
    let device = Device::new();
    let project = device.project().await;
    let project_id = project
        .rsplit('/')
        .next()
        .expect("project")
        .parse()
        .expect("UUID");
    let tasks = format!("{project}/tasks");
    let task = device
        .add(Some(&project), &tasks, json!({"title":"Plant beans"}))
        .await;
    let task_id = task.id().parse().expect("UUID");
    let foreign = Uuid::now_v7();
    let remote = Record::new(foreign, None, Timestamp::UNIX_EPOCH).expect("record");
    let source = device
        .store
        .content("project", project_id)
        .expect("row")
        .expect("present");
    let mut other: ProjectRow = serde_json::from_slice(&source.bytes).expect("project");
    other.header = other.header.with_record(remote);
    let bytes = serde_json::to_vec(&other).expect("project JSON");
    device
        .store
        .load([("project", remote.id(), Some(bytes.as_slice()))])
        .expect("load");
    let own = Space {
        id: OWNER,
        owner: OWNER,
        account: OWNER,
        role: Role::Owner,
        target: None,
        members: Vec::new(),
    };
    let shared = Uuid::now_v7();
    let space = Space {
        id: shared,
        owner: foreign,
        account: OWNER,
        role: Role::Viewer,
        target: Some(Shared::Project(remote.id())),
        members: Vec::new(),
    };
    device.store.set_spaces(vec![own, space], Vec::new());
    let mut edges = Vec::new();
    for endpoint in [
        DependencyId::Task(task_id),
        DependencyId::Project(project_id),
    ] {
        let record = Record::new(foreign, None, Timestamp::UNIX_EPOCH).expect("record");
        let edge = Dependency::restore(record, DependencyId::Project(remote.id()), endpoint)
            .expect("dependency");
        let bytes = serde_json::to_vec(&edge).expect("dependency JSON");
        device
            .store
            .load([("dependency", edge.id(), Some(bytes.as_slice()))])
            .expect("load");
        edges.push((edge.id(), bytes));
    }
    device.store.confirm();
    device
        .change("DELETE", &format!("{tasks}/{task_id}"), Value::Null)
        .await;
    device.change("DELETE", &project, Value::Null).await;
    assert!(
        !device
            .store
            .changed()
            .iter()
            .any(|row| row.kind == "dependency")
    );
    for (id, bytes) in edges {
        let row = device
            .store
            .placed()
            .into_iter()
            .find(|row| row.kind == "dependency" && row.id == id)
            .expect("dependency");
        assert_eq!(row.spaces, Some(vec![shared]));
        assert_eq!(
            device
                .store
                .content("dependency", id)
                .expect("row")
                .expect("present")
                .bytes,
            bytes
        );
    }
}

#[tokio::test]
async fn deleting_one_comment_reaches_another_device() {
    let [first, second] = [Device::new(), Device::new()];
    let project = first.project().await;
    let task = first
        .add(
            Some(&project),
            &format!("{project}/tasks"),
            json!({"title": "Plant beans"}),
        )
        .await;
    let comments = format!("{project}/tasks/{}/comments", task.id());
    let keep = first
        .add(None, &comments, json!({"body":"South bed"}))
        .await;
    first.sync_to(&second);
    // Both devices have a comment from a former member that the browser cannot display.
    let remove = Comment {
        id: Uuid::now_v7(),
        task: task.id().parse().expect("task ID"),
        author: Uuid::from_u128(8),
        body: "\u{feff}".to_owned(),
        created_at: Timestamp::now(),
        concerned: Concerned::default(),
    };
    let content = serde_json::to_vec(&remove).expect("JSON");
    for device in [&first, &second] {
        let row = ("comment", remove.id, Some(content.as_slice()));
        device.store.load([row]).expect("load");
        assert_eq!(device.get(&comments).await.body["total"], 2);
    }
    let path = format!("{comments}/{}", remove.id);
    let deleted = second.send("DELETE", &path, None, Value::Null).await;
    assert_eq!(deleted.status, StatusCode::NO_CONTENT);
    second.sync_to(&first);
    for device in [&first, &second] {
        assert_eq!(
            device.get(&comments).await.body,
            json!({"items":[keep.body["data"]],"total":1})
        );
    }
}

#[tokio::test]
async fn another_device_shows_everything_after_a_sync() {
    let [first, second] = [Device::new(), Device::new()];
    let project = first.project().await;
    let task = first
        .add(
            Some(&project),
            &format!("{project}/tasks"),
            json!({"title": "Plant beans", "end": "2026-12-24"}),
        )
        .await;
    let task = format!("{project}/tasks/{}", task.id());
    let comments = format!("{task}/comments");
    first
        .add(None, &comments, json!({"body": "Use the south bed"}))
        .await;
    let views = first.get(&format!("{project}/views")).await;
    let board = views.body["items"]
        .as_array()
        .expect("views")
        .iter()
        .find(|view| view["layout"] == "board")
        .and_then(|view| view["id"].as_str())
        .expect("board");
    let board = format!("{project}/views/{board}");
    first
        .change(
            "PUT",
            &format!("{board}/wip-limits"),
            json!({"limits": [{"lane": {"kind": "status", "status": "todo"}, "maxItems": 3}]}),
        )
        .await;
    let copy = first
        .add(Some(&board), &format!("{board}/duplicate"), json!({}))
        .await;
    let copy = format!("{project}/views/{}", copy.id());

    first.sync_to(&second);
    for path in [
        project.clone(),
        task.clone(),
        comments,
        format!("{task}/activity"),
        format!("{project}/activity"),
        format!("{board}/wip-limits"),
        format!("{copy}/wip-limits"),
        format!("{copy}/tasks"),
        "/api/v1/search?q=beans".to_owned(),
    ] {
        let [left, right] = [first.get(&path).await, second.get(&path).await];
        assert_eq!(left.body, right.body, "{path}");
        assert_eq!(left.tag, right.tag, "{path}");
    }

    second.change("DELETE", &task, Value::Null).await;
    second.sync_to(&first);
    let gone = first.send("GET", &task, None, Value::Null).await;
    assert_eq!(gone.status, StatusCode::NOT_FOUND);
    assert_eq!(first.get("/api/v1/search?q=beans").await.body["total"], 0);
}

#[tokio::test]
async fn a_refused_upload_is_undone() {
    let device = Device::new();
    let project = device.project().await;
    device.store.confirm();
    let before = device.get(&project).await;

    device
        .change("PATCH", &project, json!({"title": "Orchard"}))
        .await;
    device
        .add(
            Some(&project),
            &format!("{project}/tasks"),
            json!({"title": "Prune"}),
        )
        .await;
    device.store.revert();

    let after = device.get(&project).await;
    assert_eq!((after.body, after.tag), (before.body, before.tag));
    assert_eq!(device.get("/api/v1/search?q=prune").await.body["total"], 0);
    assert!(device.store.pending().expect("changes").is_empty());
}

#[tokio::test]
async fn catching_up_adds_cycles_and_one_progress_sample_a_day() {
    let device = Device::new();
    let project = device.project().await;
    let field = device
        .add(
            Some(&project),
            &format!("{project}/fields"),
            json!({"title": "Sprint", "type": "iteration"}),
        )
        .await;
    let field = format!("{project}/fields/{}", field.id());
    let calendar = format!("{field}/iterations");
    let now = Timestamp::now();
    let start = (now - 48.hours()).strftime("%F").to_string();
    device
        .add(
            Some(&field),
            &calendar,
            json!({"firstDate": start, "durationDays": 7, "count": 1}),
        )
        .await;
    device
        .change(
            "PUT",
            &format!("{calendar}/schedule"),
            json!({"schedule": {"durationDays": 7, "breakDays": 0}}),
        )
        .await;

    let healthy = device.project().await;
    let id = device.get(&project).await.id().parse().expect("project ID");
    device.store.confirm();
    device
        .store
        .catch_up(OWNER, now, &HashSet::from([id]))
        .expect("catch up the healthy project");
    assert_eq!(device.store.changed().len(), 1);
    assert_eq!(device.get(&calendar).await.body["total"], 1);
    let history = device.get(&format!("{project}/progress-history")).await;
    assert_eq!(history.body["data"], json!([]));
    let history = device.get(&format!("{healthy}/progress-history")).await;
    assert_eq!(history.body["data"].as_array().map(Vec::len), Some(1));

    for _ in 0..2 {
        device
            .store
            .catch_up(OWNER, Timestamp::now(), &HashSet::new())
            .expect("catch up");
    }
    assert_eq!(device.get(&calendar).await.body["total"], 2);
    let history = device.get(&format!("{project}/progress-history")).await;
    assert_eq!(history.body["data"].as_array().map(Vec::len), Some(1));
    assert_eq!(
        history.body["data"][0]["progress"],
        json!({"done": 0, "total": 0})
    );
}

#[tokio::test]
async fn an_exhausted_revision_does_not_block_other_assignment_cleanup() {
    let device = Device::new();
    let project = device.project().await;
    let tasks = format!("{project}/tasks");
    let first = device
        .add(Some(&project), &tasks, json!({"title":"First"}))
        .await;
    let second = device
        .add(Some(&project), &tasks, json!({"title":"Second"}))
        .await;
    device.store.confirm();
    let read = |id| {
        let row = device
            .store
            .content("work", id)
            .expect("content")
            .expect("task");
        serde_json::from_slice::<Value>(&row.bytes).expect("work")
    };
    let [first, second] = [first, second].map(|task| task.id().parse::<Uuid>().expect("task ID"));
    let departed = Uuid::now_v7();
    for (id, revision) in [(first, i64::MAX), (second, 1)] {
        let mut row = read(id);
        row["item"]["record"]["revision"] = json!(revision);
        row["item"]["assignees"] = json!([departed]);
        let bytes = serde_json::to_vec(&row).expect("work");
        device
            .store
            .load([("work", id, Some(bytes.as_slice()))])
            .expect("load");
    }
    let before = read(first);
    let skipped = device
        .store
        .unassign_departed(OWNER, Timestamp::now())
        .expect("cleanup");
    let project_id = device
        .get(&project)
        .await
        .id()
        .parse::<Uuid>()
        .expect("project ID");
    assert_eq!(skipped, BTreeMap::from([(project_id, 1)]));
    assert_eq!(read(first), before);
    assert_eq!(read(second)["item"]["assignees"], json!([]));
    assert!(!device.store.changed().iter().any(|row| row.id == first));
}

#[tokio::test]
async fn being_told_something_leaves_nothing_to_upload() {
    let device = Device::new();
    let project = device.project().await;
    let task = device
        .add(
            Some(&project),
            &format!("{project}/tasks"),
            json!({"title": "Plant beans"}),
        )
        .await;
    device.store.confirm();
    let now = Timestamp::now();
    for (at, author) in [
        (now, Uuid::from_u128(8)),
        (now, OWNER),
        (now - (24 * 91).hours(), Uuid::from_u128(8)),
    ] {
        let comment = Comment {
            id: Uuid::now_v7(),
            task: task.id().parse().expect("task ID"),
            author,
            body: "@gardener, now?".to_owned(),
            created_at: at,
            concerned: Concerned {
                assigned: Vec::new(),
                mentioned: vec![OWNER],
            },
        };
        let content = serde_json::to_vec(&comment).expect("JSON");
        let row = ("comment", comment.id, Some(content.as_slice()));
        device.store.load([row]).expect("load");
    }

    let inbox = "/api/v1/notifications";
    let unread = format!("{inbox}?unread=true");
    let found = device.get(&unread).await;
    assert_eq!(found.body["total"], 1, "{}", found.body);
    assert_eq!(found.body["items"][0]["kind"], "mentioned");
    assert!(device.store.changed().is_empty());

    let read = format!("{inbox}/read");
    for _ in 0..2 {
        let reply = device.send("POST", &read, None, Value::Null).await;
        assert_eq!(reply.status, StatusCode::NO_CONTENT);
        let changed = device.store.changed();
        let changed: Vec<_> = changed.iter().map(|row| (row.kind, row.id)).collect();
        assert_eq!(changed, [("inbox", OWNER)]);
    }
    assert_eq!(device.get(&unread).await.body["total"], 0);
    assert_eq!(device.get(inbox).await.body["total"], 1);
}

#[tokio::test]
async fn an_encrypted_account_cannot_share_yet() {
    let device = Device::new();
    let project = device.project().await;
    let reply = device
        .send(
            "POST",
            &format!("{project}/members"),
            None,
            json!({"account": "neighbor", "role": "viewer"}),
        )
        .await;
    assert_eq!(reply.body["code"], "SHARING_UNAVAILABLE");
}

/// The limit people get is a tenth of a second. A debug build is about ten times slower.
#[tokio::test]
async fn ten_thousand_tasks_answer_at_once() {
    let device = Device::new();
    let project = device.project().await;
    let collection = format!("{project}/tasks");
    let mut tag = device.get(&project).await.tag;
    for number in 0..10_000 {
        let status = ["todo", "inProgress", "done"][number % 3];
        let reply = device
            .send(
                "POST",
                &collection,
                Some(&tag),
                json!({
                    "title": format!("Water bed {number}"),
                    "description": "Early, before the sun reaches the south wall.",
                    "end": "2026-12-24",
                    "status": status,
                }),
            )
            .await;
        assert!(reply.status.is_success(), "{}", reply.body);
        tag = device.get(&project).await.tag;
    }
    let views = device.get(&format!("{project}/views")).await;
    let mut paths = vec![
        "/api/v1/search?q=bed".to_owned(),
        "/api/v1/search?q=water%20777".to_owned(),
        "/api/v1/planning/open-tasks".to_owned(),
        "/api/v1/planning/progress".to_owned(),
        "/api/v1/projects".to_owned(),
        format!("{project}/progress"),
        format!("{project}/tasks"),
    ];
    for view in views.body["items"].as_array().expect("views") {
        let view = format!("{project}/views/{}", view["id"].as_str().expect("view ID"));
        paths.push(format!("{view}/tasks"));
        paths.push(format!("{view}/tasks?filter=status:todo%20-priority:high"));
        paths.push(format!("{view}/aggregates?field=estimate&groupBy=status"));
    }
    let mut times = Vec::new();
    for path in paths {
        let started = Instant::now();
        device.get(&path).await;
        let first = started.elapsed();
        let started = Instant::now();
        device.get(&path).await;
        let next = started.elapsed();
        times.push((first.max(next), path));
    }
    let limit = Duration::from_millis(if cfg!(debug_assertions) { 1000 } else { 100 });
    assert!(
        times.iter().all(|(slower, _)| *slower < limit),
        "{times:#?}"
    );
}

#[tokio::test]
async fn a_fast_editor_clock_does_not_freeze_work_on_other_devices() {
    for seconds in [3600, 365 * 86400] {
        let ahead = Timestamp::from_second(Timestamp::now().as_second() + seconds).expect("future");
        let owner = Device::new();
        let mut editor = Device::new();
        editor.actor = Uuid::from_u128(8);
        let source = owner.project().await;
        let target = owner.project().await;
        let project_id = |path: &str| path.rsplit('/').next().unwrap().parse::<Uuid>().unwrap();
        let project = project_id(&source);
        owner.sync_to(&editor);
        editor.store.set_spaces(
            vec![Space {
                id: Uuid::now_v7(),
                owner: OWNER,
                account: editor.actor,
                role: Role::Editor,
                target: Some(Shared::Project(project)),
                members: Vec::new(),
            }],
            vec![],
        );

        let services = planning(&editor.store, People::new(Arc::new(OnlyMe)));
        let created = services
            .work
            .create(
                WorkParent::Project(project),
                Edit {
                    owner: OWNER,
                    actor: editor.actor,
                    id: project,
                    expected_revision: 1,
                    at: ahead,
                },
                None,
                WorkFields {
                    title: "Dig".into(),
                    ..Default::default()
                },
            )
            .await
            .expect("created by a fast editor");
        let task = format!("{source}/tasks/{}", created.id());
        editor.sync_to(&owner);

        let stale = owner.get(&task).await.tag;
        let changed = owner.change("PATCH", &task, json!({"title":"Plant"})).await;
        assert_eq!(changed.body["data"]["updatedAt"], ahead.to_string());
        assert_eq!(
            owner
                .send("DELETE", &task, Some(&stale), Value::Null)
                .await
                .status,
            StatusCode::PRECONDITION_FAILED
        );
        let subtask = owner
            .add(
                Some(&task),
                &format!("{task}/subtasks"),
                json!({"title":"Water"}),
            )
            .await;
        assert_eq!(subtask.body["data"]["createdAt"], ahead.to_string());
        owner.sync_to(&editor);
        editor.change("PATCH", &task, json!({"title":"Sow"})).await;
        editor
            .change(
                "DELETE",
                &format!("{task}/subtasks/{}", subtask.id()),
                Value::Null,
            )
            .await;
        editor.sync_to(&owner);
        assert_eq!(owner.get(&task).await.body["data"]["title"], "Sow");

        let tag = owner.get(&task).await.tag;
        let moved = owner
            .send(
                "POST",
                &format!("{task}/move"),
                Some(&tag),
                json!({"projectId":project_id(&target)}),
            )
            .await;
        assert_eq!(moved.status, StatusCode::OK, "{}", moved.body);
        assert_eq!(moved.body["data"]["updatedAt"], ahead.to_string());
        owner
            .change(
                "DELETE",
                &format!("{target}/tasks/{}", created.id()),
                Value::Null,
            )
            .await;
        owner
            .add(
                Some(&source),
                &format!("{source}/tasks"),
                json!({"title":"Harvest"}),
            )
            .await;
        owner
            .change("PATCH", &source, json!({"title":"Orchard","archived":true}))
            .await;
        owner.change("DELETE", &source, Value::Null).await;
        owner.change("DELETE", &target, Value::Null).await;
    }
}

#[tokio::test]
async fn a_valid_backup_from_a_fast_device_can_be_restored_and_edited() {
    let at = Timestamp::from_second(Timestamp::now().as_second() + 365 * 86400).expect("future");
    let record = Record::new(OWNER, None, at).expect("record");
    let draft = MergeDraft {
        goals: vec![Goal::new(record, "Garden").expect("goal")],
        history: vec![BackupEvent {
            id: record.id(),
            kind: "goal",
            revision: 1,
            at,
            changes: vec!["title"],
            source: None,
        }],
        ..Default::default()
    };
    let plan = draft.validate(OWNER).expect("valid future backup");
    let device = Device::new();
    device
        .store
        .restore(&plan, &Default::default(), false, false)
        .expect("restored");
    let path = format!("/api/v1/goals/{}", record.id());
    let changed = device
        .change("PATCH", &path, json!({"title":"Orchard"}))
        .await;
    assert_eq!(changed.body["data"]["updatedAt"], at.to_string());
    device.change("DELETE", &path, Value::Null).await;
    let backup = device.store.back_up(OWNER, None, false).expect("backup");
    let deleted: Value = serde_json::from_str(&backup.rows["tombstones"][0]).expect("row");
    assert_eq!(deleted["updatedAt"], at.as_microsecond());
    assert_eq!(deleted["deletedAt"], at.as_microsecond());
}

#[tokio::test]
async fn selected_projects_can_be_backed_up_while_another_parent_is_pending() {
    let source = Device::new();
    let other = Device::new();
    let project = source
        .add(None, "/api/v1/projects", json!({"title":"Orchard"}))
        .await;
    let path = format!("/api/v1/projects/{}", project.id());
    source
        .add(
            Some(&path),
            &format!("{path}/tasks"),
            json!({"title":"Prune"}),
        )
        .await;
    source.sync_to(&other);
    let selected = [project.id().parse::<Uuid>().expect("project")].into();
    let backup = |device: &Device| {
        device
            .store
            .back_up(OWNER, Some(&selected), true)
            .expect("selected backup")
    };
    let expected = backup(&source);
    assert_eq!(expected.rows["tasks"].len(), 1);

    let garden = source.project().await;
    let tasks = format!("{garden}/tasks");
    let task = source
        .add(Some(&garden), &tasks, json!({"title":"Plant"}))
        .await;
    let changes = source.store.pending().expect("changes");
    let (parent, rest): (Vec<_>, Vec<_>) = changes
        .iter()
        .map(|row| (row.kind, row.id, row.content.as_deref()))
        .partition(|row| row.0 == "project");
    other.store.load(rest).expect("load the task first");
    assert_eq!(other.store.orphaned_tasks(OWNER), 1);
    assert_eq!(backup(&other).rows, expected.rows);
    assert!(other.store.pending().expect("changes").is_empty());

    other.store.load(parent).expect("load its project");
    assert_eq!(other.store.orphaned_tasks(OWNER), 0);
    let path = format!("{tasks}/{}", task.id());
    assert_eq!(other.get(&path).await.body, source.get(&path).await.body);
}

#[tokio::test]
async fn work_changes_only_the_progress_of_its_project() {
    let device = Device::new();
    let project = device.project().await;
    let tasks = format!("{project}/tasks");
    let kinds = |device: &Device| -> Vec<&str> {
        let changes = device.store.pending().expect("changes");
        changes.iter().map(|change| change.kind).collect()
    };
    let has = |device: &Device, kind| kinds(device).contains(&kind);
    assert!(has(&device, "project") && has(&device, "progress"));
    let first = device.store.pending().expect("changes");
    device.store.confirm();

    let task = json!({"title":"Plant beans"});
    device.add(Some(&project), &tasks, task).await;
    assert!(!has(&device, "project") && has(&device, "progress"));
    let second = device.store.pending().expect("changes");
    device.store.confirm();
    device
        .change("PATCH", &project, json!({"title":"Orchard"}))
        .await;
    assert!(has(&device, "project") && has(&device, "progress"));
    device.store.revert();

    // Another device gets the same project, whichever record it reads first.
    let mut rows = first;
    rows.retain(|row| row.kind != "progress");
    rows.extend(second);
    let expected = device.get(&project).await;
    for _ in 0..2 {
        let other = Device::new();
        let read = rows
            .iter()
            .map(|row| (row.kind, row.id, row.content.as_deref()));
        other.store.load(read).expect("load");
        assert_eq!(other.get(&project).await.body, expected.body);
        assert_eq!(kinds(&other), Vec::<&str>::new());
        rows.reverse();
    }
}
