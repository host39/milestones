use std::collections::BTreeMap;
use std::io::{Cursor, Read, Write};
use std::path::Path;
use std::sync::Arc;

use axum::body::Body;
use axum::http::StatusCode;
use axum::http::header::{AUTHORIZATION, CONTENT_TYPE, ETAG, LOCATION};
use http_body_util::BodyExt;
use milestones_api::LocalAttachments;
use milestones_core::{
    AppLink, BoxError, LinkApp, MAX_BACKUP_ATTACHMENTS,
    domains::taskies::{ReferencePush, TaskiesRepository},
};
use milestones_database::{DbPool, operations::migrate, repositories::PgTaskiesPull};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tower::ServiceExt;
use uuid::Uuid;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

use crate::attachments::{downloaded, upload};
use crate::backups::{
    AUDIT, ENCRYPTION_FIXTURE, IMAGE, PATH, app_link, inspect_fields, project_id, run_export,
    sprints, team_options,
};
use crate::resources::{
    Client, FIRST, hidden, raw_sessions_with_config, raw_sessions_with_storage,
};
use crate::sealed::Device;
use crate::sharing::{account, join};
use crate::tasks::{SECOND, create_item};
use crate::{Reply, data, register, request, send};

pub(super) async fn fixture(pool: &DbPool, owner: &Client<'_>) -> String {
    let goal = crate::projects::goal(owner).await;
    let project = crate::projects::create(owner, &goal).await;
    let (board, _) = create_item(
        owner,
        &format!("{project}/views"),
        FIRST,
        json!({
            "title":"Daily","layout":"board","filter":"due:<@today",
            "sort":[{"field":"priority","direction":"desc"},{"field":"due","direction":"asc"}]
        }),
    )
    .await;
    let (task, _) = create_item(
        owner,
        &format!("{project}/tasks"),
        SECOND,
        json!({"title":"Seedlings","priority":"high","estimate":1.5}),
    )
    .await;
    let (leaf, _) = create_item(
        owner,
        &format!("{task}/subtasks"),
        FIRST,
        json!({"title":"Water"}),
    )
    .await;
    deleted_fixture(pool, owner, &project).await;
    graph(owner, &project, &task, &leaf).await;
    let team = custom_fields(owner, &project, &task).await;
    let selected = owner
        .write(
            "PATCH",
            &board,
            Some(FIRST),
            json!({"boardColumnFieldId":team,"boardSwimlane":"priority","visibleFieldIds":[team]}),
        )
        .await;
    assert_eq!(selected.status, StatusCode::OK, "{}", selected.body);
    board_limits(owner, &board).await;
    roadmap_dates(owner, &project).await;
    app_link(pool, &task, LinkApp::Taskies, "remote-task").await;
    app_link(pool, &leaf, LinkApp::Habits, "gym/日").await;
    app_link(pool, &leaf, LinkApp::Taskies, "remote-leaf").await;
    let file = upload(owner, &format!("{leaf}/attachments"), "photo.png", IMAGE).await;
    assert_eq!(file.status, StatusCode::CREATED);
    file.headers[LOCATION].to_str().unwrap().to_owned()
}

async fn accept_recurrence(pool: &DbPool, owner: Uuid, task: Uuid) -> Result<(), BoxError> {
    let repo = PgTaskiesPull::new(pool.clone());
    let page = repo.pull_task(owner, 0, task).await?;
    let row = &page.records[0];
    let mut data = row.data().expect("task");
    let reference = &data["links"][0];
    let link = AppLink::new(
        LinkApp::Taskies,
        reference["server"].as_str().expect("server").into(),
        reference["id"].as_str().expect("remote ID").into(),
    )?;
    data["recurrenceSummary"] = json!({
        "id": Uuid::now_v7(), "version": 1, "total": 1,
        "lastCompletedAt": 123, "nextOccurrence": "2026-12-21",
    });
    let update = ReferencePush {
        kind: "tasks".into(),
        id: task.to_string(),
        base: Some(row.sequence),
        data,
        completion_for: Some(link),
        notes_for: None,
        title_for: None,
        planning_for: None,
        deletion_for: None,
    };
    let accepted = repo
        .push_references(owner, 0, vec![update], Some(task))
        .await?;
    assert_eq!(accepted.accepted.len(), 1);
    Ok(())
}

async fn board_limits(owner: &Client<'_>, board: &str) {
    let path = format!("{board}/wip-limits");
    let before = owner.get(&path).await;
    assert_eq!(before.status, StatusCode::OK);
    assert_eq!(before.body, json!({"total":0,"items":[]}));
    let input = json!({"limits":[{"lane":{"kind":"unassigned"},"maxItems":0}]});
    let tag = before.headers[ETAG].to_str().unwrap();
    let saved = owner.write("PUT", &path, Some(tag), input.clone()).await;
    assert_eq!(saved.status, StatusCode::NO_CONTENT, "{}", saved.body);
    let stale = owner.write("PUT", &path, Some(tag), input).await;
    assert_eq!(stale.status, StatusCode::PRECONDITION_FAILED);
    let after = owner.get(&path).await;
    assert_eq!(
        after.body,
        json!({"total":1,"items":[
            {"lane":{"kind":"unassigned"},"maxItems":0,"count":0,"warning":false}
        ]})
    );
}

async fn roadmap_dates(owner: &Client<'_>, project: &str) {
    let fields = format!("{project}/fields");
    let page = owner.get(&fields).await;
    let deadline = page.body["items"]
        .as_array()
        .expect("fields")
        .iter()
        .find(|field| field["title"] == "Deadline")
        .expect("deadline");
    let tag = revision(owner, project).await;
    let (_, kickoff) = create_item(
        owner,
        &fields,
        &tag,
        json!({"title":"Kickoff","type":"date"}),
    )
    .await;
    let page = owner.get(&format!("{project}/views")).await;
    let roadmap = page.body["items"]
        .as_array()
        .expect("views")
        .iter()
        .find(|view| view["layout"] == "roadmap")
        .expect("Roadmap");
    let url = format!(
        "{project}/views/{}",
        roadmap["id"].as_str().expect("view ID")
    );
    let saved = owner
        .write(
            "PATCH",
            &url,
            Some(FIRST),
            json!({
                "roadmapStartFieldId": data(&kickoff, "id"),
                "roadmapEndFieldId": deadline["id"],
            }),
        )
        .await;
    assert_eq!(saved.status, StatusCode::OK, "{}", saved.body);
}

async fn deleted_fixture(pool: &DbPool, owner: &Client<'_>, live_project: &str) {
    let goal = crate::projects::goal(owner).await;
    let project = crate::tasks::project(owner).await;
    let (task, _) = create_item(
        owner,
        &format!("{project}/tasks"),
        FIRST,
        json!({"title":"PrivateDiscardedTask","description":"DiscardedNotes"}),
    )
    .await;
    create_item(
        owner,
        &format!("{task}/subtasks"),
        FIRST,
        json!({"title":"PrivateDiscardedSubtask"}),
    )
    .await;
    let tag = revision(owner, live_project).await;
    let (removed, _) = create_item(
        owner,
        &format!("{live_project}/tasks"),
        &tag,
        json!({"title":"DiscardedSibling"}),
    )
    .await;
    app_link(pool, &removed, LinkApp::Taskies, "private-deleted-link").await;
    for path in [format!("/api/v1/goals/{goal}"), project, removed] {
        let tag = revision(owner, &path).await;
        let reply = owner.write("DELETE", &path, Some(&tag), Value::Null).await;
        assert_eq!(reply.status, StatusCode::NO_CONTENT);
    }
}

async fn revision(owner: &Client<'_>, path: &str) -> String {
    owner.get(path).await.headers[ETAG]
        .to_str()
        .unwrap()
        .to_owned()
}

