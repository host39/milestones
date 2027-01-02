use std::cell::RefCell;
use std::rc::Rc;

use axum::http::StatusCode;
use milestones_client::{BackupChoice, Call, Payload, Reply, Server};
use milestones_core::BoxError;
use milestones_database::{DbPool, operations::migrate};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::data;
use crate::encrypted::{PROJECTS, ask, code, create, get, line, me, start, titles, try_ask};
use crate::resources::raw_sessions_with_storage;

const GOALS: &str = "/api/v1/goals";
const PREFLIGHT: &str = "/api/v1/sealed/backup-collisions";
const RESTORE: &str = "/api/v1/sealed/restore";

async fn collisions(transport: &impl Server, ids: &mut [Uuid]) -> Result<Value, BoxError> {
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
    Ok(serde_json::from_slice(&preflight.body)?)
}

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
    // Make the archived ID unavailable in the source workspace and free on the destination.
    let path = format!("{GOALS}/{free}");
    let header = get(&source, &path).await;
    ask(
        &source,
        "DELETE",
        &path,
        data(&header, "revision"),
        Value::Null,
    )
    .await;
    source.sync().await.expect("end the archived goal space");
    let free_id: Uuid = free.parse()?;
    sqlx::query("DELETE FROM retired_groups WHERE id = $1")
        .bind(free_id)
        .execute(&pool)
        .await?;
    release(free_id).await?;
    let mut ids = [goal.parse::<Uuid>()?, free.parse()?, own.parse()?];
    assert_eq!(
        collisions(&transport, &mut ids).await?,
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
    let path = format!("{GOALS}/{own}");
    let header = get(&target, &path).await;
    ask(
        &target,
        "PATCH",
        &path,
        data(&header, "revision"),
        json!({"description": "Changed after the transfer preview"}),
    )
    .await;
    assert_eq!(
        code(target.transfer_backup(archive.clone(), None, token).await),
        "BACKUP_CONFLICT"
    );
    let token = target
        .preview_backup(archive.clone(), None)
        .await
        .expect("preview after the edit")
        .transfer_token
        .expect("can transfer collided IDs");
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

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn a_former_viewer_can_transfer_a_supplied_protected_backup_without_claiming_the_original(
    pool: DbPool,
) -> Result<(), BoxError> {
    let (router, user, admin) = raw_sessions_with_storage(pool, None).await;
    let (owner, _) = start(&line(&router, &user, false), &user).await;
    let transport = line(&router, &admin, false);
    let (viewer, _) = start(&transport, &admin).await;
    let existing = create(&viewer, GOALS, json!({"title":"Personal"})).await;
    let project = create(&owner, PROJECTS, json!({"title":"Garden"})).await;
    let path = format!("{PROJECTS}/{project}");
    let tasks = format!("{path}/tasks");
    let task = ask(&owner, "POST", &tasks, "1", json!({"title":"Plant"})).await;
    let original = data(&task, "id");
    let work = format!("{tasks}/{original}");
    // An external ID can look exactly like a colliding local ID.
    let link = json!({"app":"taskies","server":"https://taskies.example","id":original});
    ask(&owner, "POST", &format!("{work}/links"), "1", link.clone()).await;

    let share = async || {
        ask(
            &owner,
            "POST",
            &format!("{path}/members"),
            "",
            json!({"account":"root","role":"viewer"}),
        )
        .await;
        viewer.sync().await.expect("invitation");
        let offers = get(&viewer, "/api/v1/invitations").await;
        let offer = offers["items"][0]["id"].as_str().expect("invitation ID");
        ask(
            &viewer,
            "POST",
            &format!("/api/v1/invitations/{offer}/accept"),
            "",
            Value::Null,
        )
        .await;
        owner.sync().await.expect("owner sees viewer");
        viewer.sync().await.expect("shared records");
        let people = get(&viewer, &format!("{path}/members")).await;
        assert!(
            people["items"]
                .as_array()
                .expect("members")
                .iter()
                .any(|person| {
                    person["you"] == true && person["joined"] == true && person["role"] == "viewer"
                })
        );
    };
    share().await;
    assert_eq!(titles(&viewer, &tasks).await, ["Plant"]);
    let grant = format!("{path}/members/{}", me(&admin).id);
    ask(&owner, "DELETE", &grant, "", Value::Null).await;
    viewer.sync().await?;
    assert_eq!(
        try_ask(&viewer, "GET", &work, "", Value::Null).await.status,
        404
    );

    // On a fresh device there is no previous copy of the shared space to check locally.
    let transport = line(&router, &admin, false);
    let (viewer, _) = start(&transport, &admin).await;
    let original_status = async || try_ask(&viewer, "GET", &work, "", Value::Null).await.status;
    assert_eq!(original_status().await, 404);

    // The owner supplies a separate export and its password after ending the share.
    let password = Some("fixture garden archive".to_owned());
    let archive = owner
        .back_up(
            &BackupChoice {
                projects: None,
                include_attachments: false,
            },
            password.clone(),
        )
        .await?;
    assert!(archive.starts_with(b"age-encryption.org/v1"));
    let ordinary = viewer
        .restore_backup(archive.clone(), password.clone(), None)
        .await;
    assert_eq!(code(ordinary), "RECORD_ID_RESERVED");
    assert_eq!(original_status().await, 404);
    assert!(titles(&viewer, PROJECTS).await.is_empty());

    // The server still reserves the original project and task for their owner.
    let mut foreign = [project.parse::<Uuid>()?, original.parse()?];
    foreign.sort_unstable();
    let mut ids = [foreign[0], foreign[1], existing.parse()?];
    assert_eq!(
        collisions(&transport, &mut ids).await?,
        json!({"data":foreign})
    );

    let review = viewer
        .preview_backup(archive.clone(), password.clone())
        .await?;
    assert_eq!((review.projects, review.tasks), (1, 1));
    let token = review.transfer_token.expect("occupied identities");
    viewer.transfer_backup(archive, password, token).await?;
    let projects = get(&viewer, PROJECTS).await;
    let copy = projects["items"][0]["id"].as_str().expect("copied project");
    assert_ne!(copy, project);
    let copied_tasks = format!("{PROJECTS}/{copy}/tasks");
    let copied = get(&viewer, &copied_tasks).await;
    let copied_id = copied["items"][0]["id"].as_str().expect("copied task");
    assert_ne!(copied_id, original);
    let links = get(&viewer, &format!("{copied_tasks}/{copied_id}/links")).await;
    assert_eq!(links["items"], json!([link]));
    assert_eq!(get(&viewer, GOALS).await["items"][0]["id"], existing);
    assert_eq!(original_status().await, 404);
    assert_eq!(
        get(&owner, &format!("{work}/links")).await["items"],
        json!([link])
    );

    // A later invitation still opens the original, including edits made after export.
    let current = get(&owner, &path).await;
    ask(
        &owner,
        "POST",
        &tasks,
        data(&current, "revision"),
        json!({"title":"Water"}),
    )
    .await;
    share().await;
    viewer
        .sync()
        .await
        .expect("the fresh device sees the later invitation");
    assert_eq!(original_status().await, 200);
    assert_eq!(titles(&viewer, &tasks).await, ["Plant", "Water"]);
    assert_eq!(titles(&viewer, &copied_tasks).await, ["Plant"]);
    Ok(())
}
