use std::collections::BTreeMap;
use std::io::{Cursor, Write};

use axum::http::StatusCode;
use axum::http::header::ETAG;
use milestones_client::{BackupChoice, Engine};
use milestones_core::{BoxError, LinkApp, MAX_BACKUP_ATTACHMENTS};
use milestones_database::DbPool;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use uuid::Uuid;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

use crate::backups::{
    ENCRYPTION_FIXTURE, FULL, IMAGE, PASSPHRASE, app_link, encrypted, inspect_fields, project_id,
    put_photo, sprints, team_options,
};
use crate::encrypted::{Line, ask, code, create, line, me, start};
use crate::resources::{
    Client, FIRST, hidden, raw_sessions_with_config, raw_sessions_with_storage,
    sessions_with_storage,
};
use crate::sharing::{account, join};
use crate::tasks::{SECOND, create_item};
use crate::{data, register};

async fn fixture(owner: &Client<'_>, device: &Engine<Line>) -> String {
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
    deleted_fixture(owner, &project).await;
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
    app_link(owner, &task, LinkApp::Taskies, "remote-task").await;
    app_link(owner, &leaf, LinkApp::Habits, "gym/日").await;
    app_link(owner, &leaf, LinkApp::Taskies, "remote-leaf").await;
    device
        .sync()
        .await
        .expect("the archive device sees the subtask before uploading its attachment");
    put_photo(device, &format!("{leaf}/attachments"), "photo.png", IMAGE).await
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

async fn deleted_fixture(owner: &Client<'_>, live_project: &str) {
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
    app_link(owner, &removed, LinkApp::Taskies, "private-deleted-link").await;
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

async fn transfer(
    destination: &Engine<Line>,
    archive: Vec<u8>,
    password: Option<String>,
) -> milestones_contracts::BackupPreviewDto {
    let confirmation = destination
        .preview_backup(archive.clone(), password.clone())
        .await
        .expect("preview")
        .transfer_token
        .expect("foreign reservations");
    destination
        .transfer_backup(archive, password, confirmation)
        .await
        .expect("confirmed transfer")
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn device_archive_at_the_attachment_limit_restores_each_file(
    pool: DbPool,
) -> Result<(), BoxError> {
    let (_folder, storage) = crate::sealed::storage(&pool).await;
    let (router, user, admin) = raw_sessions_with_storage(pool, Some((storage, 4096))).await;
    let (source, _) = start(&line(&router, &user, false), &user).await;
    let (destination, _) = start(&line(&router, &admin, false), &admin).await;
    let goal = create(&source, "/api/v1/goals", json!({"title":"Files"})).await;
    let path = format!("/api/v1/goals/{goal}/attachments");
    for index in 0..MAX_BACKUP_ATTACHMENTS {
        put_photo(
            &source,
            &path,
            &format!("{index}.png"),
            &[u8::try_from(index)?],
        )
        .await;
    }
    let bytes = source
        .back_up(&FULL, None)
        .await
        .expect("backup at the limit");
    assert_eq!(
        transfer(&destination, bytes, None).await.attachments,
        u32::try_from(MAX_BACKUP_ATTACHMENTS)?
    );
    let list = ask(&destination, "GET", "/api/v1/goals", "", Value::Null).await;
    let imported = list["items"][0]["id"].as_str().expect("imported goal");
    assert_ne!(imported, goal);
    let mut actual = BTreeMap::new();
    let path = format!("/api/v1/goals/{imported}/attachments");
    for offset in (0..MAX_BACKUP_ATTACHMENTS).step_by(100) {
        let reply = ask(
            &destination,
            "GET",
            &format!("{path}?limit=100&offset={offset}"),
            "",
            Value::Null,
        )
        .await;
        for row in reply["items"].as_array().expect("attachments") {
            let item = row["id"].as_str().expect("file id");
            let file = destination
                .download(&format!("{path}/{item}"))
                .await
                .expect("file");
            assert!(actual.insert(file.file_name, file.bytes).is_none());
        }
    }
    let expected: BTreeMap<_, _> = (0..MAX_BACKUP_ATTACHMENTS)
        .map(|index| {
            (
                format!("{index}.png"),
                vec![u8::try_from(index).expect("one byte")],
            )
        })
        .collect();
    assert_eq!(actual, expected);
    Ok(())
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

async fn reject_invalid_graph(destination: &Engine<Line>, original: &[u8]) -> Result<(), BoxError> {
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
    assert_eq!(
        code(destination.preview_backup(dangling.clone(), None).await),
        "INVALID_BACKUP_DATA"
    );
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
        assert_eq!(
            code(destination.restore_backup(bytes, None, None).await),
            "INVALID_BACKUP_DATA"
        );
    }
    Ok(())
}

async fn reject_invalid_board_columns(
    destination: &Engine<Line>,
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
        assert_eq!(
            code(destination.restore_backup(bytes, None, None).await),
            "INVALID_BACKUP_DATA"
        );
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

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn encrypted_planning_ids_survive_import_attempts_by_other_accounts(
    pool: DbPool,
) -> Result<(), BoxError> {
    let (router, user, admin) = crate::resources::sessions(pool.clone()).await;
    let extra = register(&router, "second", None).await;
    let owner = Client {
        router: &router,
        token: data(&user, "token"),
    };
    let viewer = Client {
        router: &router,
        token: data(&admin, "token"),
    };
    let (source, _) = start(&line(&router, &user, false), &user).await;
    let project = crate::tasks::project(&owner).await;
    let (task, _) = create_item(
        &owner,
        &format!("{project}/tasks"),
        FIRST,
        json!({"title":"Preserved"}),
    )
    .await;
    join(&owner, &viewer, &project, "root", "viewer").await;
    assert_eq!(viewer.get(&task).await.status, StatusCode::OK);
    let member = format!("{project}/members/{}", account(&admin));
    assert_eq!(
        owner
            .write("DELETE", &member, None, Value::Null)
            .await
            .status,
        StatusCode::NO_CONTENT
    );
    let plain = source.back_up(&FULL, None).await.expect("device backup");
    let _slot = ENCRYPTION_FIXTURE.lock().await;
    for (session, bytes, password) in [
        (&admin, plain.clone(), None),
        (
            &extra,
            encrypted::fixture(&plain)?,
            Some(PASSPHRASE.to_owned()),
        ),
    ] {
        let (other, _) = start(&line(&router, session, false), session).await;
        let outside = Client {
            router: &router,
            token: data(session, "token"),
        };
        let before = outside.get("/api/v1/changes").await.body;
        assert_eq!(
            code(
                other
                    .restore_backup(bytes.clone(), password.clone(), None)
                    .await
            ),
            "RECORD_ID_RESERVED"
        );
        assert_eq!(outside.get("/api/v1/changes").await.body, before);
        assert_eq!(outside.get(&task).await.status, StatusCode::NOT_FOUND);
        assert_eq!(transfer(&other, bytes, password).await.tasks, 1);
        assert_eq!(outside.get(&task).await.status, StatusCode::NOT_FOUND);
        let listed = outside.get("/api/v1/projects").await;
        let copy = listed.body["items"][0]["id"]
            .as_str()
            .expect("imported project");
        assert_ne!(copy, project_id(&project));
        let work = outside.get(&format!("/api/v1/projects/{copy}/tasks")).await;
        assert_eq!(work.body["items"][0]["title"], "Preserved");
        assert!(!task.ends_with(work.body["items"][0]["id"].as_str().expect("new ID")));
    }
    assert_eq!(data(&owner.get(&task).await.body, "title"), "Preserved");
    join(&owner, &viewer, &project, "root", "viewer").await;
    assert_eq!(viewer.get(&task).await.status, StatusCode::OK);
    Ok(())
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn transfer_keeps_the_private_graph_and_its_staged_attachment(
    pool: DbPool,
) -> Result<(), BoxError> {
    let (_folder, storage) = crate::sealed::storage(&pool).await;
    let (router, user, admin) = sessions_with_storage(pool, Some((storage, 4096))).await;
    let source = Client {
        router: &router,
        token: data(&user, "token"),
    };
    let destination = Client {
        router: &router,
        token: data(&admin, "token"),
    };
    let (owner, _) = start(&line(&router, &user, false), &user).await;
    let (other, _) = start(&line(&router, &admin, false), &admin).await;
    let first = fixture(&source, &owner).await;
    let bytes = owner.back_up(&FULL, None).await.expect("complete archive");
    let backup = transfer(&other, bytes, None).await;
    assert_eq!(
        (backup.projects, backup.tasks, backup.attachments),
        (1, 1, 1)
    );
    let bytes = other
        .back_up(&FULL, None)
        .await
        .expect("transferred archive");
    let copied = crate::backups::replace::rows(&bytes)?;
    let path = restored_url(&copied);
    assert_ne!(path, first);
    assert!(owner.download(&path).await.is_err());
    assert!(other.download(&first).await.is_err());
    let saved = other.download(&path).await.expect("attachment");
    assert_eq!(
        (saved.file_name.as_str(), &saved.bytes[..]),
        ("photo.png", IMAGE)
    );
    visible_fields(&destination, &copied).await;
    visible_graph(&destination, &copied).await;
    assert_reexported_links(&copied);
    Ok(())
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn only_full_backups_restore_goal_files(pool: DbPool) -> Result<(), BoxError> {
    let (_folder, storage) = crate::sealed::storage(&pool).await;
    let (router, user, admin) = raw_sessions_with_storage(pool, Some((storage, 4096))).await;
    let (source, _) = start(&line(&router, &user, false), &user).await;
    let (destination, _) = start(&line(&router, &admin, false), &admin).await;
    let goal = create(&source, "/api/v1/goals", json!({"title":"Garden"})).await;
    let project = create(
        &source,
        "/api/v1/projects",
        json!({"title":"Beds", "goalId":goal}),
    )
    .await;
    put_photo(
        &source,
        &format!("/api/v1/goals/{goal}/attachments"),
        "goal.png",
        IMAGE,
    )
    .await;
    let selected = source
        .back_up(
            &BackupChoice {
                projects: Some([project.parse()?].into_iter().collect()),
                ..FULL
            },
            None,
        )
        .await
        .expect("selected archive");
    let summary = milestones_backup::preview(Cursor::new(&selected)).expect("selected summary");
    assert_eq!(
        (summary.projects, summary.goals, summary.attachments),
        (1, 1, 0)
    );
    assert_eq!(ZipArchive::new(Cursor::new(selected))?.len(), 2);

    let archive = source.back_up(&FULL, None).await.expect("complete archive");
    let (bytes, rows) = independent(&archive, |_| {})?;
    let file = &rows["attachments"][0];
    assert_eq!(file["goalId"], rows["goals"][0]["id"]);
    for key in ["projectId", "workId", "workKind"] {
        assert_eq!(file.get(key), Some(&Value::Null));
    }
    let restored = destination
        .restore_backup(bytes, None, None)
        .await
        .expect("goal file");
    assert_eq!(restored.attachments, 1);
    let path = format!(
        "/api/v1/goals/{}/attachments/{}",
        file["goalId"].as_str().unwrap(),
        file["id"].as_str().unwrap()
    );
    assert_eq!(
        destination.download(&path).await.expect("goal file").bytes,
        IMAGE
    );
    assert!(source.download(&path).await.is_err());
    Ok(())
}

/// The task is older than the project it is in now.
#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn a_moved_and_assigned_task_is_restored_with_its_history(
    pool: DbPool,
) -> Result<(), BoxError> {
    let (_folder, storage) = crate::sealed::storage(&pool).await;
    let (router, user, admin) = sessions_with_storage(pool, Some((storage, 4096))).await;
    let source = Client {
        router: &router,
        token: data(&user, "token"),
    };
    let (owner, _) = start(&line(&router, &user, false), &user).await;
    let (other, _) = start(&line(&router, &admin, false), &admin).await;
    let first = crate::tasks::project(&source).await;
    let tasks = format!("{first}/tasks");
    let (task, _) = create_item(&source, &tasks, FIRST, json!({"title":"Plant"})).await;
    owner
        .sync()
        .await
        .expect("the owner's device sees the new task");
    let photo = put_photo(&owner, &format!("{task}/attachments"), "bed.png", IMAGE).await;
    let people = json!({"accountIds":[user["data"]["user"]["id"]]});
    let reply = source
        .write(
            "PUT",
            &format!("{task}/assignees"),
            Some(FIRST),
            people.clone(),
        )
        .await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    assert_eq!(reply.body["data"]["assignees"], people["accountIds"]);
    let second = crate::tasks::project(&source).await;
    let target = json!({"projectId":project_id(&second)});
    let reply = source
        .write("POST", &format!("{task}/move"), Some(SECOND), target)
        .await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    assert_eq!(reply.body["data"]["projectId"], project_id(&second));
    assert_eq!(reply.body["data"]["assignees"], people["accountIds"]);

    owner
        .sync()
        .await
        .expect("the owner's device sees the move");
    let (_, task_id) = task.rsplit_once('/').expect("task path");
    let (_, photo_id) = photo.rsplit_once('/').expect("attachment path");
    let source_path = format!("{second}/tasks/{task_id}");
    let original = ask(
        &owner,
        "GET",
        &format!("{source_path}/activity"),
        "",
        Value::Null,
    )
    .await;
    let source_actor = me(&user).id.to_string();
    for event in original["items"].as_array().expect("source task history") {
        assert_eq!(event["actorUserId"], source_actor);
    }

    let archive = owner
        .back_up(&FULL, None)
        .await
        .expect("moved task archive");
    let (bytes, rows) = independent(&archive, |_| {})?;
    other
        .restore_backup(bytes, None, None)
        .await
        .expect("restored task");
    let moved = &rows["tasks"][0];
    let path = format!(
        "/api/v1/projects/{}/tasks/{}",
        moved["projectId"].as_str().unwrap(),
        moved["id"].as_str().unwrap()
    );
    let activity = ask(&other, "GET", &format!("{path}/activity"), "", Value::Null).await;
    let restored_actor = me(&admin).id.to_string();
    let events = activity["items"].as_array().expect("restored task history");
    assert_eq!(
        events.len(),
        original["items"]
            .as_array()
            .expect("source task history")
            .len()
    );
    for event in events {
        assert_eq!(event["actorUserId"], restored_actor);
    }
    let changed = |index: usize| &activity["items"][index]["changedFields"];
    assert_eq!(
        [changed(1), changed(2)],
        [&json!(["assignees"]), &json!(["projectId"])]
    );
    let restored = ask(&other, "GET", &path, "", Value::Null).await;
    assert_eq!(restored["data"]["assignees"], json!([]));
    let file = rows["attachments"][0]["id"].as_str().unwrap();
    let copied_file = format!("{path}/attachments/{file}");
    assert_eq!(
        other
            .download(&copied_file)
            .await
            .expect("moved file")
            .bytes,
        IMAGE
    );
    assert_eq!(code(owner.download(&copied_file).await), "ENTITY_NOT_FOUND");
    let source_file = format!("{source_path}/attachments/{photo_id}");
    assert_eq!(code(other.download(&source_file).await), "ENTITY_NOT_FOUND");
    Ok(())
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn merge_preserves_records_relations_history_and_search(
    pool: DbPool,
) -> Result<(), BoxError> {
    let (_folder, storage) = crate::sealed::storage(&pool).await;
    let (router, user, admin) = sessions_with_storage(pool.clone(), Some((storage, 4096))).await;
    let source = Client {
        router: &router,
        token: data(&user, "token"),
    };
    let destination = Client {
        router: &router,
        token: data(&admin, "token"),
    };
    let (owner, _) = start(&line(&router, &user, false), &user).await;
    let (other, _) = start(&line(&router, &admin, false), &admin).await;
    let original_path = fixture(&source, &owner).await;
    let project = original_path.split_once("/tasks/").expect("project path").0;
    let views = source.get(&format!("{project}/views")).await;
    let table = views.body["items"]
        .as_array()
        .expect("views")
        .iter()
        .find(|view| view["layout"] == "table")
        .expect("Table");
    let table_id = table["id"].as_str().expect("Table ID");
    let widths = json!({"title":288, "priority":120});
    let saved = source
        .write(
            "PATCH",
            &format!("{project}/views/{table_id}"),
            Some(FIRST),
            json!({"tableColumnWidths":widths}),
        )
        .await;
    assert_eq!(saved.status, StatusCode::OK, "{}", saved.body);
    let original = owner.back_up(&FULL, None).await.expect("device backup");
    let before = destination.get("/api/v1/changes").await.body;
    reject_invalid_graph(&other, &original).await?;
    reject_invalid_board_columns(&other, &original).await?;
    assert_eq!(destination.get("/api/v1/changes").await.body, before);
    let audit = destination
        .get(&format!(
            "{}?eventType=backup.restore",
            crate::backups::AUDIT
        ))
        .await;
    assert_eq!(audit.status, StatusCode::OK);
    assert_eq!(audit.body["total"], 0);
    let (bytes, expected) = independent(&original, |_| {})?;
    let preview = other
        .preview_backup(bytes.clone(), None)
        .await
        .expect("preview");
    assert_eq!(
        (preview.projects, preview.tasks, preview.attachments),
        (1, 1, 1)
    );
    assert_eq!(destination.get("/api/v1/changes").await.body, before);
    let restored = other
        .restore_backup(bytes.clone(), None, None)
        .await
        .expect("merged graphs");
    assert_eq!(restored.attachments, 1);
    assert_ne!(destination.get("/api/v1/changes").await.body, before);
    assert_eq!(
        code(other.restore_backup(bytes, None, None).await),
        "BACKUP_CONFLICT"
    );
    let path = restored_url(&expected);
    assert_eq!(
        other.download(&path).await.expect("restored file").bytes,
        IMAGE
    );
    assert!(owner.download(&path).await.is_err());
    visible_fields(&destination, &expected).await;
    visible_graph(&destination, &expected).await;
    deleted_history(&destination, &source, me(&admin).id, &expected).await;
    let archive = other.back_up(&FULL, None).await.expect("re-export");
    let copied = crate::backups::replace::rows(&archive)?;
    assert_reexported_board(&copied);
    assert_reexported_roadmap(&copied);
    assert_reexported_links(&copied);
    assert!(
        copied["views"]
            .as_array()
            .expect("views")
            .iter()
            .any(|view| view["tableColumnWidths"] == widths)
    );
    let events: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM security_audit WHERE event_type='backup.restore' AND outcome='succeeded' AND actor_id=$1"
    ).bind(me(&admin).id).fetch_one(&pool).await?;
    assert_eq!(events, 1);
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
    assert_eq!(edits.len(), 4);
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
    let (_folder, storage) = crate::sealed::storage(&pool).await;
    let (router, user, admin) =
        raw_sessions_with_storage(pool.clone(), Some((storage.clone(), 4096))).await;
    let (owner, _) = start(&line(&router, &user, false), &user).await;
    let (other, _) = start(&line(&router, &admin, false), &admin).await;
    let goal = create(&owner, "/api/v1/goals", json!({"title":"Files"})).await;
    let collection = format!("/api/v1/goals/{goal}/attachments");
    let path = put_photo(&owner, &collection, "photo.png", b"old").await;
    let alternate = put_photo(&owner, &collection, "other.png", b"new").await;
    let id: Uuid = project_id(&path).parse()?;
    let alternate_id: Uuid = project_id(&alternate).parse()?;
    let mut tx = pool.begin().await?;
    sqlx::query(
        "UPDATE sealed_records SET file_id=(SELECT file_id FROM sealed_records WHERE id=$2)
         WHERE id=$1 AND kind='attachment'",
    )
    .bind(id)
    .bind(alternate_id)
    .execute(&mut *tx)
    .await?;
    storage.reconcile().await?;
    assert_eq!(
        owner.download(&path).await.expect("committed file").bytes,
        b"old"
    );
    assert!(other.download(&path).await.is_err());
    let archive = owner
        .back_up(&FULL, None)
        .await
        .expect("snapshot of committed files");
    let mut zip = ZipArchive::new(Cursor::new(archive))?;
    let mut exported = Vec::new();
    std::io::Read::read_to_end(
        &mut zip.by_name(&format!("attachments/{id}.png"))?,
        &mut exported,
    )?;
    assert_eq!(exported, b"old");
    tx.rollback().await?;
    assert_eq!(
        owner.download(&path).await.expect("rolled-back file").bytes,
        b"old"
    );

    ask(&owner, "DELETE", &path, "1", Value::Null).await;
    storage.reconcile().await?;
    assert!(owner.download(&path).await.is_err());
    assert_eq!(
        owner
            .download(&alternate)
            .await
            .expect("committed other file")
            .bytes,
        b"new"
    );
    let archive = owner
        .back_up(&FULL, None)
        .await
        .expect("archive after deletion");
    let rows = crate::backups::replace::rows(&archive)?;
    assert_eq!(
        rows["attachments"]
            .as_array()
            .expect("remaining file")
            .len(),
        1
    );
    assert_eq!(rows["attachments"][0]["id"], alternate_id.to_string());
    Ok(())
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn uploads_and_both_merge_formats_share_the_live_owner_quota(
    pool: DbPool,
) -> Result<(), BoxError> {
    let (_folder, storage) = crate::sealed::storage(&pool).await;
    let config = milestones_api::AppConfig {
        attachment_owner_max_bytes: Some(rsauth::vault::sealed_size(80)),
        ..crate::config()
    };
    let (router, _, admin) =
        raw_sessions_with_config(pool.clone(), Some((storage.clone(), 4096)), config).await;
    let (owner, _) = start(&line(&router, &admin, false), &admin).await;
    let goal = create(&owner, "/api/v1/goals", json!({"title":"Garden"})).await;
    let collection = format!("/api/v1/goals/{goal}/attachments");
    let bytes = [b'x'; 80];
    let original = put_photo(&owner, &collection, "photo.png", &bytes).await;
    let rejected = owner
        .upload(&collection, "extra.png", "image/png", &bytes)
        .await;
    assert_eq!(rejected.status, StatusCode::UNPROCESSABLE_ENTITY.as_u16());
    assert_eq!(rejected.code(), Some("ATTACHMENT_QUOTA_EXCEEDED"));
    let archive = owner.back_up(&FULL, None).await.expect("file archive");
    let (zip, rows) = independent(&archive, |_| {})?;
    let file = &rows["attachments"][0];
    let path = format!(
        "/api/v1/goals/{}/attachments/{}",
        file["goalId"].as_str().unwrap(),
        file["id"].as_str().unwrap()
    );
    let _slot = ENCRYPTION_FIXTURE.lock().await;
    let protected = encrypted::fixture(&zip)?;
    let sequence = || {
        sqlx::query_scalar::<_, i64>("SELECT seq FROM sealed_spaces WHERE id=$1")
            .bind(me(&admin).id)
            .fetch_one(&pool)
    };
    let before = sequence().await?;
    for (archive, password) in [
        (zip, None),
        (protected.clone(), Some(PASSPHRASE.to_owned())),
    ] {
        assert_eq!(
            code(owner.restore_backup(archive, password, None).await),
            "ATTACHMENT_QUOTA_EXCEEDED"
        );
    }
    assert_eq!(sequence().await?, before);
    assert!(owner.download(&path).await.is_err());
    let existing = owner
        .download(&original)
        .await
        .expect("original was not affected");
    assert_eq!(existing.bytes, bytes);
    ask(&owner, "DELETE", &original, "1", Value::Null).await;
    owner
        .restore_backup(protected, Some(PASSPHRASE.to_owned()), None)
        .await
        .expect("space reclaimed");
    assert_eq!(
        owner.download(&path).await.expect("imported file").bytes,
        bytes
    );
    storage.reconcile().await?;
    Ok(())
}