async fn custom_fields(owner: &Client<'_>, project: &str, task: &str) -> String {
    for (field, value) in [
        (
            json!({"title":"Cost","type":"number","unit":"USD"}),
            json!(2.5),
        ),
        (json!({"title":"Notes","type":"text"}), json!("Spring work")),
        (
            json!({"title":"Deadline","type":"date"}),
            json!("2028-02-29"),
        ),
    ] {
        let kind = field["type"].clone();
        let tag = revision(owner, project).await;
        let (_, created) = create_item(owner, &format!("{project}/fields"), &tag, field).await;
        let id = data(&created, "id");
        set_value(owner, task, id, "1", json!({"type":kind,"value":value})).await;
    }
    let tag = revision(owner, project).await;
    let (team, option) = team_options(owner, project, &tag).await;
    set_value(
        owner,
        task,
        &team,
        "2",
        json!({"type":"singleSelect","value":option}),
    )
    .await;
    let tag = revision(owner, project).await;
    let (sprint, cycle) = sprints(owner, project, &tag).await;
    // Cross the restore writer's 256-row batch boundary with real persisted
    // dates. The next batch still needs the previous batch's inclusive end.
    let path = format!("{project}/fields/{sprint}/iterations");
    for year in (2025..=2028).chain([9998]) {
        let tag = revision(owner, &path).await;
        let added = owner
            .write(
                "POST",
                &path,
                Some(&tag),
                json!({
                    "firstDate":format!("{year}-01-01"),"durationDays":2,"count":52,"breakDays":1
                }),
            )
            .await;
        assert_eq!(added.status, StatusCode::CREATED, "{}", added.body);
    }
    let tag = revision(owner, &path).await;
    let scheduled = owner
        .write(
            "PUT",
            &format!("{path}/schedule"),
            Some(&tag),
            json!({"schedule":{"durationDays":14,"breakDays":2}}),
        )
        .await;
    assert_eq!(scheduled.status, StatusCode::OK);
    set_value(
        owner,
        task,
        &sprint,
        scheduled.headers[ETAG]
            .to_str()
            .expect("field ETag")
            .trim_matches('"'),
        json!({"type":"iteration","value":cycle}),
    )
    .await;
    team
}

async fn set_value(
    owner: &Client<'_>,
    task: &str,
    field: &str,
    field_revision: &str,
    value: Value,
) {
    let tag = revision(owner, task).await;
    let path = format!("{task}/fields/{field}");
    let saved = owner
        .write_value("PUT", &path, &tag, field_revision, value)
        .await;
    assert_eq!(saved.status, StatusCode::OK, "{}", saved.body);
}

async fn graph(owner: &Client<'_>, project: &str, task: &str, leaf: &str) {
    let project_id = project_id(project);
    let task_id = task.rsplit('/').next().unwrap();
    let leaf_id = leaf.rsplit('/').next().unwrap();
    let shared = crate::labels::create(owner, None).await;
    let local = owner.write("POST", "/api/v1/labels", None, json!({
        "name":"Nursery", "projectId":project_id, "description":"Leaf label", "color":[0,17,255]
    })).await;
    assert_eq!(local.status, StatusCode::CREATED);
    for (path, label) in [(task, &shared), (leaf, &local.body["data"])] {
        let reply = owner
            .write(
                "POST",
                &format!("{path}/label-assignments"),
                None,
                json!({"labelId":label["id"]}),
            )
            .await;
        assert_eq!(reply.status, StatusCode::CREATED);
    }
    let endpoints = [
        json!({"kind":"task","projectId":project_id,"taskId":task_id}),
        json!({"kind":"subtask","projectId":project_id,"taskId":task_id,"subtaskId":leaf_id}),
        json!({"kind":"project","projectId":project_id}),
    ];
    for pair in endpoints.windows(2) {
        let edge = owner
            .write(
                "POST",
                "/api/v1/dependencies",
                None,
                json!({"blocker":pair[0],"blocked":pair[1]}),
            )
            .await;
        assert_eq!(edge.status, StatusCode::CREATED);
    }
}

pub(crate) async fn export(
    pool: &DbPool,
    storage: &Arc<LocalAttachments>,
    owner: &Client<'_>,
    options: Value,
) -> Result<Vec<u8>, BoxError> {
    let accepted = owner.write("POST", PATH, None, options).await;
    assert_eq!(accepted.status, StatusCode::ACCEPTED);
    let path = accepted.headers[LOCATION].to_str()?;
    sqlx::query("UPDATE scheduled_jobs SET next_run_at=now() WHERE name='backup.export'")
        .execute(pool)
        .await?;
    run_export(pool.clone(), storage.clone(), owner, path).await?;
    let req = request("GET", &format!("{path}/download"))
        .header(AUTHORIZATION, format!("Bearer {}", owner.token))
        .body(Body::empty())?;
    let response = owner.router.clone().oneshot(req).await?;
    assert_eq!(response.status(), StatusCode::OK);
    Ok(response.into_body().collect().await?.to_bytes().to_vec())
}

pub(super) async fn merge(owner: &Client<'_>, bytes: &[u8]) -> Reply {
    post_merge(owner, bytes, "/api/v1/backups/merge").await
}

pub(crate) async fn preview(owner: &Client<'_>, bytes: &[u8]) -> Reply {
    post_merge(owner, bytes, "/api/v1/backups/preview").await
}

async fn post_merge(owner: &Client<'_>, bytes: &[u8], path: &str) -> Reply {
    let req = request("POST", path)
        .header("X-Forwarded-For", "203.0.113.99")
        .header(AUTHORIZATION, format!("Bearer {}", owner.token))
        .header(CONTENT_TYPE, "application/zip")
        .body(Body::from(bytes.to_vec()))
        .unwrap();
    send(owner.router, req).await
}

const TRANSFER: &str = "/api/v1/backups/merge?reassign=foreign";

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn published_archive_at_the_attachment_limit_restores_each_file(
    pool: DbPool,
) -> Result<(), BoxError> {
    migrate::prepare(&pool, true).await?;
    let root = tempfile::tempdir()?;
    let storage = Arc::new(LocalAttachments::open(&root.path().join("files"), pool.clone()).await?);
    let (router, user, admin) =
        raw_sessions_with_storage(pool.clone(), Some((storage.clone(), 4096))).await;
    let source = Client {
        router: &router,
        token: data(&user, "token"),
    };
    let destination = Client {
        router: &router,
        token: data(&admin, "token"),
    };
    let goal = crate::projects::goal(&source).await;
    let original = format!("/api/v1/goals/{goal}/attachments");
    let mut expected = BTreeMap::new();
    for index in 0..MAX_BACKUP_ATTACHMENTS {
        let name = format!("{index}.png");
        let bytes = [u8::try_from(index)?];
        let uploaded = upload(&source, &original, &name, &bytes).await;
        assert_eq!(uploaded.status, StatusCode::CREATED, "{}", uploaded.body);
        expected.insert(name, bytes);
    }
    assert_eq!(destination.get("/api/v1/goals").await.body["total"], 0);
    let bytes = export(&pool, &storage, &source, json!({})).await?;
    let restored = post_merge(&destination, &bytes, TRANSFER).await;
    assert_eq!(restored.status, StatusCode::OK, "{}", restored.body);
    assert_eq!(restored.body["data"]["attachments"], MAX_BACKUP_ATTACHMENTS);
    let goals = destination.get("/api/v1/goals").await.body;
    assert_eq!(goals["total"], 1);
    let id = goals["items"][0]["id"].as_str().expect("restored goal ID");
    assert_ne!(id, goal);
    verify_restored_files(&destination, id, expected).await;
    Ok(())
}

async fn verify_restored_files(
    account: &Client<'_>,
    goal: &str,
    mut expected: BTreeMap<String, [u8; 1]>,
) {
    let collection = format!("/api/v1/goals/{goal}/attachments");
    for offset in (0..expected.len()).step_by(100) {
        let page = account
            .get(&format!("{collection}?limit=100&offset={offset}"))
            .await;
        assert_eq!(page.status, StatusCode::OK, "{}", page.body);
        assert_eq!(page.body["total"], MAX_BACKUP_ATTACHMENTS);
        for item in page.body["items"].as_array().expect("file list") {
            let name = item["fileName"].as_str().expect("file name");
            let bytes = expected.remove(name).expect("one file with each name");
            let id = item["id"].as_str().expect("file ID");
            let path = format!("{collection}/{id}");
            downloaded(account, &path, &bytes, FIRST, &name.replace('.', "%2E")).await;
        }
    }
    assert!(expected.is_empty());
}

