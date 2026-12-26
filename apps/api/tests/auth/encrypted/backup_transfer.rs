use std::cell::RefCell;
use std::rc::Rc;

use axum::http::StatusCode;
use milestones_client::{BackupChoice, Call, Payload, Reply, Server};
use milestones_core::BoxError;
use milestones_database::{DbPool, operations::migrate};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::data;
use crate::encrypted::{ask, code, create, line, me, start, titles};
use crate::resources::raw_sessions_with_storage;

const GOALS: &str = "/api/v1/goals";
const PREFLIGHT: &str = "/api/v1/sealed/backup-collisions";
const RESTORE: &str = "/api/v1/sealed/restore";

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn backup_transfer_reassigns_only_taken_ids_and_rechecks_at_commit(
    pool: DbPool,
) -> Result<(), BoxError> {
    migrate::prepare(&pool, true).await?;
    let (_folder, storage) = crate::sealed::storage(&pool).await;
    let (router, user, admin) =
        raw_sessions_with_storage(pool.clone(), Some((storage, 1 << 20))).await;
    let (source, _) = start(&line(&router, &user, false), &user).await;
    let transport = line(&router, &admin, false);
    let (target, _) = start(&transport, &admin).await;
    let goal = create(&source, GOALS, json!({"title":"With file"})).await;
    let free = create(&source, GOALS, json!({"title":"Available ID"})).await;
    let own = create(&target, GOALS, json!({"title":"Existing"})).await;
    let file = source
        .upload(
            &format!("{GOALS}/{goal}/attachments"),
            "sample.txt",
            "text/plain",
            b"backup fixture",
        )
        .await;
    assert_eq!(file.status, StatusCode::CREATED.as_u16());
    let file: Value = serde_json::from_slice(&file.body)?;
    let file = data(&file, "id");
    let archive = source
        .back_up(
            &BackupChoice {
                projects: None,
                include_attachments: true,
            },
            None,
        )
        .await
        .expect("archive");

    let release = |id: Uuid| {
        sqlx::query("DELETE FROM record_reservations WHERE id=$1")
            .bind(id)
            .execute(&pool)
    };
    // Build an archive with a mix of IDs already used here and IDs still free here.
    release(free.parse()?).await?;
    let mut ids = [goal.parse::<Uuid>()?, free.parse()?, own.parse()?];
    ids.sort_unstable();
    let preflight = transport
        .send(Call {
            method: "POST".to_owned(),
            path: PREFLIGHT.to_owned(),
            headers: Vec::new(),
            payload: Payload::Json(json!({"ids":ids}).to_string()),
        })
        .await
        .expect("preflight response");
    assert_eq!(preflight.status, StatusCode::OK.as_u16());
    assert_eq!(
        serde_json::from_slice::<Value>(&preflight.body)?,
        json!({"data":[goal]})
    );
    transport.lie.borrow_mut().replace(Rc::new(|path, body| {
        if path == PREFLIGHT {
            body["data"] = json!([Uuid::now_v7()]);
        }
    }));
    assert_eq!(
        code(target.preview_backup(archive.clone(), None).await),
        "INTERNAL_ERROR"
    );
    transport.lie.borrow_mut().take();

    let preview = target
        .preview_backup(archive.clone(), None)
        .await
        .expect("preview");
    let token = preview.transfer_token.expect("can transfer collided IDs");
    let request = Rc::new(RefCell::new(None));
    let capture = Rc::clone(&request);
    transport
        .impostor
        .borrow_mut()
        .replace(Rc::new(move |call| {
            if call.path != RESTORE {
                return None;
            }
            capture.replace(Some(call.clone()));
            Some(Reply {
                status: 422,
                headers: Vec::new(),
                body: json!({"error":"Retry after review","code":"BACKUP_CONFLICT"})
                    .to_string()
                    .into_bytes(),
            })
        }));
    let declined = target
        .transfer_backup(archive.clone(), None, token.clone())
        .await;
    assert_eq!(code(declined), "BACKUP_CONFLICT");
    transport.impostor.borrow_mut().take();

    // The confirmed attachment ID became free after the device's last preflight.
    let file_id = file.parse::<Uuid>()?;
    release(file_id).await?;
    let attempted = request.take().expect("restore was sent");
    let refused = transport.send(attempted).await.expect("restore response");
    assert_eq!(refused.code(), Some("BACKUP_CONFLICT"));
    assert_eq!(titles(&target, GOALS).await, ["Existing"]);

    sqlx::query(
        "INSERT INTO record_reservations (id, owner_id, kind) VALUES ($1, $2, 'attachment')",
    )
    .bind(file_id)
    .bind(me(&user).id)
    .execute(&pool)
    .await?;
    target
        .transfer_backup(archive.clone(), None, token)
        .await
        .expect("transferred");
    let imported = ask(&target, "GET", GOALS, "", Value::Null).await;
    let items = imported["items"].as_array().expect("goals");
    let renamed = items
        .iter()
        .find(|row| row["title"] == "With file")
        .expect("imported goal");
    let renamed_id = renamed["id"].as_str().expect("new ID");
    assert_ne!(renamed_id, goal);
    assert!(items.iter().any(|row| row["id"] == free));
    let route = format!("{GOALS}/{renamed_id}/attachments");
    let attachments = ask(&target, "GET", &route, "", Value::Null).await;
    let attached = attachments["items"][0]["id"]
        .as_str()
        .expect("new attachment ID");
    assert_ne!(attached, file);
    let recovered = target
        .download(&format!("{route}/{attached}"))
        .await
        .expect("recovered");
    assert_eq!(recovered.bytes, b"backup fixture");
    assert!(
        target
            .preview_backup(archive, None)
            .await
            .expect("preview")
            .transfer_token
            .is_none()
    );
    Ok(())
}
