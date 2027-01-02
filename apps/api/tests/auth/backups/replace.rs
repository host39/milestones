use std::collections::BTreeSet;
use std::io::Cursor;
use std::sync::Arc;

use axum::http::StatusCode;
use milestones_client::{BackupChoice, Call, Engine, Payload};
use milestones_core::BoxError;
use milestones_database::DbPool;
use rsauth::ports::{RandomTokens, TokenIssuer};
use serde_json::{Value, json};
use uuid::Uuid;
use zip::ZipArchive;

use crate::backups::{ENCRYPTION_FIXTURE, IMAGE, PASSPHRASE, encrypted};
use crate::encrypted::{Line, ask, code, create, line, me, start};
use crate::resources::{Client, FIRST, raw_sessions_with_storage};
use crate::sealed::{DeviceFixture, Fixture};
use crate::tasks::SECOND;
use crate::{app_with_storage, config, data, mcp, register};

pub(super) fn rows(bytes: &[u8]) -> Result<Value, BoxError> {
    let mut archive = ZipArchive::new(Cursor::new(bytes))?;
    Ok(serde_json::from_reader(archive.by_name("data.json")?)?)
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn api_and_mcp_text_limits_survive_export_preview_and_restore(
    pool: DbPool,
) -> Result<(), BoxError> {
    let (folder, storage) = crate::sealed::storage(&pool).await;
    let setup = RandomTokens.issue().0;
    let auth = mcp::tokens(&pool, setup.expose(), true).await;
    let app = app_with_storage(
        pool.clone(),
        &auth,
        Some((storage.clone(), 1 << 21)),
        config(),
    );
    let root = register(&app, "root", Some(setup.expose())).await;
    let owner = Client {
        router: &app,
        token: data(&root, "token"),
    };
    let (device, _) = start(&line(&app, &root, false), &root).await;
    let local = DeviceFixture {
        device: &device,
        session: &root,
    };
    let settings = json!({"enabled":true, "allowDestructive":false, "projectIds":null});
    assert_eq!(mcp::settings(&owner, settings).await.status, StatusCode::OK);
    let (token, _) = mcp::connection(&owner, "Planner", true, false, None).await;

    let readme = "é".repeat(32 * 1024);
    let project = mcp::call(
        &app,
        &token,
        "create_project",
        json!({"title":"Launch","readme":readme}),
    )
    .await
    .unwrap();
    let id = project["id"].as_str().unwrap();
    let path = format!("/api/v1/projects/{id}");
    let over = format!("{readme}!");
    for (tool, arguments, field) in [
        (
            "update_project",
            json!({"projectId":id,"revision":project["revision"],"readme":over}),
            "readme",
        ),
        (
            "create_goal",
            json!({"title":"Goal","description":over}),
            "description",
        ),
        (
            "create_task",
            json!({"projectId":id,"title":"Task","description":over}),
            "description",
        ),
        ("create_label", json!({"name":over,"color":[1,2,3]}), "name"),
    ] {
        let error = mcp::call(&app, &token, tool, arguments).await.unwrap_err();
        assert_eq!(
            error,
            format!("Use at most 64 KiB of UTF-8 text. ({field})")
        );
    }
    let description = "\u{1}".repeat(64 * 1024);
    device
        .sync()
        .await
        .expect("hosted records reach the device");
    let update = local
        .write(
            "PATCH",
            &path,
            Some(FIRST),
            json!({"description":description}),
        )
        .await;
    assert_eq!(update.status, StatusCode::OK);
    let refused = local
        .write(
            "PATCH",
            &path,
            Some(SECOND),
            json!({"description":format!("{description}!")}),
        )
        .await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST, "{}", refused.body);
    assert_eq!(refused.body["field"], "description");
    let too_large = local
        .write(
            "PATCH",
            &path,
            Some(SECOND),
            json!({"description":"x".repeat(2 * 1024 * 1024)}),
        )
        .await;
    assert_eq!(too_large.status, StatusCode::PAYLOAD_TOO_LARGE);
    let label = local
        .write(
            "POST",
            "/api/v1/labels",
            None,
            json!({"name":"Launch label","description":description,"color":[1,2,3]}),
        )
        .await;
    assert_eq!(label.status, StatusCode::CREATED, "{}", label.body);
    let label_path = format!("/api/v1/labels/{}", data(&label.body, "id"));
    let label_description = "\u{2}".repeat(64 * 1024);
    let updated = local
        .write(
            "PATCH",
            &label_path,
            Some(FIRST),
            json!({"description":label_description}),
        )
        .await;
    assert_eq!(updated.status, StatusCode::OK, "{}", updated.body);
    let archive = backup(&device).await;
    let deleted = local
        .write("DELETE", &path, Some(SECOND), Value::Null)
        .await;
    assert_eq!(deleted.status, StatusCode::NO_CONTENT);
    let token = confirmation(&device, &archive).await;
    device
        .restore_backup(archive, None, Some(token))
        .await
        .expect("replaced");
    let restored = local.get(&path).await;
    assert_eq!(data(&restored.body, "readme"), readme);
    assert_eq!(data(&restored.body, "description"), description);
    let restored_label = local.get(&label_path).await;
    assert_eq!(data(&restored_label.body, "description"), label_description);
    tokio::fs::remove_dir_all(folder).await?;
    Ok(())
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn restoring_a_deleted_project_never_revives_grants(pool: DbPool) -> Result<(), BoxError> {
    let (router, user, admin) = crate::resources::raw_sessions(pool).await;
    let (owner, _) = start(&line(&router, &user, false), &user).await;
    let (former, _) = start(&line(&router, &admin, false), &admin).await;
    for (device, peer) in [(&owner, me(&admin).id), (&former, me(&user).id)] {
        let key = device.key_of(peer).await.expect("lookup").expect("contact");
        device
            .accept_key(peer, &key.code, true)
            .await
            .expect("verified");
    }
    let project = create(&owner, "/api/v1/projects", json!({"title":"Owned project"})).await;
    let path = format!("/api/v1/projects/{project}");
    share(&owner, &former, &path, "root", "editor").await;
    let archive = backup(&owner).await;
    let saved = get(&owner, &path).await;
    ask(
        &owner,
        "DELETE",
        &path,
        data(&saved, "revision"),
        Value::Null,
    )
    .await;
    former.sync().await.expect("membership ended");
    let additive = owner.restore_backup(archive.clone(), None, None).await;
    assert_eq!(code(additive), "BACKUP_CONFLICT");
    assert_eq!(
        status(&former, "GET", &path, Value::Null).await,
        StatusCode::NOT_FOUND.as_u16()
    );
    let token = confirmation(&owner, &archive).await;
    owner
        .restore_backup(archive, None, Some(token))
        .await
        .expect("replaced");
    assert_eq!(
        status(&owner, "GET", &path, Value::Null).await,
        StatusCode::OK.as_u16()
    );
    former.sync().await.expect("updated workspace");
    assert_eq!(
        status(&former, "GET", &path, Value::Null).await,
        StatusCode::NOT_FOUND.as_u16()
    );
    Ok(())
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn replace_requires_current_full_preview_and_rolls_back_files(
    pool: DbPool,
) -> Result<(), BoxError> {
    let (root, storage) = crate::sealed::storage(&pool).await;
    let (router, user, admin) =
        raw_sessions_with_storage(pool.clone(), Some((Arc::clone(&storage), 1 << 20))).await;
    let (owner, _) = start(&line(&router, &user, false), &user).await;
    let (other, _) = start(&line(&router, &admin, false), &admin).await;
    let other_project = create(&other, "/api/v1/projects", json!({"title":"Other account"})).await;
    let project = create(&owner, "/api/v1/projects", json!({"title":"Keep"}))
        .await
        .parse::<Uuid>()?;
    let tasks = format!("/api/v1/projects/{project}/tasks");
    let task = ask(&owner, "POST", &tasks, "1", json!({"title":"Plant"})).await;
    let collection = format!("{tasks}/{}/attachments", data(&task, "id"));
    let file = owner
        .upload(&collection, "photo.png", "image/png", IMAGE)
        .await;
    assert_eq!(file.status, StatusCode::CREATED.as_u16());
    let file: Value = serde_json::from_slice(&file.body)?;
    let attachment = data(&file, "id").parse::<Uuid>()?;
    let path = format!("{collection}/{attachment}");
    let actor = me(&user).id;
    let file_id = || {
        sqlx::query_scalar::<_, Uuid>(
            "SELECT file_id FROM sealed_records WHERE space_id=$1 AND id=$2 AND kind='attachment'",
        )
        .bind(project)
        .bind(attachment)
        .fetch_one(&pool)
    };
    let initial = file_id().await?;
    let original = root.join(format!("{actor}.{initial}"));
    let encrypted_at_rest = tokio::fs::read(&original).await?;
    assert!(encrypted_at_rest.starts_with(b"RSF1"));
    let archive = backup(&owner).await;

    let stale = confirmation(&owner, &archive).await;
    let discard = create(
        &owner,
        "/api/v1/projects",
        json!({"title":"Discard after replacement"}),
    )
    .await;
    let discard_path = format!("/api/v1/projects/{discard}");
    assert_eq!(
        code(
            owner
                .restore_backup(archive.clone(), None, Some(stale.clone()))
                .await
        ),
        "BACKUP_REPLACE_CONFLICT"
    );
    for selection in [
        BackupChoice {
            projects: None,
            include_attachments: false,
        },
        BackupChoice {
            projects: Some(BTreeSet::from([project])),
            include_attachments: true,
        },
    ] {
        let partial = owner
            .back_up(&selection, None)
            .await
            .expect("partial archive");
        assert!(
            owner
                .preview_backup(partial.clone(), None)
                .await
                .expect("partial preview")
                .replacement_token
                .is_none()
        );
        assert_eq!(
            code(
                owner
                    .restore_backup(partial, None, Some(stale.clone()))
                    .await
            ),
            "FULL_BACKUP_REQUIRED"
        );
    }

    let token = confirmation(&owner, &archive).await;
    let wrong = other
        .restore_backup(archive.clone(), None, Some(token.clone()))
        .await;
    assert_eq!(code(wrong), "BACKUP_REPLACE_CONFLICT");
    let theirs = confirmation(&other, &archive).await;
    let occupied = other
        .restore_backup(archive.clone(), None, Some(theirs))
        .await;
    assert_eq!(code(occupied), "RECORD_ID_RESERVED");
    let other_path = format!("/api/v1/projects/{other_project}");
    assert_eq!(
        get(&other, &other_path).await["data"]["title"],
        "Other account"
    );

    // Fail at COMMIT, after the new ciphertext, history and cleanup intent were written.
    sqlx::raw_sql(
        "CREATE FUNCTION reject_backup_replace() RETURNS trigger LANGUAGE plpgsql
             AS $$ BEGIN RAISE EXCEPTION 'fixture refused backup replacement'; END; $$;
         CREATE CONSTRAINT TRIGGER reject_backup_replace AFTER UPDATE ON sealed_spaces
             DEFERRABLE INITIALLY DEFERRED FOR EACH ROW
             WHEN (OLD.history IS DISTINCT FROM NEW.history)
             EXECUTE FUNCTION reject_backup_replace();",
    )
    .execute(&pool)
    .await?;
    let failed = owner
        .restore_backup(archive.clone(), None, Some(token.clone()))
        .await;
    assert_eq!(code(failed), "INTERNAL_ERROR");
    sqlx::query("DROP TRIGGER reject_backup_replace ON sealed_spaces")
        .execute(&pool)
        .await?;
    assert_eq!(
        get(&owner, &discard_path).await["data"]["title"],
        "Discard after replacement"
    );
    assert_eq!(file_id().await?, initial);
    assert_eq!(tokio::fs::read(&original).await?, encrypted_at_rest);
    assert_eq!(owner.download(&path).await.expect("old file").bytes, IMAGE);

    owner
        .restore_backup(archive.clone(), None, Some(token.clone()))
        .await
        .expect("replaced");
    assert_eq!(
        status(&owner, "GET", &discard_path, Value::Null).await,
        StatusCode::NOT_FOUND.as_u16()
    );
    assert_eq!(
        code(
            owner
                .restore_backup(archive.clone(), None, Some(token))
                .await
        ),
        "BACKUP_REPLACE_CONFLICT"
    );
    let current = file_id().await?;
    assert_ne!(current, initial);
    storage.reconcile().await?;
    assert!(!original.exists());
    assert_eq!(
        owner.download(&path).await.expect("replacement file").bytes,
        IMAGE
    );

    let _slot = ENCRYPTION_FIXTURE.lock().await;
    let age = encrypted::fixture(&archive)?;
    let password = Some(PASSPHRASE.to_owned());
    let token = owner
        .preview_backup(age.clone(), password.clone())
        .await
        .expect("preview")
        .replacement_token;
    assert_eq!(
        code(
            owner
                .restore_backup(age.clone(), Some("wrong".to_owned()), token.clone())
                .await
        ),
        "BACKUP_DECRYPTION_FAILED"
    );
    assert_eq!(
        owner
            .download(&path)
            .await
            .expect("file after failed password")
            .bytes,
        IMAGE
    );
    owner
        .restore_backup(age, password, token)
        .await
        .expect("password-protected replacement");
    assert_eq!(
        owner
            .download(&path)
            .await
            .expect("protected restore file")
            .bytes,
        IMAGE
    );
    assert_eq!(
        get(&other, &other_path).await["data"]["title"],
        "Other account"
    );
    tokio::fs::remove_dir_all(root).await?;
    Ok(())
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn replacement_clears_outgoing_shares_and_preserves_incoming_ones(
    pool: DbPool,
) -> Result<(), BoxError> {
    let (router, user, admin) = crate::resources::raw_sessions(pool).await;
    let invited = register(&router, "observer", None).await;
    let (owner, _) = start(&line(&router, &user, false), &user).await;
    let (editor, _) = start(&line(&router, &admin, false), &admin).await;
    let (observer, _) = start(&line(&router, &invited, false), &invited).await;
    for (device, peer) in [
        (&owner, me(&admin).id),
        (&editor, me(&user).id),
        (&owner, me(&invited).id),
        (&observer, me(&user).id),
    ] {
        let key = device.key_of(peer).await.expect("lookup").expect("contact");
        device
            .accept_key(peer, &key.code, true)
            .await
            .expect("verified");
    }

    let goal_id = create(&owner, "/api/v1/goals", json!({"title":"Owned goal"})).await;
    let goal = format!("/api/v1/goals/{goal_id}");
    let project_id = create(
        &owner,
        "/api/v1/projects",
        json!({"title":"Owned project","goalId":goal_id}),
    )
    .await;
    let project = format!("/api/v1/projects/{project_id}");
    let tasks = format!("{project}/tasks");
    let task = ask(&owner, "POST", &tasks, "1", json!({"title":"Launch"})).await;
    let task = format!("{tasks}/{}", data(&task, "id"));
    let archive = backup(&owner).await;

    share(&owner, &editor, &goal, "root", "editor").await;
    share(&owner, &editor, &project, "root", "editor").await;
    let updates = format!("{project}/status-updates");
    let comments = format!("{task}/comments");
    ask(
        &editor,
        "POST",
        &updates,
        "",
        json!({"state":"onTrack","note":"Ready","start":null,"target":null}),
    )
    .await;
    ask(
        &owner,
        "PUT",
        &format!("{task}/assignees"),
        "1",
        json!({"accountIds":[me(&admin).id]}),
    )
    .await;
    ask(&owner, "POST", &comments, "", json!({"body":"Review"})).await;
    editor.sync().await.expect("notifications and work arrive");

    let incoming_id = create(&editor, "/api/v1/projects", json!({"title":"Their plan"})).await;
    let incoming = format!("/api/v1/projects/{incoming_id}");
    share(&editor, &owner, &incoming, "gardener", "viewer").await;
    let pending = create(
        &editor,
        "/api/v1/projects",
        json!({"title":"Pending incoming"}),
    )
    .await;
    let pending = format!("/api/v1/projects/{pending}");
    for (sender, target, name) in [
        (&editor, &pending, "gardener"),
        (&owner, &project, "observer"),
    ] {
        ask(
            sender,
            "POST",
            &format!("{target}/members"),
            "",
            json!({"account":name,"role":"editor"}),
        )
        .await;
    }
    observer.sync().await.expect("outgoing invitation arrives");
    owner.sync().await.expect("incoming invitation arrives");
    let invitations = "/api/v1/invitations";
    let kept = get(&owner, invitations).await;
    assert_eq!(kept["total"], 1);
    assert_eq!(get(&observer, invitations).await["total"], 1);

    let token = confirmation(&owner, &archive).await;
    let tag = get(&editor, &incoming).await;
    ask(
        &editor,
        "PATCH",
        &incoming,
        data(&tag, "revision"),
        json!({"title":"New plan"}),
    )
    .await;
    owner
        .restore_backup(archive, None, Some(token))
        .await
        .expect("replaced");
    assert_eq!(get(&owner, &incoming).await["data"]["title"], "New plan");
    assert_eq!(get(&owner, invitations).await, kept);
    editor.sync().await.expect("editor loses removed shares");
    observer
        .sync()
        .await
        .expect("observer loses outgoing invitation");
    assert_eq!(get(&observer, invitations).await["total"], 0);
    for target in [&goal, &project, &task] {
        assert_eq!(
            status(&owner, "GET", target, Value::Null).await,
            StatusCode::OK.as_u16()
        );
        assert_eq!(
            status(&editor, "GET", target, Value::Null).await,
            StatusCode::NOT_FOUND.as_u16()
        );
    }
    assert_eq!(get(&owner, &task).await["data"]["assignees"], json!([]));
    assert_eq!(get(&owner, &updates).await["total"], 0);
    assert_eq!(get(&owner, &comments).await["total"], 0);
    assert_eq!(get(&editor, "/api/v1/notifications").await["total"], 0);
    Ok(())
}

async fn share(owner: &Engine<Line>, guest: &Engine<Line>, path: &str, name: &str, role: &str) {
    ask(
        owner,
        "POST",
        &format!("{path}/members"),
        "",
        json!({"account":name,"role":role}),
    )
    .await;
    guest.sync().await.expect("invitation arrives");
    let offers = get(guest, "/api/v1/invitations").await;
    let offer = offers["items"][0]["id"].as_str().expect("invitation ID");
    ask(
        guest,
        "POST",
        &format!("/api/v1/invitations/{offer}/accept"),
        "",
        Value::Null,
    )
    .await;
    owner.sync().await.expect("owner shares");
    guest.sync().await.expect("guest reads shared records");
}

async fn backup(owner: &Engine<Line>) -> Vec<u8> {
    owner
        .back_up(
            &BackupChoice {
                projects: None,
                include_attachments: true,
            },
            None,
        )
        .await
        .expect("archive")
}

async fn confirmation(owner: &Engine<Line>, archive: &[u8]) -> String {
    owner
        .preview_backup(archive.to_vec(), None)
        .await
        .expect("preview")
        .replacement_token
        .expect("full backup")
}

async fn get(device: &Engine<Line>, path: &str) -> Value {
    ask(device, "GET", path, "", Value::Null).await
}

async fn status(device: &Engine<Line>, method: &str, path: &str, body: Value) -> u16 {
    device
        .request(Call {
            method: method.to_owned(),
            path: path.to_owned(),
            headers: Vec::new(),
            payload: if body.is_null() {
                Payload::Empty
            } else {
                Payload::Json(body.to_string())
            },
        })
        .await
        .status
}