pub(super) fn assert_restore_events(events: &Value, expected: &[(&Value, &str)]) {
    assert_eq!(events["total"], expected.len());
    let items = events["items"].as_array().unwrap();
    assert_eq!(items.len(), expected.len());
    for (event, (actor, outcome)) in items.iter().zip(expected) {
        assert!(event["occurredAt"].as_str().unwrap().ends_with('Z'));
        assert_eq!(
            *event,
            json!({"actorId":actor,"peerAddress":"192.0.2.1",
                "occurredAt":event["occurredAt"],"eventType":"backup.restore","outcome":outcome})
        );
    }
}

// Simulate an export from an independent installation without deleting
// the original records. Preserve ID ordering and every reference.
pub(super) fn independent(
    bytes: &[u8],
    change: impl FnOnce(&mut Value),
) -> Result<(Vec<u8>, Value), BoxError> {
    let mut zip = ZipArchive::new(Cursor::new(bytes))?;
    let mut manifest: Value = serde_json::from_reader(zip.by_name("manifest.json")?)?;
    let mut rows: Value = serde_json::from_reader(zip.by_name("data.json")?)?;
    for collection in rows.as_object_mut().unwrap().values_mut() {
        for row in collection.as_array_mut().unwrap() {
            for (key, value) in row.as_object_mut().unwrap() {
                if key != "remoteId" && (key == "id" || key.ends_with("Id")) && !value.is_null() {
                    let old = Uuid::parse_str(value.as_str().unwrap())?;
                    *value = json!(Uuid::from_u128(old.as_u128() ^ (1u128 << 120)).to_string());
                }
            }
        }
    }
    change(&mut rows);
    for (name, collection) in rows.as_object().unwrap() {
        manifest["counts"][name] = json!(collection.as_array().unwrap().len());
    }
    let mut files = Vec::new();
    let attachments = rows["attachments"].as_array_mut().unwrap();
    let entries = manifest["attachments"].as_array_mut().unwrap();
    for (file, entry) in attachments.iter_mut().zip(entries) {
        let old = file["path"].as_str().unwrap().to_owned();
        let (prefix, extension) = old.rsplit_once('.').unwrap();
        assert!(prefix.starts_with("attachments/"));
        let path = format!("attachments/{}.{extension}", file["id"].as_str().unwrap());
        file["path"] = json!(path);
        entry["id"] = file["id"].clone();
        entry["path"] = file["path"].clone();
        files.push((old, path));
    }
    let data = serde_json::to_vec_pretty(&rows)?;
    manifest["data"]["sha256"] = json!(hex::encode(Sha256::digest(&data)));
    manifest["data"]["size"] = json!(data.len());
    let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
    let options = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
    writer.start_file("manifest.json", options)?;
    serde_json::to_writer_pretty(&mut writer, &manifest)?;
    writer.start_file("data.json", options)?;
    writer.write_all(&data)?;
    for (old, path) in files {
        writer.start_file(path, options)?;
        std::io::copy(&mut zip.by_name(&old)?, &mut writer)?;
    }
    Ok((writer.finish()?.into_inner(), rows))
}

