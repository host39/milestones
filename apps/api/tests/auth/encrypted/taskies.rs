//! Use the native Taskies protocol and read its results back on an ordinary device.

use std::io::Cursor;

use axum::Router;
use axum::body::Body;
use axum::http::StatusCode;
use milestones_client::BackupChoice;
use milestones_core::{ActivitySource, BoxError};
use milestones_database::DbPool;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::backups::preview_after;
use crate::encrypted::{ask, create, line, me, start, try_ask};
use crate::resources::raw_sessions_with_config;
use crate::sealed::Device;
use crate::{Reply, config, data, register, request, send};

const SERVER: &str = "https://tasks.example/base";
const REMOTE: &str = " Afternoon/日?1 ";

async fn sync(router: &Router, session: &Value, body: &Value) -> Reply {
    let request = request("POST", "/api/v1/sync")
        .header("x-taskies-link", "1")
        .header("content-type", "application/json")
        .header(
            "authorization",
            format!("Bearer {}", data(session, "token")),
        )
        .body(Body::from(body.to_string()))
        .unwrap();
    send(router, request).await
}

async fn accepted(router: &Router, session: &Value, body: &Value) -> Value {
    let reply = sync(router, session, body).await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    assert_eq!(reply.body["rejected"], json!([]));
    reply.body
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn taskies_edits_use_the_owner_vault_and_exact_sequences(pool: DbPool) {
    let (router, session, private) = raw_sessions_with_config(pool.clone(), None, linked()).await;
    let (device, _) = start(&line(&router, &session, false), &session).await;
    let project = create(&device, "/api/v1/projects", json!({"title":"School"})).await;
    let paired = json!({"pairedCreate":{
        "projectId":project,"title":"Read at the library","taskiesServer":SERVER,
        "taskiesOwner":Uuid::now_v7(),"taskiesId":REMOTE,"createdAt":1_700_000_000_000_i64
    }});
    Device::new(&router, &private).await;
    for body in [&paired, &json!({})] {
        let reply = sync(&router, &private, body).await;
        assert_eq!(
            reply.status,
            StatusCode::UNPROCESSABLE_ENTITY,
            "{}",
            reply.body
        );
        assert_eq!(reply.body["code"], "TASKIES_LINK_UNAVAILABLE");
    }

    let created = accepted(&router, &session, &paired).await;
    let replay = accepted(&router, &session, &paired).await;
    assert_eq!(replay, created);
    let task = created["accepted"][0]["id"].as_str().expect("paired id");
    let pull = json!({"taskId":task});
    let page = accepted(&router, &session, &pull).await;
    let row = &page["pull"][0];
    assert_eq!(row["seq"], created["accepted"][0]["seq"]);
    assert_eq!(
        row["data"]["links"],
        json!([{"app":"taskies","server":SERVER,"id":REMOTE}])
    );
    let mut next = row["data"].clone();
    next["title"] = json!("Study at the library");
    let edit = json!({"taskId":task,"push":[{
        "kind":"tasks","id":task,"data":next,"base":row["seq"],"updatedAt":1,
        "titleFor":{"server":SERVER,"id":REMOTE}
    }]});
    let updated = accepted(&router, &session, &edit).await;
    let seq = &updated["accepted"][0]["seq"];
    assert_ne!(seq, &row["seq"]);
    assert_eq!(updated["pull"], json!([]));
    let first = &updated["accepted"][0]["committed"];
    assert_eq!(first["kind"], "tasks");
    assert_eq!(first["id"], task);
    assert_eq!(&first["seq"], seq);
    assert_eq!(first["updatedAt"], first["data"]["updatedAt"]);
    assert_eq!(first["data"]["title"], "Study at the library");
    assert_eq!(first["data"]["links"], row["data"]["links"]);
    let conflict = sync(&router, &session, &edit).await;
    assert_eq!(conflict.body["accepted"], json!([]));
    assert_eq!(conflict.body["rejected"][0]["reason"], "conflict");
    assert_eq!(&conflict.body["rejected"][0]["current"]["seq"], seq);

    // Use only the acknowledgement as the next base, without a selected-task read.
    let mut notes = first["data"].clone();
    notes["notes"] = json!("Reserve a room");
    let second = json!({"taskId":task,"cursor":seq,"push":[{
        "kind":"tasks","id":task,"data":notes,"base":seq,"updatedAt":first["updatedAt"],
        "notesFor":{"server":SERVER,"id":REMOTE}
    }]});
    let mut unrelated = second.clone();
    unrelated["push"][0]["notesFor"]["id"] = json!("another");
    let rejected = sync(&router, &session, &unrelated).await;
    assert_eq!(rejected.body["accepted"], json!([]));
    assert_eq!(rejected.body["rejected"][0]["reason"], "invalid");
    let saved = accepted(&router, &session, &second).await;
    assert_eq!(saved["pull"], json!([]));
    let committed = &saved["accepted"][0]["committed"];
    assert_eq!(committed["seq"], saved["accepted"][0]["seq"]);
    assert_ne!(committed["seq"], *seq);
    notes["updatedAt"] = committed["updatedAt"].clone();
    assert_eq!(committed["data"], notes);

    // If the second response was lost, replay cannot edit the task again.
    let replay = sync(&router, &session, &second).await;
    assert_eq!(replay.body["accepted"], json!([]));
    assert_eq!(replay.body["rejected"][0]["reason"], "conflict");
    let recovered = accepted(&router, &session, &pull).await;
    assert_eq!(&recovered["pull"][0], committed);
    let seq = &recovered["pull"][0]["seq"];
    device.sync().await.expect("read the hosted edit");
    let path = format!("/api/v1/projects/{project}/tasks/{task}");
    let opened = ask(&device, "GET", &path, "", Value::Null).await;
    assert_eq!(opened["data"]["title"], "Study at the library");
    let clear:bool = sqlx::query_scalar("SELECT EXISTS(SELECT FROM sealed_records WHERE sealed LIKE '%library%' OR sealed LIKE '%Afternoon%')")
        .fetch_one(&pool).await.unwrap();
    assert!(!clear);

    let delete = json!({"taskId":task,"push":[{
        "kind":"tasks","id":task,"data":null,"base":seq,"updatedAt":2,
        "deletionFor":{"server":SERVER,"id":REMOTE}
    }]});
    let deleted = accepted(&router, &session, &delete).await;
    assert!(deleted["accepted"][0].get("committed").is_none());
    let proof = json!({"pairedDeletionState":{"taskId":task,"server":SERVER,"id":REMOTE}});
    let gone = accepted(&router, &session, &proof).await;
    assert_eq!(gone["pull"][0]["seq"], deleted["accepted"][0]["seq"]);
    assert_eq!(gone["pull"][0]["data"], Value::Null);
    let wrong = json!({"pairedDeletionState":{"taskId":task,"server":SERVER,"id":"another"}});
    assert_eq!(accepted(&router, &session, &wrong).await["pull"], json!([]));
}

fn linked() -> milestones_api::AppConfig {
    milestones_api::AppConfig {
        taskies_links_enabled: true,
        taskies_reference_writes_enabled: true,
        taskies_task_creates_enabled: true,
        taskies_task_deletions_enabled: true,
        ..config()
    }
}

const ALL: BackupChoice = BackupChoice {
    projects: None,
    include_attachments: true,
};

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn taskies_paired_creation_and_deletion_survive_published_backup_restore(
    pool: DbPool,
) -> Result<(), BoxError> {
    let (router, session, _) = raw_sessions_with_config(pool, None, linked()).await;
    let (owner, _) = start(&line(&router, &session, false), &session).await;
    let owner_id = me(&session).id;
    let project = create(&owner, "/api/v1/projects", json!({"title":"School"})).await;
    let sync = async |body: Value| {
        let reply = sync(&router, &session, &body).await;
        assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
        reply.body
    };
    let server = "https://taskies.example.org";
    let peer_id = "seedlings";
    let accepted = sync(json!({"pairedCreate":{
        "projectId":project,"title":"Paired seedlings",
        "taskiesServer":server,"taskiesOwner":Uuid::now_v7(),"taskiesId":peer_id,
        "createdAt":jiff::Timestamp::now().as_millisecond()
    }}))
    .await;
    let task: Uuid = accepted["accepted"][0]["id"]
        .as_str()
        .expect("paired task")
        .parse()?;
    assert_eq!(
        preview_after(&owner, "creating a linked task from Taskies")
            .await
            .tasks,
        1
    );
    let push = |current: &Value, data: Value, operation: &str| {
        json!({"taskId":task,"push":[{
            "kind":"tasks","id":task,"base":current["seq"],"updatedAt":current["updatedAt"],
            "data":data,(operation):{"server":server,"id":peer_id}
        }]})
    };

    let current = sync(json!({"taskId":task})).await;
    let current = &current["pull"][0];
    let prefix = "**Seedlings**\n\n";
    let notes = format!("{prefix}{}", "界".repeat(10_000 - prefix.len()));
    let change_notes = |text| {
        let mut next = current["data"].clone();
        next["notes"] = json!(text);
        push(current, next, "notesFor")
    };
    let rejected = sync(change_notes(format!("{notes}字"))).await;
    assert_eq!(rejected["rejected"][0]["reason"], "invalid");
    assert_eq!(rejected["accepted"], json!([]));
    let saved = sync(change_notes(notes.clone())).await;
    assert_eq!(saved["rejected"], json!([]));
    assert_eq!(saved["accepted"][0]["id"], task.to_string());

    for deleted in [false, true] {
        if deleted {
            let current = sync(json!({"taskId":task})).await;
            let removed = sync(push(&current["pull"][0], Value::Null, "deletionFor")).await;
            assert_eq!(removed["rejected"], json!([]));
            assert_eq!(removed["accepted"][0]["id"], task.to_string());
        }
        owner.sync().await.expect("read hosted changes");
        let archive = owner.back_up(&ALL, None).await.expect("export");
        let preview = owner
            .preview_backup(archive.clone(), None)
            .await
            .expect("preview");
        assert_eq!(preview.tasks, u32::from(!deleted));

        let (_, plan) =
            milestones_backup::merge::plan(Cursor::new(&archive), owner_id, |_, _| Ok(None))
                .expect("published Taskies archive should pass restore validation");
        let history: Vec<_> = plan
            .data()
            .history
            .iter()
            .filter(|event| event.id == task)
            .collect();
        assert_eq!(history.len(), 2 + usize::from(deleted));
        let created = history[0];
        assert_eq!(created.revision, 1);
        assert_eq!(created.source, Some(ActivitySource::Taskies));
        assert!(created.changes.contains(&"title"));
        assert!(created.changes.contains(&"links"));
        let edited = history[1];
        assert_eq!(edited.revision, 2);
        assert_eq!(edited.source, Some(ActivitySource::Taskies));
        assert_eq!(edited.changes, ["description"]);
        if deleted {
            assert_eq!(history[2].changes, ["deleted"]);
            assert_eq!(history[2].source, Some(ActivitySource::Taskies));
            assert!(plan.data().work.is_empty());
            let (kind, record) = plan.data().tombstones[0].header();
            assert_eq!(kind, "task");
            assert_eq!(record.id(), task);
        } else {
            let saved = &plan.data().work[0].1;
            assert_eq!(saved.id(), task);
            assert!(
                saved.fields().details.description == notes,
                "backup changed the notes"
            );
        }
        let destination = register(&router, if deleted { "deleted" } else { "live" }, None).await;
        verify_taskies_restore(&router, &destination, archive, &notes, deleted).await;
    }
    Ok(())
}

async fn verify_taskies_restore(
    router: &Router,
    session: &Value,
    archive: Vec<u8>,
    notes: &str,
    deleted: bool,
) {
    let (destination, _) = start(&line(router, session, false), session).await;
    let read = async |path: &str| ask(&destination, "GET", path, "", Value::Null).await;
    assert_eq!(read("/api/v1/projects").await["total"], 0);
    let preview = destination
        .preview_backup(archive.clone(), None)
        .await
        .expect("preview");
    let token = preview.transfer_token.expect("occupied task and project");
    destination
        .transfer_backup(archive, None, token)
        .await
        .expect("transfer");
    let projects = read("/api/v1/projects").await;
    assert_eq!(projects["total"], 1);
    let project = projects["items"][0]["id"].as_str().expect("project");
    // A deleted task has no list entry. Its creation history still names the reassigned ID.
    let restored = destination.back_up(&ALL, None).await.expect("re-export");
    let (_, plan) =
        milestones_backup::merge::plan(Cursor::new(restored), me(session).id, |_, _| Ok(None))
            .expect("restored archive");
    let task = plan
        .data()
        .history
        .iter()
        .find(|event| {
            event.revision == 1
                && event.source == Some(ActivitySource::Taskies)
                && event.changes.contains(&"links")
        })
        .expect("paired creation")
        .id;
    let path = format!("/api/v1/projects/{project}/tasks/{task}");
    if deleted {
        let hidden = try_ask(&destination, "GET", &path, "", Value::Null).await;
        assert_eq!(hidden.status, 404);
    } else {
        let work = read(&path).await;
        assert_eq!(work["data"]["title"], "Paired seedlings");
        assert!(
            work["data"]["description"] == notes,
            "restored notes differ"
        );
        let row = accepted(router, session, &json!({"taskId":task})).await;
        assert_eq!(
            row["pull"][0]["data"]["links"],
            json!([{"app":"taskies","server":"https://taskies.example.org","id":"seedlings"}])
        );
    }
    let activity = read(&format!("{path}/activity")).await;
    let events = activity["items"].as_array().expect("restored activity");
    assert_eq!(events.len(), 2 + usize::from(deleted));
    assert!(events.iter().all(|event| event["source"] == "taskies"));
    assert_eq!(events[0]["action"], "created");
    assert_eq!(events[1]["changedFields"], json!(["description"]));
    if deleted {
        assert_eq!(events[2]["action"], "deleted");
    }
}
