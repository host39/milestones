use std::io::Cursor;
use std::sync::Arc;

use axum::body::Body;
use axum::http::StatusCode;
use axum::http::header::{AUTHORIZATION, CONTENT_TYPE, IF_MATCH};
use milestones_api::LocalAttachments;
use milestones_core::BoxError;
use milestones_database::{DbPool, operations::migrate};
use rsauth::ports::{RandomTokens, TokenIssuer};
use serde_json::{Value, json};
use uuid::Uuid;
use zip::ZipArchive;

use crate::attachments::downloaded;
use crate::backups::merge::{export, fixture};
use crate::backups::{ENCRYPTION_FIXTURE, IMAGE, PASSPHRASE, encrypted, project_id};
use crate::resources::{Client, FIRST, sessions_with_storage};
use crate::tasks::{SECOND, THIRD};
use crate::{Reply, app_with_storage, config, data, mcp, register, request, send};

pub(super) async fn submit(
    client: &Client<'_>,
    action: &str,
    bytes: &[u8],
    token: Option<&str>,
) -> Reply {
    let mime = if action.ends_with("/encrypted") {
        "multipart/form-data; boundary=preview"
    } else {
        "application/zip"
    };
    let mut upload = request("POST", &format!("/api/v1/backups/{action}"))
        .header(AUTHORIZATION, format!("Bearer {}", client.token))
        .header(CONTENT_TYPE, mime);
    if let Some(token) = token {
        upload = upload.header(IF_MATCH, format!("\"REPLACE-{token}\""));
    }
    send(
        client.router,
        upload.body(Body::from(bytes.to_vec())).unwrap(),
    )
    .await
}