fn restored_url(rows: &Value) -> String {
    let file = &rows["attachments"][0];
    let leaf = rows["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["id"] == file["workId"])
        .unwrap();
    format!(
        "/api/v1/projects/{}/tasks/{}/subtasks/{}/attachments/{}",
        file["projectId"].as_str().unwrap(),
        leaf["parentId"].as_str().unwrap(),
        file["workId"].as_str().unwrap(),
        file["id"].as_str().unwrap()
    )
}

async fn reject_invalid_graph(destination: &Client<'_>, original: &[u8]) -> Result<(), BoxError> {
    let (cycle, _) = independent(original, |rows| {
        let edges = rows["dependencies"].as_array_mut().unwrap();
        let task = edges
            .iter()
            .find(|edge| edge["blockerKind"] == "task")
            .unwrap()["blockerId"]
            .clone();
        let edge = edges
            .iter_mut()
            .find(|edge| edge["blockedKind"] == "project")
            .unwrap();
        edge["blockedKind"] = json!("task");
        edge["blockedId"] = task;
    })?;
    let (dangling, _) = independent(original, |rows| {
        rows["labelAssignments"][0]["labelId"] = json!(Uuid::now_v7().to_string());
    })?;
    let invalid_preview = request("POST", "/api/v1/backups/preview")
        .header(AUTHORIZATION, format!("Bearer {}", destination.token))
        .header(CONTENT_TYPE, "application/zip")
        .body(Body::from(dangling.clone()))?;
    let rejected = send(destination.router, invalid_preview).await;
    assert_eq!(rejected.status, StatusCode::BAD_REQUEST);
    assert_eq!(rejected.body["code"], "INVALID_BACKUP_DATA");
    let (wrong_field, _) = independent(original, |rows| {
        let missing = rows["fieldOptions"][0]["id"].clone();
        let value = rows["fieldValues"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|item| item["fieldType"] == "iteration")
            .unwrap();
        value["iterationId"] = missing;
    })?;
    let (wrong_parent, _) = independent(original, |rows| {
        let other_project = rows["projects"][0]["id"].clone();
        let leaf = rows["tombstones"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|row| row["kind"] == "subtask")
            .unwrap();
        leaf["projectId"] = other_project;
    })?;
    let (missing_deletion, _) = independent(original, |rows| {
        let last = rows["activity"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|row| row["deleted"] == true)
            .unwrap();
        last["deleted"] = json!(false);
        last["title"] = json!(true);
    })?;
    let (deleted_target, _) = independent(original, |rows| {
        let deleted = rows["tombstones"]
            .as_array()
            .unwrap()
            .iter()
            .find(|record| record["kind"] == "task")
            .unwrap();
        let id = deleted["id"].clone();
        rows["workLinks"][0]["workId"] = id;
    })?;
    for bytes in [
        cycle,
        dangling,
        wrong_field,
        wrong_parent,
        missing_deletion,
        deleted_target,
    ] {
        let reply = merge(destination, &bytes).await;
        assert_eq!(reply.status, StatusCode::BAD_REQUEST, "{}", reply.body);
        assert_eq!(reply.body["code"], "INVALID_BACKUP_DATA");
    }
    Ok(())
}

async fn reject_invalid_board_columns(
    destination: &Client<'_>,
    original: &[u8],
) -> Result<(), BoxError> {
    for ineligible in [false, true] {
        let (bytes, _) = independent(original, |rows| {
            let field = if ineligible {
                rows["fields"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|field| field["fieldType"] == "text")
                    .unwrap()["id"]
                    .clone()
            } else {
                json!(Uuid::now_v7().to_string())
            };
            let board = rows["views"]
                .as_array_mut()
                .unwrap()
                .iter_mut()
                .find(|view| view["title"] == "Daily")
                .expect("custom Board");
            board["boardColumnFieldId"] = field;
        })?;
        let reply = merge(destination, &bytes).await;
        assert_eq!(reply.status, StatusCode::BAD_REQUEST, "{}", reply.body);
        assert_eq!(reply.body["code"], "INVALID_BACKUP_DATA");
    }
    Ok(())
}

async fn deleted_history(owner: &Client<'_>, other: &Client<'_>, actor: Uuid, rows: &Value) {
    let items = rows["tombstones"].as_array().unwrap();
    assert_eq!(items.len(), 5);
    let text = rows.to_string();
    for secret in [
        "PrivateDiscardedTask",
        "PrivateDiscardedSubtask",
        "DiscardedNotes",
        "DiscardedSibling",
        "private-deleted-link",
    ] {
        assert!(!text.contains(secret));
    }
    for item in items {
        let id = item["id"].as_str().unwrap();
        let project = item["projectId"].as_str();
        let path = match item["kind"].as_str().unwrap() {
            "goal" => format!("/api/v1/goals/{id}"),
            "project" => format!("/api/v1/projects/{id}"),
            "task" => format!("/api/v1/projects/{}/tasks/{id}", project.unwrap()),
            "subtask" => {
                let task = item["parentId"].as_str().unwrap();
                let wrong = format!(
                    "/api/v1/projects/{}/tasks/{task}/subtasks/{id}/activity",
                    rows["projects"][0]["id"].as_str().unwrap()
                );
                assert_eq!(owner.get(&wrong).await.status, StatusCode::NOT_FOUND);
                format!(
                    "/api/v1/projects/{}/tasks/{task}/subtasks/{id}",
                    project.unwrap()
                )
            }
            _ => panic!("unexpected deleted kind"),
        };
        hidden(owner, &path).await;
        let history = format!("{path}/activity");
        assert_eq!(other.get(&history).await.status, StatusCode::NOT_FOUND);
        let reply = owner.get(&history).await;
        assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
        let events = reply.body["items"].as_array().unwrap();
        assert_eq!(events.len().to_string(), item["revision"].as_str().unwrap());
        assert_eq!(events[0]["action"], "created");
        let last = events.last().unwrap();
        assert_eq!(last["actorUserId"], actor.to_string());
        assert_eq!(last["action"], "deleted");
        assert_eq!(last["occurredAt"], item["deletedAt"]);
        assert_eq!(last["changedFields"], json!(["deletedAt"]));
    }
    assert_eq!(
        owner.get("/api/v1/search?q=discarded").await.body["total"],
        0
    );
}

async fn visible_fields(destination: &Client<'_>, rows: &Value) {
    inspect_fields(rows);
    assert_eq!(rows["fieldIterations"].as_array().unwrap().len(), 262);
    let cycle = &rows["fieldIterations"][0];
    let schedule = format!(
        "/api/v1/projects/{}/fields/{}/iterations/schedule",
        cycle["projectId"].as_str().unwrap(),
        cycle["fieldId"].as_str().unwrap()
    );
    assert_eq!(
        destination.get(&schedule).await.body,
        json!({"data":{"schedule":{"durationDays":14,"breakDays":2}}})
    );
    let values = rows["fieldValues"].as_array().unwrap();
    assert_eq!(values.len(), 5);
    for value in values {
        let project = value["projectId"].as_str().unwrap();
        let task = value["taskId"].as_str().unwrap();
        let field = value["fieldId"].as_str().unwrap();
        let path = format!("/api/v1/projects/{project}/tasks/{task}/fields/{field}");
        let (kind, column) = match value["fieldType"].as_str().unwrap() {
            "text" => ("text", "textValue"),
            "number" => ("number", "numberValue"),
            "date" => ("date", "dateValue"),
            "single_select" => ("singleSelect", "optionId"),
            "iteration" => ("iteration", "iterationId"),
            _ => panic!("unexpected field type"),
        };
        assert_eq!(
            destination.get(&path).await.body,
            json!({"data":{"type":kind,"value":value[column]}})
        );
    }
}

async fn visible_graph(destination: &Client<'_>, rows: &Value) {
    let project = rows["projects"][0]["id"].as_str().unwrap();
    let root = format!("/api/v1/projects/{project}");
    assert_eq!(
        destination
            .get(&format!("{root}/available-labels"))
            .await
            .body["total"],
        2
    );
    assert_eq!(destination.get("/api/v1/labels").await.body["total"], 1);
    for assignment in rows["labelAssignments"].as_array().unwrap() {
        let work = assignment["workId"].as_str().unwrap();
        let path = if assignment["workKind"] == "subtask" {
            let leaf = restored_url(rows);
            leaf.split_once("/attachments/").unwrap().0.to_owned()
        } else {
            format!("{root}/tasks/{work}")
        };
        let link = destination.get(&format!("{path}/label-assignments")).await;
        assert_eq!(link.body["total"], 1);
        assert_eq!(link.body["items"][0]["id"], assignment["id"]);
        assert_eq!(link.body["items"][0]["labelId"], assignment["labelId"]);
    }
    for edge in rows["dependencies"].as_array().unwrap() {
        let id = edge["id"].as_str().unwrap();
        let link = destination.get(&format!("/api/v1/dependencies/{id}")).await;
        assert_eq!(link.body["data"]["blocker"]["id"], edge["blockerId"]);
        assert_eq!(link.body["data"]["blocked"]["id"], edge["blockedId"]);
    }
    // Only labels assigned to top-level tasks contribute to search.
    assert_eq!(
        destination.get("/api/v1/search?q=review").await.body["total"],
        1
    );
    assert_eq!(
        destination.get("/api/v1/search?q=nursery").await.body["total"],
        0
    );
}

async fn check_attachment_rollback(
    pool: &DbPool,
    destination: &Client<'_>,
    actor: Uuid,
    fixture: &[u8],
    pending: &Path,
    target: &Path,
) -> Result<(), BoxError> {
    // An interrupted attempt or an unrelated file must never be overwritten.
    for path in [pending, target] {
        tokio::fs::write(path, b"preserve").await?;
        assert_eq!(
            merge(destination, fixture).await.status,
            StatusCode::CONFLICT
        );
        assert_eq!(tokio::fs::read(path).await?, b"preserve");
        tokio::fs::remove_file(path).await?;
    }
    // Force a deferred trigger failure after every insert and file sync.
    sqlx::query("ALTER TABLE owner_changes ADD CONSTRAINT reject_merge CHECK (false) NOT VALID")
        .execute(pool)
        .await?;
    assert_eq!(
        merge(destination, fixture).await.status,
        StatusCode::INTERNAL_SERVER_ERROR
    );
    sqlx::query("ALTER TABLE owner_changes DROP CONSTRAINT reject_merge")
        .execute(pool)
        .await?;
    assert_eq!(tokio::fs::read(pending).await?, IMAGE);
    let empty: bool = sqlx::query_scalar(
        "SELECT NOT EXISTS (SELECT FROM records WHERE owner_id=$1)
        AND NOT EXISTS (SELECT FROM deleted_work_scope WHERE owner_id=$1)
        AND NOT EXISTS (SELECT FROM work_links WHERE owner_id=$1)
        AND NOT EXISTS (SELECT FROM record_activity WHERE owner_id=$1)
        AND NOT EXISTS (SELECT FROM project_fields WHERE owner_id=$1)
        AND NOT EXISTS (SELECT FROM project_field_options WHERE owner_id=$1)
        AND NOT EXISTS (SELECT FROM project_field_iterations WHERE owner_id=$1)
        AND NOT EXISTS (SELECT FROM task_field_values WHERE owner_id=$1)
        AND NOT EXISTS (SELECT FROM labels WHERE owner_id=$1)
        AND NOT EXISTS (SELECT FROM label_assignments WHERE owner_id=$1)
        AND NOT EXISTS (SELECT FROM dependencies WHERE owner_id=$1)
        AND NOT EXISTS (SELECT FROM attachments WHERE owner_id=$1)",
    )
    .bind(actor)
    .fetch_one(pool)
    .await?;
    assert!(empty);
    Ok(())
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn encrypted_planning_ids_survive_import_attempts_by_other_accounts(
    pool: DbPool,
) -> Result<(), BoxError> {
    let (folder, storage) = crate::sealed::storage(&pool).await;
    let (router, user, admin) =
        raw_sessions_with_storage(pool.clone(), Some((storage.clone(), 1024))).await;
    let owner = Device::new(&router, &user).await;
    let viewer = Client {
        router: &router,
        token: data(&admin, "token"),
    };
    let additional = register(&router, "second", None).await;
    let second = Client {
        router: &router,
        token: data(&additional, "token"),
    };
    let project = crate::tasks::project(&owner.client).await;
    let (task, _) = create_item(
        &owner.client,
        &format!("{project}/tasks"),
        FIRST,
        json!({"title":"Preserved"}),
    )
    .await;
    join(&owner.client, &viewer, &project, "root", "viewer").await;
    assert_eq!(viewer.get(&task).await.status, StatusCode::OK);
    let member = format!("{project}/members/{}", account(&admin));
    let revoke = owner
        .client
        .write("DELETE", &member, None, Value::Null)
        .await;
    assert_eq!(revoke.status, StatusCode::NO_CONTENT);
    let archive = export(&pool, &storage, &owner.client, json!({})).await?;
    owner.turn_on().await;
    for (other, encrypted_zip) in [(&viewer, false), (&second, true)] {
        let before = other.get("/api/v1/changes").await.body;
        let refused = merge(other, &archive).await;
        assert_eq!(refused.status, StatusCode::CONFLICT, "{}", refused.body);
        assert_eq!(refused.body["code"], "BACKUP_CONFLICT");
        assert_eq!(other.get("/api/v1/changes").await.body, before);
        assert_eq!(other.get(&task).await.status, StatusCode::NOT_FOUND);
        let accepted = if encrypted_zip {
            let _encryption = ENCRYPTION_FIXTURE.lock().await;
            crate::backups::encrypted::transfer_zip(other, &archive).await?
        } else {
            post_merge(other, &archive, TRANSFER).await
        };
        assert_eq!(accepted.status, StatusCode::OK, "{}", accepted.body);
        assert_eq!(accepted.body["data"]["tasks"], 1);
        assert!(!accepted.body.to_string().contains(project_id(&project)));
        assert_eq!(other.get(&task).await.status, StatusCode::NOT_FOUND);
        let own = other.get("/api/v1/projects").await;
        let id = own.body["items"][0]["id"]
            .as_str()
            .expect("imported project");
        assert_ne!(id, project_id(&project));
        let work = other.get(&format!("/api/v1/projects/{id}/tasks")).await;
        assert_eq!(work.body["items"][0]["title"], "Preserved");
        let copied = work.body["items"][0]["id"].as_str().expect("new ID");
        assert!(!task.ends_with(copied));
    }
    let disabled = owner.turn_off().await;
    assert_eq!(disabled.status, StatusCode::NO_CONTENT, "{}", disabled.body);
    assert_eq!(
        data(&owner.client.get(&task).await.body, "title"),
        "Preserved"
    );
    join(&owner.client, &viewer, &project, "root", "viewer").await;
    assert_eq!(viewer.get(&task).await.status, StatusCode::OK);
    tokio::fs::remove_dir_all(folder).await?;
    Ok(())
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn transfer_keeps_the_private_graph_and_its_staged_attachment(
    pool: DbPool,
) -> Result<(), BoxError> {
    let (folder, storage) = crate::sealed::storage(&pool).await;
    let (router, user, admin) =
        raw_sessions_with_storage(pool.clone(), Some((storage.clone(), 1024))).await;
    let source = Client {
        router: &router,
        token: data(&user, "token"),
    };
    let destination = Client {
        router: &router,
        token: data(&admin, "token"),
    };
    let source_path = fixture(&pool, &source).await;
    let archive = export(&pool, &storage, &source, json!({})).await?;
    let own = post_merge(&source, &archive, TRANSFER).await;
    assert_eq!(own.body["code"], "BACKUP_CONFLICT");
    let invalid = post_merge(&destination, &archive, "/api/v1/backups/merge?reassign=all").await;
    assert_eq!(invalid.status, StatusCode::BAD_REQUEST);
    let accepted = post_merge(&destination, &archive, TRANSFER).await;
    assert_eq!(accepted.status, StatusCode::OK, "{}", accepted.body);
    let copy = export(&pool, &storage, &destination, json!({})).await?;
    let mut zip = ZipArchive::new(Cursor::new(copy))?;
    let rows: Value = serde_json::from_reader(zip.by_name("data.json")?)?;
    let path = restored_url(&rows);
    assert_ne!(path, source_path);
    downloaded(&destination, &path, IMAGE, FIRST, "photo%2Epng").await;
    downloaded(&source, &source_path, IMAGE, FIRST, "photo%2Epng").await;
    assert_eq!(source.get(&path).await.status, StatusCode::NOT_FOUND);
    assert_eq!(
        destination.get(&source_path).await.status,
        StatusCode::NOT_FOUND
    );
    visible_graph(&destination, &rows).await;
    visible_fields(&destination, &rows).await;
    let actor: Uuid = account(&admin).parse()?;
    deleted_history(&destination, &source, actor, &rows).await;
    let private: bool = sqlx::query_scalar(
        "SELECT NOT EXISTS (SELECT FROM projects p WHERE p.owner_id=$1
            AND NOT EXISTS (SELECT FROM assistant_project_preferences a
              WHERE a.owner_id=p.owner_id AND a.project_id=p.id AND a.excluded))
            AND NOT EXISTS (SELECT FROM members WHERE owner_id=$1)",
    )
    .bind(actor)
    .fetch_one(&pool)
    .await?;
    assert!(private);
    assert!(
        rows["workLinks"]
            .as_array()
            .unwrap()
            .iter()
            .any(|link| link["remoteId"] == "remote-task")
    );
    tokio::fs::remove_dir_all(folder).await?;
    Ok(())
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn only_full_backups_restore_goal_files(pool: DbPool) -> Result<(), BoxError> {
    migrate::prepare(&pool, true).await?;
    let root = std::env::temp_dir().join(Uuid::now_v7().to_string());
    let storage = Arc::new(LocalAttachments::open(&root, pool.clone()).await?);
    let (router, user, admin) =
        raw_sessions_with_storage(pool.clone(), Some((storage.clone(), 1024))).await;
    let source = Client {
        router: &router,
        token: data(&user, "token"),
    };
    let destination = Client {
        router: &router,
        token: data(&admin, "token"),
    };
    let goal = crate::projects::goal(&source).await;
    let project = crate::projects::create(&source, &goal).await;
    let path = format!("/api/v1/goals/{goal}/attachments");
    let photo = upload(&source, &path, "goal.png", IMAGE).await;
    assert_eq!(photo.status, StatusCode::CREATED);
    let selected = export(
        &pool,
        &storage,
        &source,
        json!({"projectIds":[project_id(&project)],"includeAttachments":true}),
    )
    .await?;
    let summary =
        milestones_backup::preview(Cursor::new(&selected)).expect("valid selected archive");
    assert_eq!(
        (summary.projects, summary.goals, summary.attachments),
        (1, 1, 0)
    );
    assert_eq!(ZipArchive::new(Cursor::new(selected))?.len(), 2);

    let archive = export(&pool, &storage, &source, json!({})).await?;
    let (bytes, rows) = independent(&archive, |_| {})?;
    let file = &rows["attachments"][0];
    assert_eq!(file["goalId"], rows["goals"][0]["id"]);
    for key in ["projectId", "workId", "workKind"] {
        assert_eq!(file.get(key), Some(&Value::Null));
    }
    let reply = merge(&destination, &bytes).await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    assert_eq!(reply.body["data"]["attachments"], 1);
    let restored = format!(
        "/api/v1/goals/{}/attachments/{}",
        file["goalId"].as_str().unwrap(),
        file["id"].as_str().unwrap()
    );
    downloaded(&destination, &restored, IMAGE, FIRST, "goal%2Epng").await;
    assert_eq!(source.get(&restored).await.status, StatusCode::NOT_FOUND);
    tokio::fs::remove_dir_all(root).await?;
    Ok(())
}

/// The task is older than the project it is in now.
#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn a_moved_and_assigned_task_is_restored_with_its_history(
    pool: DbPool,
) -> Result<(), BoxError> {
    migrate::prepare(&pool, true).await?;
    let root = std::env::temp_dir().join(Uuid::now_v7().to_string());
    let storage = Arc::new(LocalAttachments::open(&root, pool.clone()).await?);
    let (router, user, admin) =
        raw_sessions_with_storage(pool.clone(), Some((storage.clone(), 1024))).await;
    let client = |session| Client {
        router: &router,
        token: data(session, "token"),
    };
    let (source, destination) = (client(&user), client(&admin));
    let first = crate::tasks::project(&source).await;
    let tasks = format!("{first}/tasks");
    let (task, _) = create_item(&source, &tasks, FIRST, json!({"title":"Plant"})).await;
    let people = json!({"accountIds":[user["data"]["user"]["id"]]});
    let file = upload(&source, &format!("{task}/attachments"), "bed.png", IMAGE).await;
    assert_eq!(file.status, StatusCode::CREATED);
    let assignees = format!("{task}/assignees");
    let reply = source.write("PUT", &assignees, Some(FIRST), people).await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    let second = crate::tasks::project(&source).await;
    let target = json!({"projectId":project_id(&second)});
    let action = format!("{task}/move");
    let reply = source.write("POST", &action, Some(SECOND), target).await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);

    let archive = export(&pool, &storage, &source, json!({})).await?;
    let (bytes, rows) = independent(&archive, |_| {})?;
    let reply = merge(&destination, &bytes).await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    let moved = &rows["tasks"][0];
    let restored = format!(
        "/api/v1/projects/{}/tasks/{}/activity",
        moved["projectId"].as_str().expect("project ID"),
        moved["id"].as_str().expect("task ID")
    );
    let activity = destination.get(&restored).await.body;
    let changed = |index: usize| &activity["items"][index]["changedFields"];
    assert_eq!(
        [changed(1), changed(2)],
        [&json!(["assignees"]), &json!(["projectId"])]
    );
    tokio::fs::remove_dir_all(root).await?;
    Ok(())
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn merge_preserves_records_relations_history_and_search(
    pool: DbPool,
) -> Result<(), BoxError> {
    migrate::prepare(&pool, true).await?;
    let root = std::env::temp_dir().join(Uuid::now_v7().to_string());
    let storage = Arc::new(LocalAttachments::open(&root, pool.clone()).await?);
    let (router, user, admin) =
        raw_sessions_with_storage(pool.clone(), Some((storage.clone(), 1024))).await;
    let source = Client {
        router: &router,
        token: data(&user, "token"),
    };
    let destination = Client {
        router: &router,
        token: data(&admin, "token"),
    };
    let original_path = fixture(&pool, &source).await;
    let source_task = original_path.split_once("/subtasks/").expect("task path").0;
    let item: Uuid = source_task.rsplit('/').next().expect("task ID").parse()?;
    let source_owner: Uuid = user["data"]["user"]["id"]
        .as_str()
        .expect("owner ID")
        .parse()?;
    accept_recurrence(&pool, source_owner, item).await?;
    let links = source.get(&format!("{source_task}/links")).await;
    assert!(links.body["taskiesLastChanges"][0]["acceptedAt"].is_string());
    let project = original_path.split_once("/tasks/").expect("project path").0;
    let views = source.get(&format!("{project}/views")).await;
    let table = views.body["items"]
        .as_array()
        .expect("views")
        .iter()
        .find(|view| view["layout"] == "table")
        .expect("Table");
    let table_path = format!(
        "{project}/views/{}",
        table["id"].as_str().expect("Table ID")
    );
    let widths = json!({"title": 288, "priority": 120});
    let saved = source
        .write(
            "PATCH",
            &table_path,
            Some(FIRST),
            json!({"tableColumnWidths": widths}),
        )
        .await;
    assert_eq!(saved.status, StatusCode::OK, "{}", saved.body);
    let original = export(&pool, &storage, &source, json!({})).await?;
    let before = destination.get("/api/v1/changes").await.body;
    let audit = format!("{AUDIT}?eventType=backup.restore");
    let anonymous = request("POST", "/api/v1/backups/merge")
        .header(CONTENT_TYPE, "application/zip")
        .body(Body::from(original.clone()))?;
    assert_eq!(
        send(&router, anonymous).await.status,
        StatusCode::UNAUTHORIZED
    );
    assert_restore_events(&destination.get(&audit).await.body, &[]);
    for caller in [&source, &destination] {
        let rejected = merge(caller, &original).await;
        assert_eq!(rejected.status, StatusCode::CONFLICT, "{}", rejected.body);
        assert_eq!(rejected.body["code"], "BACKUP_CONFLICT");
    }
    assert_eq!(destination.get("/api/v1/changes").await.body, before);
    let admin_id = &admin["data"]["user"]["id"];
    let user_id = &user["data"]["user"]["id"];
    let failures = destination.get(&audit).await.body;
    assert_restore_events(&failures, &[(admin_id, "failed"), (user_id, "failed")]);
    sqlx::query(
        "ALTER TABLE security_audit ADD CONSTRAINT reject_restore_failure
        CHECK (event_type <> 'backup.restore' OR outcome <> 'failed') NOT VALID",
    )
    .execute(&pool)
    .await?;
    let rejected = merge(&destination, &original).await;
    assert_eq!(rejected.status, StatusCode::CONFLICT);
    assert_eq!(rejected.body["code"], "BACKUP_CONFLICT");
    sqlx::query("ALTER TABLE security_audit DROP CONSTRAINT reject_restore_failure")
        .execute(&pool)
        .await?;
    reject_invalid_graph(&destination, &original).await?;
    reject_invalid_board_columns(&destination, &original).await?;
    for (field, value) in [
        ("source", json!("other-account")),
        ("actorUserId", json!(source_owner)),
    ] {
        let (malicious, _) = independent(&original, |rows| {
            let event = rows["activity"]
                .as_array_mut()
                .expect("activity")
                .iter_mut()
                .find(|event| event["source"] == "taskies")
                .expect("Taskies event");
            event[field] = value;
        })?;
        let denied = merge(&destination, &malicious).await;
        assert_eq!(denied.body["code"], "INVALID_BACKUP_DATA");
    }
    assert_eq!(destination.get("/api/v1/changes").await.body, before);
    assert_eq!(destination.get(&audit).await.body, failures);
    let (fixture, expected) = independent(&original, |_| {})?;
    let actor = Uuid::parse_str(admin_id.as_str().unwrap())?;
    let file = &expected["attachments"][0];
    let restored_path = restored_url(&expected);
    let target = root.join(format!("{actor}.{}", file["id"].as_str().unwrap()));
    let pending = root.join(format!("{actor}.{}.pending", file["id"].as_str().unwrap()));
    check_attachment_rollback(&pool, &destination, actor, &fixture, &pending, &target).await?;
    assert_eq!(
        destination.get(&restored_path).await.status,
        StatusCode::NOT_FOUND
    );
    assert_eq!(destination.get("/api/v1/changes").await.body, before);
    assert_eq!(destination.get(&audit).await.body, failures);
    storage.reconcile().await?;
    assert!(!pending.exists() && !target.exists());
    downloaded(&source, &original_path, IMAGE, FIRST, "photo%2Epng").await;
    let result = merge(&destination, &fixture).await;
    assert_eq!(result.status, StatusCode::OK, "{}", result.body);
    assert_eq!(result.body["data"]["subtasks"], 1);
    assert_eq!(result.body["data"]["attachments"], 1);
    downloaded(&destination, &restored_path, IMAGE, FIRST, "photo%2Epng").await;
    assert_eq!(
        source.get(&restored_path).await.status,
        StatusCode::NOT_FOUND
    );
    // A lost commit reply leaves only the pending name. Committed metadata
    // keeps the bytes readable before and after reconciliation.
    tokio::fs::rename(&target, &pending).await?;
    downloaded(&destination, &restored_path, IMAGE, FIRST, "photo%2Epng").await;
    storage.reconcile().await?;
    assert!(target.exists() && !pending.exists());
    downloaded(&destination, &restored_path, IMAGE, FIRST, "photo%2Epng").await;
    let restored_task = restored_path.split_once("/subtasks/").expect("task path").0;
    let restored_history = destination.get(&format!("{restored_task}/activity")).await;
    let events = restored_history.body["items"]
        .as_array()
        .expect("restored history");
    assert!(events[0].get("source").is_none());
    let taskies = events.last().expect("recurrence activity");
    assert_eq!(taskies["source"], "taskies");
    assert_eq!(taskies["actorUserId"], actor.to_string());
    assert_eq!(taskies["changedFields"], json!(["links"]));
    let links = destination.get(&format!("{restored_task}/links")).await;
    assert!(links.body.get("taskiesLastChanges").is_none());
    deleted_history(&destination, &source, actor, &expected).await;
    visible_graph(&destination, &expected).await;
    visible_fields(&destination, &expected).await;
    let view = expected["views"]
        .as_array()
        .expect("views")
        .iter()
        .find(|view| view["tableColumnWidths"] == widths)
        .expect("exported Table column widths");
    let restored_table = format!(
        "/api/v1/projects/{}/views/{}",
        view["projectId"].as_str().expect("project ID"),
        view["id"].as_str().expect("Table ID"),
    );
    let restored = destination.get(&restored_table).await;
    assert_eq!(restored.status, StatusCode::OK);
    assert_eq!(restored.body["data"]["tableColumnWidths"], widths);
    let after = destination.get("/api/v1/changes").await.body;
    assert_ne!(before, after);
    assert_eq!(
        merge(&destination, &fixture).await.status,
        StatusCode::CONFLICT
    );
    assert_eq!(destination.get("/api/v1/changes").await.body, after);
    assert_eq!(
        destination.get("/api/v1/search?q=seedlings").await.body["total"],
        1
    );
    let events = destination.get(&audit).await;
    assert_eq!(events.status, StatusCode::OK);
    assert_restore_events(
        &events.body,
        &[
            (admin_id, "failed"),
            (admin_id, "succeeded"),
            (admin_id, "failed"),
            (user_id, "failed"),
        ],
    );
    let again = export(&pool, &storage, &destination, json!({})).await?;
    let mut zip = ZipArchive::new(Cursor::new(again))?;
    let rows: Value = serde_json::from_reader(zip.by_name("data.json")?)?;
    assert_reexported_board(&rows);
    assert_reexported_roadmap(&rows);
    assert_reexported_links(&rows);
    assert_eq!(rows, expected);
    tokio::fs::remove_dir_all(root).await?;
    Ok(())
}

fn assert_reexported_board(rows: &Value) {
    let board = rows["views"]
        .as_array()
        .unwrap()
        .iter()
        .find(|view| view["title"] == "Daily")
        .expect("re-exported Board");
    let team = rows["fields"]
        .as_array()
        .unwrap()
        .iter()
        .find(|field| field["fieldType"] == "single_select")
        .expect("re-exported field");
    assert_eq!(board["boardColumnFieldId"], team["id"]);
    assert_eq!(board["boardSwimlane"], "priority");
    assert_eq!(
        rows["viewVisibleFields"],
        json!([{
            "projectId": board["projectId"], "viewId": board["id"], "fieldId": team["id"]
        }])
    );
    assert_eq!(
        rows["viewWipLimits"],
        json!([{
            "projectId": board["projectId"], "viewId": board["id"],
            "laneKind": "unassigned", "laneId": null, "maxItems": 0
        }])
    );
}

fn assert_reexported_links(rows: &Value) {
    let links = rows["workLinks"].as_array().unwrap();
    assert_eq!(links.len(), 3);
    let leaf: Vec<_> = links
        .iter()
        .filter(|link| link["workKind"] == "subtask")
        .map(|link| (&link["position"], &link["app"], &link["remoteId"]))
        .collect();
    assert_eq!(
        json!(leaf),
        json!([[0, "habits", "gym/日"], [1, "taskies", "remote-leaf"]])
    );
    assert!(
        links
            .iter()
            .any(|link| link["workKind"] == "task" && link["remoteId"] == "remote-task")
    );
    let edits: Vec<_> = rows["activity"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|row| row["links"] == true)
        .collect();
    assert_eq!(edits.len(), 5);
    assert_eq!(
        edits
            .iter()
            .filter(|event| event["source"] == "taskies")
            .count(),
        1
    );
    assert!(
        rows["tombstones"]
            .as_array()
            .unwrap()
            .iter()
            .any(|record| { edits.iter().any(|event| event["recordId"] == record["id"]) })
    );
}

fn assert_reexported_roadmap(rows: &Value) {
    let roadmap = rows["views"]
        .as_array()
        .unwrap()
        .iter()
        .find(|view| view["layout"] == "roadmap")
        .expect("re-exported Roadmap");
    for (property, title) in [
        ("roadmapStartFieldId", "Kickoff"),
        ("roadmapEndFieldId", "Deadline"),
    ] {
        let date = rows["fields"]
            .as_array()
            .unwrap()
            .iter()
            .find(|field| field["title"] == title)
            .expect("re-exported Date field");
        assert_eq!(roadmap[property], date["id"]);
    }
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn files_follow_only_committed_keys_on_download_export_and_delete(
    pool: DbPool,
) -> Result<(), BoxError> {
    migrate::prepare(&pool, true).await?;
    let root = std::env::temp_dir().join(Uuid::now_v7().to_string());
    let storage = Arc::new(LocalAttachments::open(&root, pool.clone()).await?);
    let (router, user, admin) =
        raw_sessions_with_storage(pool.clone(), Some((storage.clone(), 1024))).await;
    let owner = Client {
        router: &router,
        token: data(&user, "token"),
    };
    let other = Client {
        router: &router,
        token: data(&admin, "token"),
    };
    let actor = Uuid::parse_str(user["data"]["user"]["id"].as_str().unwrap())?;
    let project = crate::tasks::project(&owner).await;
    let (task, _) = create_item(
        &owner,
        &format!("{project}/tasks"),
        FIRST,
        json!({"title":"Plan"}),
    )
    .await;
    let collection = format!("{task}/attachments");
    let created = upload(&owner, &collection, "photo.png", b"old").await;
    let id = Uuid::parse_str(data(&created.body, "id"))?;
    let path = format!("{collection}/{id}");
    let original = root.join(format!("{actor}.{id}"));
    let aborted = Uuid::now_v7();
    let pending = root.join(format!("{actor}.{aborted}.pending"));
    let switch = "UPDATE attachments SET file_id=$1 WHERE owner_id=$2 AND id=$3";
    let mut tx = pool.begin().await?;
    sqlx::query("SELECT pg_advisory_xact_lock($1, hashtext($2::uuid::text))")
        .bind(i32::from_be_bytes(*b"matt"))
        .bind(aborted)
        .execute(&mut *tx)
        .await?;
    tokio::fs::write(&pending, b"new").await?;
    sqlx::query(switch)
        .bind(aborted)
        .bind(actor)
        .bind(id)
        .execute(&mut *tx)
        .await?;
    storage.reconcile().await?;
    assert!(pending.exists());
    downloaded(&owner, &path, b"old", FIRST, "photo%2Epng").await;
    tx.rollback().await?;
    storage.reconcile().await?;
    assert!(!pending.exists());
    downloaded(&owner, &path, b"old", FIRST, "photo%2Epng").await;

    let key = Uuid::now_v7();
    let pending = root.join(format!("{actor}.{key}.pending"));
    let target = root.join(format!("{actor}.{key}"));
    tokio::fs::write(&pending, b"new").await?;
    sqlx::query(switch)
        .bind(key)
        .bind(actor)
        .bind(id)
        .execute(&pool)
        .await?;
    downloaded(&owner, &path, b"new", FIRST, "photo%2Epng").await;
    assert_eq!(other.get(&path).await.status, StatusCode::NOT_FOUND);
    storage.reconcile().await?;
    assert!(target.exists() && !pending.exists());
    let renamed = owner
        .write("PATCH", &path, Some(FIRST), json!({"fileName":"fresh.png"}))
        .await;
    assert_eq!(renamed.status, StatusCode::OK);
    assert!(!renamed.body.to_string().contains(&key.to_string()));
    downloaded(&owner, &path, b"new", SECOND, "fresh%2Epng").await;
    let archive = export(&pool, &storage, &owner, json!({})).await?;
    let mut zip = ZipArchive::new(Cursor::new(archive))?;
    let rows: Value = serde_json::from_reader(zip.by_name("data.json")?)?;
    let manifest: Value = serde_json::from_reader(zip.by_name("manifest.json")?)?;
    for data in [&rows, &manifest] {
        assert!(!data.to_string().contains(&key.to_string()));
        assert_eq!(data["attachments"][0]["id"], id.to_string());
    }
    let mut bytes = Vec::new();
    zip.by_name(rows["attachments"][0]["path"].as_str().unwrap())?
        .read_to_end(&mut bytes)?;
    assert_eq!(bytes, b"new");
    let removed = owner
        .write("DELETE", &path, Some(SECOND), Value::Null)
        .await;
    assert_eq!(removed.status, StatusCode::NO_CONTENT);
    assert!(!target.exists());
    storage.reconcile().await?;
    assert_eq!(tokio::fs::read(original).await?, b"old");
    tokio::fs::remove_dir_all(root).await?;
    Ok(())
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn uploads_and_both_merge_formats_share_the_live_owner_quota(
    pool: DbPool,
) -> Result<(), BoxError> {
    migrate::prepare(&pool, true).await?;
    let root = std::env::temp_dir().join(Uuid::now_v7().to_string());
    let storage = Arc::new(LocalAttachments::open(&root, pool.clone()).await?);
    let mut config = crate::config();
    config.attachment_owner_max_bytes = Some(IMAGE.len() as u64);
    let (router, _, admin) = crate::resources::raw_sessions_with_config(
        pool.clone(),
        Some((storage.clone(), 1024)),
        config,
    )
    .await;
    let owner = Client {
        router: &router,
        token: data(&admin, "token"),
    };
    let actor = &admin["data"]["user"]["id"];
    let project = crate::tasks::project(&owner).await;
    let (task, _) = create_item(
        &owner,
        &format!("{project}/tasks"),
        FIRST,
        json!({"title":"Garden"}),
    )
    .await;
    let collection = format!("{task}/attachments");
    let created = upload(&owner, &collection, "photo.png", IMAGE).await;
    assert_eq!(created.status, StatusCode::CREATED);
    let original = format!("{collection}/{}", data(&created.body, "id"));
    let before = owner.get("/api/v1/changes").await.body;
    let files_before = std::fs::read_dir(&root)?.count();
    let rejected = upload(&owner, &collection, "extra.png", b"x").await;
    assert_eq!(rejected.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(rejected.body["code"], "ATTACHMENT_QUOTA_EXCEEDED");
    assert_eq!(std::fs::read_dir(&root)?.count(), files_before);

    let archive = export(&pool, &storage, &owner, json!({})).await?;
    let (zip, rows) = independent(&archive, |_| {})?;
    let file = &rows["attachments"][0];
    let id = file["id"].as_str().unwrap();
    let name = format!("{}.{id}", actor.as_str().unwrap());
    let path = format!(
        "/api/v1/projects/{}/tasks/{}/attachments/{id}",
        file["projectId"].as_str().unwrap(),
        file["workId"].as_str().unwrap()
    );
    let _encryption = ENCRYPTION_FIXTURE.lock().await;
    for reply in [
        merge(&owner, &zip).await,
        crate::backups::encrypted::merge_zip(&owner, &zip).await?,
    ] {
        assert_eq!(
            reply.status,
            StatusCode::UNPROCESSABLE_ENTITY,
            "{}",
            reply.body
        );
        assert_eq!(reply.body["code"], "ATTACHMENT_QUOTA_EXCEEDED");
    }
    assert_eq!(owner.get("/api/v1/changes").await.body, before);
    assert_eq!(owner.get(&path).await.status, StatusCode::NOT_FOUND);
    assert!(!root.join(&name).exists() && !root.join(format!("{name}.pending")).exists());
    let audit = format!("{AUDIT}?eventType=backup.restore");
    assert_restore_events(
        &owner.get(&audit).await.body,
        &[(actor, "failed"), (actor, "failed")],
    );
    downloaded(&owner, &original, IMAGE, FIRST, "photo%2Epng").await;
    let removed = owner
        .write("DELETE", &original, Some(FIRST), Value::Null)
        .await;
    assert_eq!(removed.status, StatusCode::NO_CONTENT);
    let retry = crate::backups::encrypted::merge_zip(&owner, &zip).await?;
    assert_eq!(retry.status, StatusCode::OK, "{}", retry.body);
    downloaded(&owner, &path, IMAGE, FIRST, "photo%2Epng").await;
    storage.reconcile().await?;
    tokio::fs::remove_dir_all(root).await?;
    Ok(())
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn taskies_paired_creation_and_deletion_survive_published_backup_restore(
    pool: DbPool,
) -> Result<(), BoxError> {
    use milestones_core::ActivitySource;

    migrate::prepare(&pool, true).await?;
    let root = tempfile::tempdir()?;
    let storage = Arc::new(LocalAttachments::open(&root.path().join("files"), pool.clone()).await?);
    let mut config = crate::config();
    config.taskies_links_enabled = true;
    config.taskies_reference_writes_enabled = true;
    config.taskies_task_creates_enabled = true;
    config.taskies_task_deletions_enabled = true;
    let (router, session, _) =
        raw_sessions_with_config(pool.clone(), Some((storage.clone(), 1024)), config).await;
    let owner = Client {
        router: &router,
        token: data(&session, "token"),
    };
    let owner_id = account(&session).parse()?;
    let project = crate::tasks::project(&owner).await;
    let sync = async |body: Value| {
        let req = request("POST", "/api/v1/sync")
            .header(AUTHORIZATION, format!("Bearer {}", owner.token))
            .header(CONTENT_TYPE, "application/json")
            .header("X-Taskies-Link", "1")
            .body(Body::from(body.to_string()))
            .expect("Taskies request");
        let reply = send(&router, req).await;
        assert_eq!(reply.status, StatusCode::OK);
        reply.body
    };
    let server = "https://taskies.example.org";
    let peer_id = "seedlings";
    let accepted = sync(json!({"pairedCreate":{
        "projectId":project_id(&project),"title":"Paired seedlings",
        "taskiesServer":server,"taskiesOwner":Uuid::now_v7(),"taskiesId":peer_id,
        "createdAt":jiff::Timestamp::now().as_millisecond()
    }}))
    .await;
    let task: Uuid = accepted["accepted"][0]["id"]
        .as_str()
        .expect("paired task")
        .parse()?;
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
        let archive = export(&pool, &storage, &owner, json!({})).await?;
        let preview = preview(&owner, &archive).await;
        assert_eq!(preview.status, StatusCode::OK, "{}", preview.body);
        assert_eq!(preview.body["data"]["tasks"], u32::from(!deleted));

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
        verify_taskies_restore(&router, &pool, &destination, &archive, &notes, deleted).await?;
    }
    Ok(())
}

async fn verify_taskies_restore(
    router: &axum::Router,
    pool: &DbPool,
    session: &Value,
    archive: &[u8],
    notes: &str,
    deleted: bool,
) -> Result<(), BoxError> {
    let owner: Uuid = account(session).parse()?;
    let destination = Client {
        router,
        token: data(session, "token"),
    };
    assert_eq!(destination.get("/api/v1/projects").await.body["total"], 0);
    let imported = post_merge(&destination, archive, TRANSFER).await;
    assert_eq!(imported.status, StatusCode::OK, "{}", imported.body);
    let projects = destination.get("/api/v1/projects").await;
    assert_eq!(projects.body["total"], 1);
    let project = projects.body["items"][0]["id"].as_str().expect("project");
    let task: Uuid = sqlx::query_scalar(
        "SELECT record_id FROM record_activity
         WHERE owner_id = $1 AND kind = 'task' AND revision = 1 AND source = 'taskies'",
    )
    .bind(owner)
    .fetch_one(pool)
    .await?;
    let path = format!("/api/v1/projects/{project}/tasks/{task}");
    if deleted {
        hidden(&destination, &path).await;
    } else {
        let work = destination.get(&path).await;
        assert_eq!(work.status, StatusCode::OK);
        assert_eq!(work.body["data"]["title"], "Paired seedlings");
        assert!(
            work.body["data"]["description"] == notes,
            "restored notes differ"
        );
    }
    let activity = destination.get(&format!("{path}/activity")).await;
    assert_eq!(activity.status, StatusCode::OK, "{}", activity.body);
    let events = activity.body["items"]
        .as_array()
        .expect("restored activity");
    assert_eq!(events.len(), 2 + usize::from(deleted));
    assert!(events.iter().all(|event| event["source"] == "taskies"));
    assert_eq!(events[0]["action"], "created");
    assert_eq!(events[1]["changedFields"], json!(["description"]));
    if deleted {
        assert_eq!(events[2]["action"], "deleted");
    }
    Ok(())
}
