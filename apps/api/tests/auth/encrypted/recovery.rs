//! A server that saves only a part of one edit, with the envelopes that the device sealed.

use std::cell::Cell;
use std::rc::Rc;

use async_trait::async_trait;
use milestones_client::{BackupChoice, Call, Engine, Payload, Reply, Server};
use milestones_contracts::sealed::SaveSealedRequest;
use milestones_database::DbPool;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::data;
use crate::encrypted::{Line, PROJECTS, ask, code, create, get, line, me, start, titles, try_ask};
use crate::resources::raw_sessions_with_storage;

const ALL: BackupChoice = BackupChoice {
    projects: None,
    include_attachments: true,
};

struct PartialServer {
    wire: Line,
    deleting: Rc<Cell<bool>>,
    space: Uuid,
    first_task: Uuid,
}

#[async_trait(?Send)]
impl Server for PartialServer {
    async fn send(&self, mut call: Call) -> Option<Reply> {
        if self.deleting.get() && call.path == "/api/v1/sealed/changes" {
            let Payload::Json(body) = &mut call.payload else {
                panic!("expected an edit")
            };
            let mut input: SaveSealedRequest = serde_json::from_str(body).expect("edit");
            input.changes.retain(|row| {
                row.space_id == self.space && (row.kind == "project" || row.id == self.first_task)
            });
            assert_eq!(input.changes.len(), 2);
            assert!(input.changes.iter().all(|row| row.removed));
            *body = serde_json::to_string(&input).expect("first batch");
            let reply = self.wire.send(call).await.expect("saved");
            assert!(reply.is_success());
            return None;
        }
        self.wire.send(call).await
    }
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn a_partly_saved_deletion_is_reported_and_left_intact(pool: DbPool) {
    let (router, user, _) = raw_sessions_with_storage(pool, None).await;
    let (first, keys) = start(&line(&router, &user, false), &user).await;
    let project = create(&first, PROJECTS, json!({"title":"Plants"})).await;
    let path = format!("{PROJECTS}/{project}");
    let tasks = format!("{path}/tasks");
    let gone = ask(&first, "POST", &tasks, "1", json!({"title":"Done"})).await;
    let live = ask(&first, "POST", &tasks, "2", json!({"title":"Still here"})).await;
    let survivor = data(&live, "id");
    let children = format!("{tasks}/{survivor}/subtasks");
    ask(&first, "POST", &children, "1", json!({"title":"Child"})).await;
    let tag = data(&get(&first, &path).await, "revision").to_owned();
    let deleting = Rc::new(Cell::new(false));
    let partial = PartialServer {
        wire: line(&router, &user, false),
        deleting: deleting.clone(),
        space: project.parse().expect("project ID"),
        first_task: data(&gone, "id").parse().expect("task ID"),
    };
    let old = Engine::open(partial, me(&user), keys.clone(), None)
        .await
        .expect("opens");
    deleting.set(true);
    let lost = old
        .request(Call {
            method: "DELETE".to_owned(),
            path: path.clone(),
            headers: vec![("if-match".to_owned(), format!("\"{tag}\""))],
            payload: Payload::Empty,
        })
        .await;
    assert_eq!(lost.code(), Some("OFFLINE"));

    let open = async || {
        Engine::open(line(&router, &user, false), me(&user), keys.clone(), None)
            .await
            .expect("opens")
    };
    let next = open().await;
    check_deleted_project(&next, &path).await;
    let problems = next.problems().await;
    assert_eq!(problems.len(), 1);
    assert_eq!((problems[0].code, problems[0].count), ("TASKS_ORPHANED", 2));
    refuses_incomplete_backup(&next).await;
    assert_eq!(open().await.problems().await[0].count, 2);
}

async fn check_deleted_project(device: &Engine<Line>, path: &str) {
    assert_eq!(
        try_ask(device, "GET", path, "", Value::Null).await.status,
        404
    );
    assert!(device.assistant_projects().is_empty());
}

async fn refuses_incomplete_backup(device: &Engine<Line>) {
    assert_eq!(code(device.back_up(&ALL, None).await), "BACKUP_INCOMPLETE");
    assert!(
        titles(device, &format!("{PROJECTS}?archived=true"))
            .await
            .is_empty()
    );
}

struct StreamEdit(Line);

#[async_trait(?Send)]
impl Server for StreamEdit {
    async fn send(&self, mut call: Call) -> Option<Reply> {
        if call.path == "/api/v1/sealed/changes" {
            call.path = "/api/v1/sealed/restore".to_owned();
        }
        self.0.send(call).await
    }
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn the_streamed_edit_route_only_audits_device_archive_operations(pool: DbPool) {
    let (router, user, _) = raw_sessions_with_storage(pool.clone(), None).await;
    let device = Engine::connect(
        StreamEdit(line(&router, &user, false)),
        me(&user),
        None,
        None,
    )
    .await
    .expect("opens");
    let reply = device
        .request(Call {
            method: "POST".to_owned(),
            path: PROJECTS.to_owned(),
            headers: Vec::new(),
            payload: Payload::Json(json!({"title":"Ordinary edit"}).to_string()),
        })
        .await;
    assert_eq!(reply.status, 201);
    let restores: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM security_audit WHERE event_type='backup.restore'")
            .fetch_one(&pool)
            .await
            .expect("audit count");
    assert_eq!(restores, 0);
}
