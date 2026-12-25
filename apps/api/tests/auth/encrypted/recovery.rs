//! Reproduce an older device saving only the first part of a project deletion.
//! Keep the actual sealed envelopes produced by both devices.

use std::cell::Cell;
use std::rc::Rc;

use async_trait::async_trait;
use milestones_client::{BackupChoice, Call, Engine, Payload, Reply, Server};
use milestones_contracts::sealed::SaveSealedRequest;
use milestones_database::DbPool;
use serde_json::{Value, json};

use crate::data;
use crate::encrypted::{Line, PROJECTS, ask, code, create, get, line, me, start, titles, try_ask};
use crate::resources::sessions_with_storage;

const ALL: BackupChoice = BackupChoice {
    projects: None,
    include_attachments: true,
};

struct OlderDevice {
    wire: Line,
    deleting: Rc<Cell<bool>>,
    first_task: String,
}

#[async_trait(?Send)]
impl Server for OlderDevice {
    async fn send(&self, mut call: Call) -> Option<Reply> {
        if self.deleting.get() && call.path == "/api/v1/sealed/changes" {
            let Payload::Json(body) = &mut call.payload else {
                panic!("expected an edit")
            };
            let mut input: SaveSealedRequest = serde_json::from_str(body).expect("edit");
            input
                .changes
                .retain(|row| row.kind == "project" || row.id.to_string() == self.first_task);
            assert_eq!(input.changes.len(), 2);
            *body = serde_json::to_string(&input).expect("first batch");
            let reply = self.wire.send(call).await.expect("saved");
            assert!(reply.is_success());
            return None;
        }
        self.wire.send(call).await
    }
}

async fn interrupted(pool: DbPool, with_subtask: bool) {
    let (router, user, _) = sessions_with_storage(pool, None).await;
    let (first, keys) = start(&line(&router, &user, false), &user).await;
    let project = create(&first, PROJECTS, json!({"title":"Plants"})).await;
    let path = format!("{PROJECTS}/{project}");
    let tasks = format!("{path}/tasks");
    let gone = ask(&first, "POST", &tasks, "1", json!({"title":"Done"})).await;
    let live = ask(&first, "POST", &tasks, "2", json!({"title":"Still here"})).await;
    let survivor = data(&live, "id");
    if with_subtask {
        let path = format!("{tasks}/{survivor}/subtasks");
        ask(&first, "POST", &path, "1", json!({"title":"Child"})).await;
    }
    let tag = data(&get(&first, &path).await, "revision").to_owned();
    let deleting = Rc::new(Cell::new(false));
    let older = OlderDevice {
        wire: line(&router, &user, false),
        deleting: deleting.clone(),
        first_task: data(&gone, "id").to_owned(),
    };
    let old = Engine::open(older, me(&user), keys.clone(), None)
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
    if with_subtask {
        assert_eq!((problems[0].code, problems[0].count), ("TASKS_ORPHANED", 2));
        refuses_incomplete_recovery(&next).await;
        assert_eq!(open().await.problems().await[0].count, 2);
    } else {
        assert_eq!(
            (problems[0].code, problems[0].count),
            ("TASKS_RECOVERED", 1)
        );
        let fresh = open().await;
        preserves_recovered_tasks(&fresh, &project, survivor).await;
    }
}

async fn check_deleted_project(device: &Engine<Line>, path: &str) {
    assert_eq!(
        try_ask(device, "GET", path, "", Value::Null).await.status,
        404
    );
    assert!(device.assistant_projects().is_empty());
}

async fn refuses_incomplete_recovery(device: &Engine<Line>) {
    assert_eq!(code(device.back_up(&ALL, None).await), "BACKUP_INCOMPLETE");
    assert_eq!(code(device.disable().await), "TASKS_ORPHANED");
    assert!(
        titles(device, &format!("{PROJECTS}?archived=true"))
            .await
            .is_empty()
    );
}

async fn preserves_recovered_tasks(device: &Engine<Line>, original: &str, survivor: &str) {
    let archived = format!("{PROJECTS}?archived=true");
    assert_eq!(device.problems().await, []);
    assert_eq!(titles(device, &archived).await, ["Recovered tasks"]);
    let projects = get(device, &archived).await;
    let id = projects["items"][0]["id"].as_str().expect("new ID");
    assert_ne!(id, original);
    let work = get(device, &format!("{PROJECTS}/{id}/tasks/{survivor}")).await;
    assert_eq!(data(&work, "title"), "Still here");
    let archive = device.back_up(&ALL, None).await.expect("restorable");
    let preview = device
        .preview_backup(archive, None)
        .await
        .expect("valid archive");
    assert_eq!((preview.projects, preview.tasks), (1, 1));
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn surviving_tasks_are_recovered_once_without_reopening_the_project(pool: DbPool) {
    interrupted(pool, false).await;
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn an_ambiguous_partial_deletion_is_reported_and_left_intact(pool: DbPool) {
    interrupted(pool, true).await;
}
