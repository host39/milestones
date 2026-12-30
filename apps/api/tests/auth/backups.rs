#[path = "backups/device.rs"]
mod device;
#[path = "backups/encrypted.rs"]
mod encrypted;
#[path = "backups/held.rs"]
mod held;
#[path = "backups/limits.rs"]
mod limits;
#[path = "backups/merge.rs"]
mod merge;
#[path = "backups/replace.rs"]
mod replace;

use std::io::{Cursor, Read};

use age::scrypt::Identity;
use age::secrecy::SecretString;
use axum::Router;
use axum::body::Body;
use axum::http::StatusCode;
use axum::http::header::{ETAG, LOCATION};
use milestones_api::LocalAttachments;
use milestones_client::{BackupChoice, Engine};
use milestones_contracts::BackupPreviewDto;
use milestones_core::{BoxError, LinkApp, MAX_BACKUP_ATTACHMENTS};
use milestones_database::{DbPool, operations::migrate};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::sync::Mutex;
use uuid::Uuid;
use zip::ZipArchive;

use crate::encrypted::{Line, create, line, start};
use crate::resources::{Client, FIRST, raw_sessions_with_storage, sessions_with_storage};
use crate::tasks::{FOURTH, SECOND, THIRD, create_item, project};
use crate::{PASSWORD, data, request, send, unauthorized};

const PATH: &str = "/api/v1/backups";
const AUDIT: &str = "/api/v1/admin/audit";
const IMAGE: &[u8] = b"raw\0image\xff";

// Separate test routers share one process-wide encryption slot. Lock once per
// fixture so password operations in independent tests stay serialized.
static ENCRYPTION_FIXTURE: Mutex<()> = Mutex::const_new(());

pub async fn anonymous(router: &Router, openapi: &Value) {
    assert_eq!(
        openapi["paths"][AUDIT]["get"]["security"],
        json!([{"bearerAuth":[]}])
    );
    unauthorized(&crate::read(router, AUDIT, None).await);
    for (method, suffix) in [
        ("post", ""),
        ("get", "/current"),
        ("post", "/preview"),
        ("post", "/merge"),
        ("post", "/preview/encrypted"),
        ("post", "/merge/encrypted"),
        ("post", "/replace"),
        ("post", "/replace/encrypted"),
        ("get", "/{backupId}"),
        ("get", "/{backupId}/download"),
        ("post", "/{backupId}/download"),
    ] {
        let path = format!("{PATH}{suffix}");
        assert!(openapi["paths"][&path][method].is_null(), "{method} {path}");
        let path = path.replace("{backupId}", &Uuid::now_v7().to_string());
        let req = request(&method.to_uppercase(), &path)
            .body(Body::empty())
            .expect("request");
        assert_eq!(send(router, req).await.status, StatusCode::NOT_FOUND);
    }
}

async fn team_options(client: &Client<'_>, parent: &str, revision: &str) -> (String, String) {
    let (path, field) = create_item(
        client,
        &format!("{parent}/fields"),
        revision,
        json!({"title":"Team","type":"singleSelect"}),
    )
    .await;
    let options = client
        .write(
            "PUT",
            &format!("{path}/options"),
            Some(FIRST),
            json!({
                "options":[
                    {"name":"Red","color":[255,0,0],"description":""},
                    {"name":"Blue","color":[0,0,255],"description":"Support"}
                ]
            }),
        )
        .await;
    assert_eq!(options.status, StatusCode::OK);
    let selected = options.body["data"]["options"][1]["id"]
        .as_str()
        .expect("option ID");
    (data(&field, "id").to_owned(), selected.to_owned())
}

async fn sprints(client: &Client<'_>, parent: &str, revision: &str) -> (String, String) {
    let (path, field) = create_item(
        client,
        &format!("{parent}/fields"),
        revision,
        json!({"title":"Sprint","type":"iteration"}),
    )
    .await;
    let cycles = client
        .write(
            "POST",
            &format!("{path}/iterations"),
            Some(FIRST),
            json!({
                "firstDate":"2024-02-28","durationDays":2,"count":2,"breakDays":1
            }),
        )
        .await;
    assert_eq!(cycles.status, StatusCode::CREATED);
    let selected = cycles.body["data"]["iterations"][0]["id"]
        .as_str()
        .expect("iteration ID");
    let renamed = client
        .write(
            "PUT",
            &format!("{path}/iterations/{selected}"),
            Some(SECOND),
            json!({"name":"Seed sprint","durationDays":2}),
        )
        .await;
    assert_eq!(renamed.status, StatusCode::OK);
    (data(&field, "id").to_owned(), selected.to_owned())
}