pub(super) async fn preview(client: &Client<'_>, bytes: &[u8]) -> String {
    let response = submit(client, "preview", bytes, None).await;
    assert_eq!(response.status, StatusCode::OK, "{}", response.body);
    data(&response.body, "replacementToken").to_owned()
}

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
    // The planning API counts JSON overhead as part of its request budget.
    let description = "x".repeat(64 * 1024 - json!({"description":""}).to_string().len());
    let update = owner
        .write(
            "PATCH",
            &path,
            Some(FIRST),
            json!({"description":description}),
        )
        .await;
    assert_eq!(update.status, StatusCode::OK);
    let refused = owner
        .write(
            "PATCH",
            &path,
            Some(SECOND),
            json!({"description":format!("{description}!")}),
        )
        .await;
    assert_eq!(refused.status, StatusCode::PAYLOAD_TOO_LARGE);
    let archive = export(&pool, &storage, &owner, json!({})).await?;
    let deleted = owner
        .write("DELETE", &path, Some(SECOND), Value::Null)
        .await;
    assert_eq!(deleted.status, StatusCode::NO_CONTENT);
    let confirmation = preview(&owner, &archive).await;
    let replaced = submit(&owner, "replace", &archive, Some(&confirmation)).await;
    assert_eq!(replaced.status, StatusCode::OK, "{}", replaced.body);
    let restored = owner.get(&path).await;
    assert_eq!(data(&restored.body, "readme"), readme);
    assert_eq!(data(&restored.body, "description"), description);
    tokio::fs::remove_dir_all(folder).await?;
    Ok(())
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn restoring_a_deleted_project_never_revives_legacy_grants(
    pool: DbPool,
) -> Result<(), BoxError> {
    migrate::prepare(&pool, true).await?;
    let root = std::env::temp_dir().join(Uuid::now_v7().to_string());
    let storage = Arc::new(LocalAttachments::open(&root, pool.clone()).await?);
    let (router, user, admin) =
        sessions_with_storage(pool.clone(), Some((storage.clone(), 1024))).await;
    let owner = Client {
        router: &router,
        token: data(&user, "token"),
    };
    let former = Client {
        router: &router,
        token: data(&admin, "token"),
    };
    let project = crate::tasks::project(&owner).await;
    crate::sharing::join(&owner, &former, &project, "root", "editor").await;
    let archive = export(&pool, &storage, &owner, json!({})).await?;
    let removed = owner
        .write("DELETE", &project, Some(FIRST), Value::Null)
        .await;
    assert_eq!(removed.status, StatusCode::NO_CONTENT);
    crate::sharing::stale_member(&pool, &project, &admin).await;
    let additive = crate::backups::merge::merge(&owner, &archive).await;
    assert_eq!(additive.status, StatusCode::CONFLICT);
    assert_eq!(former.get(&project).await.status, StatusCode::NOT_FOUND);
    let token = preview(&owner, &archive).await;
    let replaced = submit(&owner, "replace", &archive, Some(&token)).await;
    assert_eq!(replaced.status, StatusCode::OK, "{}", replaced.body);
    assert_eq!(owner.get(&project).await.status, StatusCode::OK);
    assert_eq!(former.get(&project).await.status, StatusCode::NOT_FOUND);
    tokio::fs::remove_dir_all(root).await?;
    Ok(())
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn replace_requires_current_full_preview_and_rolls_back_files(
    pool: DbPool,
) -> Result<(), BoxError> {
    migrate::prepare(&pool, true).await?;
    let root = std::env::temp_dir().join(Uuid::now_v7().to_string());
    let storage = Arc::new(LocalAttachments::open(&root, pool.clone()).await?);
    let (router, user, admin) =
        sessions_with_storage(pool.clone(), Some((storage.clone(), 1024))).await;
    let owner = Client {
        router: &router,
        token: data(&user, "token"),
    };
    let other = Client {
        router: &router,
        token: data(&admin, "token"),
    };
    let other_project = crate::tasks::project(&other).await;
    let other_before = other.get("/api/v1/changes").await.body;
    let actor = Uuid::parse_str(user["data"]["user"]["id"].as_str().unwrap())?;
    let path = fixture(&pool, &owner).await;
    let project = path.split_once("/tasks/").unwrap().0;
    let attachment = Uuid::parse_str(path.rsplit('/').next().unwrap())?;
    let original = root.join(format!("{actor}.{attachment}"));
    let archive = export(&pool, &storage, &owner, json!({})).await?;
    let stale = preview(&owner, &archive).await;
    assert_eq!(
        submit(&owner, "replace", &archive, None).await.status,
        StatusCode::BAD_REQUEST
    );
    for options in [
        json!({"includeAttachments":false}),
        json!({"projectIds":[project_id(project)]}),
    ] {
        let partial = export(&pool, &storage, &owner, options).await?;
        let response = submit(&owner, "preview", &partial, None).await;
        assert_eq!(response.status, StatusCode::OK, "{}", response.body);
        assert!(response.body["data"].get("replacementToken").is_none());
        let rejected = submit(&owner, "replace", &partial, Some(&stale)).await;
        assert_eq!(rejected.body["code"], "FULL_BACKUP_REQUIRED");
    }
    let discard = crate::tasks::project(&owner).await;
    let before = owner.get("/api/v1/changes").await.body;
    assert_eq!(
        submit(&owner, "replace", &archive, Some(&stale))
            .await
            .status,
        StatusCode::CONFLICT
    );
    let token = preview(&owner, &archive).await;
    // Even a new preview by another account cannot steal the archive's IDs.
    for confirmation in [token.clone(), preview(&other, &archive).await] {
        let denied = submit(&other, "replace", &archive, Some(&confirmation)).await;
        assert_eq!(denied.status, StatusCode::CONFLICT);
        assert_eq!(other.get("/api/v1/changes").await.body, other_before);
        assert_eq!(other.get(&other_project).await.status, StatusCode::OK);
    }
    // The change-feed trigger fires at COMMIT after file sync. Rollback must
    // preserve old bytes, metadata, history and the preview's cursor.
    sqlx::query("ALTER TABLE record_changes ADD CONSTRAINT reject_restore CHECK (false) NOT VALID")
        .execute(&pool)
        .await?;
    let failed = submit(&owner, "replace", &archive, Some(&token)).await;
    assert_eq!(failed.status, StatusCode::INTERNAL_SERVER_ERROR);
    sqlx::query("ALTER TABLE record_changes DROP CONSTRAINT reject_restore")
        .execute(&pool)
        .await?;
    storage.reconcile().await?;
    assert_eq!(owner.get(&discard).await.status, StatusCode::OK);
    assert_eq!(owner.get("/api/v1/changes").await.body, before);
    assert_eq!(tokio::fs::read(&original).await?, IMAGE);
    downloaded(&owner, &path, IMAGE, FIRST, "photo%2Epng").await;
    let restored = submit(&owner, "replace", &archive, Some(&token)).await;
    assert_eq!(restored.status, StatusCode::OK, "{}", restored.body);
    assert_eq!(owner.get(&discard).await.status, StatusCode::NOT_FOUND);
    assert_ne!(owner.get("/api/v1/changes").await.body, before);
    assert_eq!(
        submit(&owner, "replace", &archive, Some(&token))
            .await
            .status,
        StatusCode::CONFLICT
    );
    let current: Uuid =
        sqlx::query_scalar("SELECT file_id FROM attachments WHERE owner_id=$1 AND id=$2")
            .bind(actor)
            .bind(attachment)
            .fetch_one(&pool)
            .await?;
    assert_ne!(current, attachment);
    storage.reconcile().await?;
    assert!(!original.exists());
    assert_eq!(
        tokio::fs::read(root.join(format!("{actor}.{current}"))).await?,
        IMAGE
    );
    downloaded(&owner, &path, IMAGE, SECOND, "photo%2Epng").await;
    assert_eq!(
        owner
            .write("DELETE", &path, Some(FIRST), Value::Null)
            .await
            .status,
        StatusCode::PRECONDITION_FAILED
    );
    let round_trip = export(&pool, &storage, &owner, json!({})).await?;
    assert_eq!(rows(&round_trip)?, rows(&archive)?);
    let _slot = ENCRYPTION_FIXTURE.lock().await;
    let age = encrypted::fixture(&round_trip)?;
    let form = encrypted::form(&age, PASSPHRASE);
    let checked = submit(&owner, "preview/encrypted", &form, None).await;
    assert_eq!(checked.status, StatusCode::OK, "{}", checked.body);
    let token = data(&checked.body, "replacementToken");
    let wrong = encrypted::form(&age, "wrong");
    let rejected = submit(&owner, "replace/encrypted", &wrong, Some(token)).await;
    assert_eq!(rejected.body["code"], "BACKUP_DECRYPTION_FAILED");
    downloaded(&owner, &path, IMAGE, SECOND, "photo%2Epng").await;
    let encrypted = submit(&owner, "replace/encrypted", &form, Some(token)).await;
    assert_eq!(encrypted.status, StatusCode::OK, "{}", encrypted.body);
    storage.reconcile().await?;
    downloaded(&owner, &path, IMAGE, THIRD, "photo%2Epng").await;
    assert_eq!(other.get("/api/v1/changes").await.body, other_before);
    tokio::fs::remove_dir_all(root).await?;
    Ok(())
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn replacement_clears_outgoing_shares_and_preserves_incoming_ones(
    pool: DbPool,
) -> Result<(), BoxError> {
    migrate::prepare(&pool, true).await?;
    let root = std::env::temp_dir().join(Uuid::now_v7().to_string());
    let storage = Arc::new(LocalAttachments::open(&root, pool.clone()).await?);
    let (router, user, admin) =
        sessions_with_storage(pool.clone(), Some((storage.clone(), 1024))).await;
    let invited = crate::register(&router, "observer", None).await;
    let client = |session| Client {
        router: &router,
        token: data(session, "token"),
    };
    let (owner, editor, observer) = (client(&user), client(&admin), client(&invited));
    let goal_id = crate::projects::goal(&owner).await;
    let goal = format!("/api/v1/goals/{goal_id}");
    let project = crate::projects::create(&owner, &goal_id).await;
    let (task, _) = crate::tasks::create_item(
        &owner,
        &format!("{project}/tasks"),
        FIRST,
        json!({"title":"Launch"}),
    )
    .await;
    let archive = export(&pool, &storage, &owner, json!({})).await?;

    crate::sharing::join(&owner, &editor, &goal, "root", "editor").await;
    crate::sharing::join(&owner, &editor, &project, "root", "editor").await;
    let updates = format!("{project}/status-updates");
    let comments = format!("{task}/comments");
    let status = json!({"state":"onTrack","note":"Ready","start":null,"target":null});
    assert_eq!(
        editor.write("POST", &updates, None, status).await.status,
        StatusCode::CREATED
    );
    let assignees = json!({"accountIds":[crate::sharing::account(&admin)]});
    let assigned = owner
        .write("PUT", &format!("{task}/assignees"), Some(FIRST), assignees)
        .await;
    assert_eq!(assigned.status, StatusCode::OK);
    let comment = owner
        .write("POST", &comments, None, json!({"body":"Review"}))
        .await;
    assert_eq!(comment.status, StatusCode::CREATED);
    let inbox = "/api/v1/notifications";
    assert!(
        !editor.get(inbox).await.body["items"]
            .as_array()
            .unwrap()
            .is_empty()
    );

    let theirs = crate::tasks::project(&editor).await;
    crate::sharing::join(&editor, &owner, &theirs, "gardener", "viewer").await;
    let pending = crate::tasks::project(&editor).await;
    for (sender, target, name) in [
        (&editor, &pending, "gardener"),
        (&owner, &project, "observer"),
    ] {
        let body = json!({"account":name,"role":"editor"});
        let reply = sender
            .write("POST", &format!("{target}/members"), None, body)
            .await;
        assert_eq!(reply.status, StatusCode::NO_CONTENT, "{}", reply.body);
    }
    let invitations = "/api/v1/invitations";
    let incoming = owner.get(invitations).await.body;
    assert_eq!(incoming["total"], 1);
    assert_eq!(observer.get(invitations).await.body["total"], 1);
    let token = preview(&owner, &archive).await;
    // Another owner's edit changes the live feed but must not invalidate this preview.
    let before = owner.get("/api/v1/changes").await.body;
    let changed = editor
        .write("PATCH", &theirs, Some(FIRST), json!({"title":"New plan"}))
        .await;
    assert_eq!(changed.status, StatusCode::OK);
    assert_ne!(owner.get("/api/v1/changes").await.body, before);
    let replaced = submit(&owner, "replace", &archive, Some(&token)).await;
    assert_eq!(replaced.status, StatusCode::OK, "{}", replaced.body);
    assert_eq!(owner.get(&theirs).await.body["data"]["title"], "New plan");
    assert_eq!(owner.get(invitations).await.body, incoming);
    assert_eq!(observer.get(invitations).await.body["total"], 0);
    for target in [&goal, &project, &task] {
        assert_eq!(owner.get(target).await.status, StatusCode::OK);
        assert_eq!(editor.get(target).await.status, StatusCode::NOT_FOUND);
    }
    assert_eq!(owner.get(&task).await.body["data"]["assignees"], json!([]));
    assert_eq!(owner.get(&updates).await.body["total"], 0);
    assert_eq!(owner.get(&comments).await.body["total"], 0);
    assert_eq!(editor.get(inbox).await.body["total"], 0);
    tokio::fs::remove_dir_all(root).await?;
    Ok(())
}