async fn fixture(owner: &Client<'_>, device: &Engine<Line>) {
    let parent = project(owner).await;
    let (task, _) = create_item(
        owner,
        &format!("{parent}/tasks"),
        FIRST,
        json!({"title":"Seedlings"}),
    )
    .await;
    let (_, field) = create_item(
        owner,
        &format!("{parent}/fields"),
        SECOND,
        json!({"title":"Cost","type":"number"}),
    )
    .await;
    let path = format!("{task}/fields/{}", data(&field, "id"));
    let saved = owner
        .write_value(
            "PUT",
            &path,
            FIRST,
            "1",
            json!({"type":"number","value":2.5}),
        )
        .await;
    assert_eq!(saved.status, StatusCode::OK);
    let (field_id, option_id) = team_options(owner, &parent, THIRD).await;
    let selected = owner
        .write_value(
            "PUT",
            &format!("{task}/fields/{field_id}"),
            SECOND,
            "2",
            json!({"type":"singleSelect","value":option_id}),
        )
        .await;
    assert_eq!(selected.status, StatusCode::OK);
    let (field_id, iteration_id) = sprints(owner, &parent, FOURTH).await;
    let assigned = owner
        .write_value(
            "PUT",
            &format!("{task}/fields/{field_id}"),
            THIRD,
            "3",
            json!({"type":"iteration","value":iteration_id}),
        )
        .await;
    assert_eq!(assigned.status, StatusCode::OK);
    device
        .sync()
        .await
        .expect("the archive device sees the task before uploading its attachment");
    put_photo(device, &format!("{task}/attachments"), "photo.png", IMAGE).await;
}

fn inspect_fields(data: &Value) {
    let lookup = |collection: &str, kind: &str| {
        data[collection]
            .as_array()
            .expect("collection")
            .iter()
            .find(|item| item["fieldType"] == kind)
            .expect("field type")
    };
    assert_eq!(lookup("fields", "number")["title"], "Cost");
    let cost = lookup("fieldValues", "number");
    assert_eq!(cost["numberValue"], 2.5);
    assert_eq!(cost.get("optionId"), Some(&Value::Null));
    assert_eq!(cost.get("iterationId"), Some(&Value::Null));
    let sprint = lookup("fields", "iteration");
    let assignment = lookup("fieldValues", "iteration");
    assert!(assignment["iterationId"].is_string());
    assert_eq!(assignment.get("optionId"), Some(&Value::Null));
    assert_eq!(assignment["fieldId"], sprint["id"]);
    assert_eq!(
        data["fieldIterations"][0],
        json!({
            "id":assignment["iterationId"],"projectId":sprint["projectId"],"fieldId":sprint["id"],
            "fieldType":"iteration","ordinal":1,"firstDate":"2024-02-28","lastDate":"2024-02-29","durationDays":2,"name":"Seed sprint"
        })
    );
    assert_eq!(data["fieldIterations"][1]["firstDate"], "2024-03-02");
    assert!(data["fieldIterations"][1]["name"].is_null());
    let team = lookup("fields", "single_select");
    let selected = lookup("fieldValues", "single_select");
    assert_eq!(selected["taskId"], data["tasks"][0]["id"]);
    assert_eq!(selected["fieldId"], team["id"]);
    let options = &data["fieldOptions"];
    assert_eq!(options[0]["name"], "Red");
    assert!(selected["optionId"].is_string());
    assert_eq!(
        options[1],
        json!({
            "id":selected["optionId"], "projectId":team["projectId"], "fieldId":team["id"],
            "fieldType":"single_select", "sortOrder":1, "name":"Blue", "color":255, "description":"Support"
        })
    );
}

fn inspect(bytes: &[u8], token: &str) -> Result<(), BoxError> {
    let preview = milestones_backup::preview(Cursor::new(bytes)).expect("valid export");
    assert_eq!(
        (preview.projects, preview.tasks, preview.attachments),
        (1, 1, 1)
    );
    let mut zip = ZipArchive::new(Cursor::new(bytes))?;
    assert_eq!(zip.len(), 3);
    let manifest: Value = serde_json::from_reader(zip.by_name("manifest.json")?)?;
    assert_eq!(manifest["format"], "milestones-backup");
    assert_eq!(manifest["version"], 1);
    assert_eq!(manifest["includeAttachments"], true);
    assert_eq!(manifest.get("projects"), Some(&Value::Null));
    assert_eq!(manifest["counts"]["projects"], 1);
    assert_eq!(manifest["counts"]["tombstones"], 1);
    assert_eq!(manifest["counts"]["fieldOptions"], 2);
    assert_eq!(manifest["counts"]["fieldValues"], 3);
    assert_eq!(manifest["counts"]["fieldIterations"], 2);
    let mut text = String::new();
    zip.by_name("data.json")?.read_to_string(&mut text)?;
    assert!(text.starts_with("{\n  \""));
    for secret in [
        token,
        PASSWORD,
        "other-private-title",
        "private-removed-goal",
        "security_audit",
        "peerAddress",
        "ownerId",
        "scheduled_jobs",
        "attachment_storage",
        "ai_providers",
        "sealed_key",
        "sealedKey",
        crate::providers::MODEL,
        crate::providers::SECRET,
    ] {
        assert!(!text.contains(secret));
        assert!(!manifest.to_string().contains(secret));
    }
    assert_eq!(
        manifest["data"]["sha256"],
        hex::encode(Sha256::digest(text.as_bytes()))
    );
    assert_eq!(manifest["data"]["size"], text.len());
    let data: Value = serde_json::from_str(&text)?;
    assert_eq!(data["tasks"][0]["title"], "Seedlings");
    assert_eq!(data["tombstones"][0]["kind"], "goal");
    inspect_fields(&data);
    assert!(
        data["activity"]
            .as_array()
            .expect("activity")
            .iter()
            .any(|item| item["customFields"] == true)
    );
    let photo = &data["attachments"][0];
    let path = format!("attachments/{}.png", photo["id"].as_str().expect("id"));
    assert_eq!(manifest["attachments"][0]["path"], path);
    assert_eq!(photo["sha256"], hex::encode(Sha256::digest(IMAGE)));
    let mut image = Vec::new();
    zip.by_name(&path)?.read_to_end(&mut image)?;
    assert_eq!(image, IMAGE);
    Ok(())
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn owner_downloads_complete_archive(pool: DbPool) -> Result<(), BoxError> {
    let (_folder, storage) = crate::sealed::storage(&pool).await;
    let (router, user, admin) = sessions_with_storage(pool, Some((storage, 1024))).await;
    let owner = Client {
        router: &router,
        token: data(&user, "token"),
    };
    let other = Client {
        router: &router,
        token: data(&admin, "token"),
    };
    let (device, _) = start(&line(&router, &user, false), &user).await;
    fixture(&owner, &device).await;
    let removed = owner
        .write(
            "POST",
            "/api/v1/goals",
            None,
            json!({"title":"private-removed-goal"}),
        )
        .await;
    assert_eq!(removed.status, StatusCode::CREATED);
    let deleted = owner
        .write(
            "DELETE",
            removed.headers[LOCATION].to_str()?,
            Some(FIRST),
            Value::Null,
        )
        .await;
    assert_eq!(deleted.status, StatusCode::NO_CONTENT);
    let private = other
        .write(
            "POST",
            "/api/v1/projects",
            None,
            json!({"title":"other-private-title"}),
        )
        .await;
    assert_eq!(private.status, StatusCode::CREATED);
    team_options(&other, private.headers[LOCATION].to_str()?, FIRST).await;
    sprints(&other, private.headers[LOCATION].to_str()?, SECOND).await;

    let plain = device.back_up(&FULL, None).await.expect("device backup");
    inspect(&plain, owner.token)?;
    let _slot = ENCRYPTION_FIXTURE.lock().await;
    let protected = device
        .back_up(&FULL, Some(PASSPHRASE.to_owned()))
        .await
        .expect("encrypted backup");
    inspect(&decrypt(&protected)?, owner.token)?;
    encrypted::verify_password_input(&device, &plain, &protected).await?;
    assert_eq!(
        other.write("POST", PATH, None, json!({})).await.status,
        StatusCode::NOT_FOUND
    );
    let audit = other
        .get(&format!("{AUDIT}?eventType=backup.restore"))
        .await;
    assert_eq!(audit.status, StatusCode::OK);
    assert_eq!(audit.body["total"], 0);
    assert_eq!(owner.get(AUDIT).await.status, StatusCode::FORBIDDEN);
    Ok(())
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn exceeding_the_attachment_limit_reports_why_without_retrying(
    pool: DbPool,
) -> Result<(), BoxError> {
    let (_folder, storage) = crate::sealed::storage(&pool).await;
    let (router, user, _) = raw_sessions_with_storage(pool, Some((storage, 4096))).await;
    let (owner, _) = start(&line(&router, &user, false), &user).await;
    let goal = create(&owner, "/api/v1/goals", json!({"title":"Many files"})).await;
    let path = format!("/api/v1/goals/{goal}/attachments");
    for index in 0..=MAX_BACKUP_ATTACHMENTS {
        let reply = owner
            .upload(&path, &format!("{index}.png"), "image/png", b"x")
            .await;
        assert_eq!(reply.status, StatusCode::CREATED.as_u16());
    }
    let failure = owner
        .back_up(&FULL, None)
        .await
        .expect_err("attachment limit");
    assert_eq!(failure.code(), "BACKUP_ATTACHMENT_LIMIT");
    let bytes = owner
        .back_up(
            &BackupChoice {
                include_attachments: false,
                ..FULL
            },
            None,
        )
        .await
        .expect("export without attachments");
    assert_eq!(
        milestones_backup::preview(Cursor::new(bytes))
            .expect("archive summary")
            .attachments,
        0
    );
    Ok(())
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn one_database_rejects_a_second_writable_root(pool: DbPool) -> Result<(), BoxError> {
    migrate::prepare(&pool, true).await?;
    let root = std::env::temp_dir().join(Uuid::now_v7().to_string());
    let other = std::env::temp_dir().join(Uuid::now_v7().to_string());
    let original = LocalAttachments::open(&root, pool.clone()).await?;
    assert!(LocalAttachments::open(&other, pool.clone()).await.is_err());
    drop(original);
    assert!(LocalAttachments::open(&other, pool.clone()).await.is_err());
    drop(LocalAttachments::open(&root, pool).await?);
    tokio::fs::remove_dir_all(root).await?;
    tokio::fs::remove_dir_all(other).await?;
    Ok(())
}

fn project_id(path: &str) -> &str {
    path.rsplit('/').next().expect("project ID")
}

async fn app_link(owner: &Client<'_>, path: &str, app: LinkApp, remote: &str) {
    let current = owner.get(path).await;
    assert_eq!(current.status, StatusCode::OK);
    let revision = current.headers[ETAG].to_str().expect("work revision");
    let changed = owner
        .write(
            "POST",
            &format!("{path}/links"),
            Some(revision),
            json!({
                "app":app.as_str(), "server":"https://peer.example/suite", "id":remote
            }),
        )
        .await;
    assert!(changed.status.is_success(), "{}", changed.body);
}

async fn group_selected_board(owner: &Client<'_>, project: &str) {
    let page = owner.get(&format!("{project}/views")).await;
    let board = page.body["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|view| view["layout"] == "board")
        .unwrap();
    let path = format!("{project}/views/{}", board["id"].as_str().unwrap());
    let saved = owner
        .write(
            "PATCH",
            &path,
            Some(FIRST),
            json!({"boardSwimlane":"priority"}),
        )
        .await;
    assert_eq!(saved.status, StatusCode::OK);
}

async fn scoped_fixture(
    owner: &Client<'_>,
    device: &Engine<Line>,
    first: &str,
    second: &str,
    excluded: &str,
) {
    let (task, _) = create_item(
        owner,
        &format!("{first}/tasks"),
        FIRST,
        json!({"title":"Selected"}),
    )
    .await;
    device
        .sync()
        .await
        .expect("the archive device sees the selected task before uploading its attachment");
    put_photo(device, &format!("{task}/attachments"), "photo.png", IMAGE).await;
    let (removed, _) = create_item(
        owner,
        &format!("{second}/tasks"),
        FIRST,
        json!({"title":"removed-selected-task"}),
    )
    .await;
    assert_eq!(
        owner
            .write("DELETE", &removed, Some(FIRST), Value::Null)
            .await
            .status,
        StatusCode::NO_CONTENT
    );
    let shared = crate::labels::create(owner, None).await;
    let link = owner
        .write(
            "POST",
            &format!("{task}/label-assignments"),
            None,
            json!({"labelId":shared["id"]}),
        )
        .await;
    assert_eq!(link.status, StatusCode::CREATED);
    let unused = owner
        .write(
            "POST",
            "/api/v1/labels",
            None,
            json!({"name":"Unused","color":[1,2,3]}),
        )
        .await;
    assert_eq!(unused.status, StatusCode::CREATED);
    let (excluded_task, _) = create_item(
        owner,
        &format!("{excluded}/tasks"),
        FIRST,
        json!({"title":"excluded-task"}),
    )
    .await;
    app_link(owner, &task, LinkApp::Taskies, "selected-link").await;
    app_link(
        owner,
        &excluded_task,
        LinkApp::Habits,
        "private-other-project",
    )
    .await;
    for target in [second, excluded] {
        let link = owner
            .write(
                "POST",
                "/api/v1/dependencies",
                None,
                json!({
                    "blocker":{"kind":"project","projectId":project_id(first)},
                    "blocked":{"kind":"project","projectId":project_id(target)}
                }),
            )
            .await;
        assert_eq!(link.status, StatusCode::CREATED);
    }
}

fn inspect_selection(
    bytes: &[u8],
    selected: &[&str; 2],
    goal: &str,
    excluded: &[&str],
) -> Result<(), BoxError> {
    let preview = milestones_backup::preview(Cursor::new(bytes)).expect("valid project selection");
    assert_eq!(
        (
            preview.projects,
            preview.goals,
            preview.tasks,
            preview.attachments
        ),
        (2, 1, 1, 0)
    );
    let mut zip = ZipArchive::new(Cursor::new(bytes))?;
    assert_eq!(zip.len(), 2);
    let manifest: Value = serde_json::from_reader(zip.by_name("manifest.json")?)?;
    assert_eq!(manifest["projects"], json!(selected));
    assert_eq!(manifest["includeAttachments"], false);
    assert_eq!(manifest["attachments"], json!([]));
    let rows: Value = serde_json::from_reader(zip.by_name("data.json")?)?;
    assert_eq!(rows["attachments"], json!([]));
    assert_eq!(rows["tombstones"], json!([]));
    assert!(
        rows["activity"]
            .as_array()
            .unwrap()
            .iter()
            .all(|e| e["deleted"] == false)
    );
    assert_eq!(rows["goals"][0]["id"], goal);
    assert_eq!(rows["labels"][0]["name"], "Review");
    assert_eq!(
        rows["labelAssignments"][0]["labelId"],
        rows["labels"][0]["id"]
    );
    assert_eq!(rows["dependencies"].as_array().unwrap().len(), 1);
    assert_selected_task(&rows);
    let text = rows.to_string();
    for &private in excluded {
        assert!(!text.contains(private));
        assert!(!manifest.to_string().contains(private));
    }
    Ok(())
}

fn assert_selected_task(rows: &Value) {
    assert_eq!(rows["tasks"][0]["title"], "Selected");
    let board = rows["views"]
        .as_array()
        .unwrap()
        .iter()
        .find(|view| {
            view["layout"] == "board" && view["projectId"] == rows["tasks"][0]["projectId"]
        })
        .expect("selected Board");
    assert_eq!(board["boardSwimlane"], "priority");
    assert_eq!(rows["workLinks"].as_array().unwrap().len(), 1);
    assert_eq!(rows["workLinks"][0]["remoteId"], "selected-link");
    assert_eq!(rows["workLinks"][0]["workId"], rows["tasks"][0]["id"]);
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn selected_archive_excludes_other_projects_and_attachment_data(
    pool: DbPool,
) -> Result<(), BoxError> {
    let (_folder, storage) = crate::sealed::storage(&pool).await;
    let (router, user, admin) = sessions_with_storage(pool, Some((storage, 1024))).await;
    let owner = Client {
        router: &router,
        token: data(&user, "token"),
    };
    let other = Client {
        router: &router,
        token: data(&admin, "token"),
    };
    let (device, _) = start(&line(&router, &user, false), &user).await;
    let goal = crate::projects::goal(&owner).await;
    let first = crate::projects::create(&owner, &goal).await;
    let second = project(&owner).await;
    let excluded = project(&owner).await;
    let foreign = project(&other).await;
    scoped_fixture(&owner, &device, &first, &second, &excluded).await;
    group_selected_board(&owner, &first).await;
    let mut selected = [project_id(&first), project_id(&second)];
    selected.sort_unstable();
    let choice = BackupChoice {
        projects: Some(selected.map(|id| id.parse().unwrap()).into_iter().collect()),
        include_attachments: false,
    };
    let bytes = device
        .back_up(&choice, None)
        .await
        .expect("project selection");
    inspect_selection(
        &bytes,
        &selected,
        &goal,
        &[
            project_id(&excluded),
            project_id(&foreign),
            "Unused",
            "excluded-task",
            "private-other-project",
            "photo.png",
        ],
    )?;

    for path in [&foreign, &first] {
        if path == &first {
            let item = owner.get(&first).await;
            let tag = item.headers[ETAG].to_str()?;
            assert_eq!(
                owner
                    .write("DELETE", &first, Some(tag), Value::Null)
                    .await
                    .status,
                StatusCode::NO_CONTENT
            );
        }
        let choice = BackupChoice {
            projects: Some([project_id(path).parse()?].into_iter().collect()),
            include_attachments: false,
        };
        assert!(device.back_up(&choice, None).await.is_err());
    }
    Ok(())
}

const PASSPHRASE: &str = "  test-only garden 🌱  ";
const FULL: BackupChoice = BackupChoice {
    projects: None,
    include_attachments: true,
};

pub async fn preview_after(device: &Engine<Line>, mutation: &str) -> BackupPreviewDto {
    let bytes = device
        .back_up(&FULL, None)
        .await
        .unwrap_or_else(|fault| panic!("export after {mutation}: {}", fault.code()));
    let preview = device
        .preview_backup(bytes, None)
        .await
        .unwrap_or_else(|fault| panic!("preview after {mutation}: {}", fault.code()));
    assert!(preview.omissions.is_none(), "omissions after {mutation}");
    assert!(
        preview.replacement_token.is_some(),
        "full preview after {mutation}"
    );
    preview
}

async fn put_photo(device: &Engine<Line>, path: &str, name: &str, bytes: &[u8]) -> String {
    let photo = device.upload(path, name, "image/png", bytes).await;
    assert_eq!(
        photo.status,
        StatusCode::CREATED.as_u16(),
        "{:?}",
        photo.code()
    );
    let saved: Value = serde_json::from_slice(&photo.body).expect("uploaded attachment");
    format!("{path}/{}", data(&saved, "id"))
}

/// Seed the deterministic project paths used by the malformed-request cases through an actual
/// device archive, so each path goes through authorization with a real encrypted record.
pub async fn seed_validation_projects(router: &Router, source: &Value, destination: &Value) {
    let (owner, _) = start(&line(router, source, false), source).await;
    let (target, _) = start(&line(router, destination, false), destination).await;
    for _ in 0..3 {
        create(&owner, "/api/v1/projects", json!({"title":"Beds"})).await;
    }
    let archive = owner.back_up(&FULL, None).await.expect("seed archive");
    let (archive, _) = merge::independent(&archive, |rows| {
        let ids = rows["projects"]
            .as_array()
            .expect("projects")
            .iter()
            .map(|row| row["id"].as_str().expect("project ID").to_owned())
            .collect::<Vec<_>>();
        let object = rows.as_object_mut().expect("archive rows");
        for (index, id) in ids.into_iter().enumerate() {
            let seeded = json!(format!("018d0000-0000-7000-8000-00000000000{}", index + 1));
            for collection in object.values_mut() {
                for row in collection.as_array_mut().expect("rows") {
                    for value in row.as_object_mut().expect("row").values_mut() {
                        if value.as_str() == Some(id.as_str()) {
                            *value = seeded.clone();
                        }
                    }
                }
            }
        }
    })
    .expect("fixed fixture archive");
    target
        .restore_backup(archive, None, None)
        .await
        .expect("seed projects");
}

pub async fn disabled(router: &Router, token: &str) {
    let path = format!("{PATH}/{}/download", Uuid::now_v7());
    let client = Client { router, token };
    let reply = client
        .write("POST", &path, None, json!({"password":PASSPHRASE}))
        .await;
    assert_eq!(reply.status, StatusCode::NOT_FOUND);
}

fn decrypt(bytes: &[u8]) -> Result<Vec<u8>, BoxError> {
    assert!(bytes.starts_with(b"age-encryption.org/v1\n"));
    let decryptor = age::Decryptor::new(bytes)?;
    assert!(decryptor.is_scrypt());
    let mut identity = Identity::new(SecretString::from(PASSPHRASE.to_owned()));
    identity.set_max_work_factor(18);
    let mut reader = decryptor.decrypt(std::iter::once(&identity as &dyn age::Identity))?;
    let mut plain = Vec::new();
    reader.read_to_end(&mut plain)?;
    Ok(plain)
}
