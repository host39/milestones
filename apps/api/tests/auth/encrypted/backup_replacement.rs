use milestones_client::BackupChoice;
use milestones_core::BoxError;
use uuid::Uuid;

use super::*;

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn replacement_revokes_only_reviewed_outgoing_shares_at_commit(
    pool: DbPool,
) -> Result<(), BoxError> {
    let (router, user, admin) = raw_sessions_with_storage(pool.clone(), None).await;
    let owner_wire = line(&router, &user, false);
    let editor_wire = line(&router, &admin, false);
    let [(owner, _), (editor, _)] =
        lies::friends([&owner_wire, &editor_wire], [&user, &admin]).await;
    let (outgoing, owned_tasks) = lies::project(&owner, "Owned", "Backed up").await;
    let scope = BackupChoice {
        projects: None,
        include_attachments: true,
    };
    let archive = owner.back_up(&scope, None).await.expect("backup");
    lies::share(&owner, outgoing, "root", &editor).await;
    owner.sync().await.expect("owner sends shared records");
    editor.sync().await.expect("member reads shared records");

    let (incoming, incoming_tasks) = lies::project(&editor, "Incoming", "Keep access").await;
    lies::share(&editor, incoming, "gardener", &owner).await;
    editor.sync().await.expect("editor sends incoming records");
    owner.sync().await.expect("owner reads incoming records");
    let group = lies::space_of(&pool, outgoing).await;
    let incoming_group = lies::space_of(&pool, incoming).await;
    let owner_id = me(&user).id;
    let editor_id = me(&admin).id;
    let group_key = || {
        sqlx::query_scalar::<_, String>("SELECT kid FROM auth.sharing_groups WHERE id=$1")
            .bind(group)
            .fetch_one(&pool)
    };
    let previous_key = group_key().await?;
    let previous_history: Uuid =
        sqlx::query_scalar("SELECT history FROM sealed_spaces WHERE id=$1")
            .bind(owner_id)
            .fetch_one(&pool)
            .await?;

    let preview = async || {
        owner
            .preview_backup(archive.clone(), None)
            .await
            .expect("preview")
            .replacement_token
            .expect("full backup")
    };
    let confirmation = preview().await;
    let captured = Rc::new(RefCell::new(None));
    let capture = Rc::clone(&captured);
    owner_wire
        .impostor
        .borrow_mut()
        .replace(Rc::new(move |call| {
            if call.path != "/api/v1/sealed/restore" {
                return None;
            }
            capture.replace(Some(call.clone()));
            Some(lies::reply(422, &json!({"code":"BACKUP_REPLACE_CONFLICT"})))
        }));
    assert_eq!(
        code(
            owner
                .restore_backup(archive.clone(), None, Some(confirmation))
                .await
        ),
        "BACKUP_REPLACE_CONFLICT"
    );
    owner_wire.impostor.borrow_mut().take();

    let other = Engine::connect(line(&router, &user, false), me(&user), None, None)
        .await
        .expect("another owner device");
    let member = format!("{PROJECTS}/{outgoing}/members/{}", me(&admin).id);
    ask(&other, "PATCH", &member, "", json!({"role":"viewer"})).await;
    let stale = captured.take().expect("restore was sent");
    let refused = owner_wire.send(stale).await.expect("restore response");
    assert_eq!(refused.code(), Some("BACKUP_REPLACE_CONFLICT"));
    editor
        .sync()
        .await
        .expect("refresh after refused replacement");
    assert_eq!(titles(&editor, &owned_tasks).await, ["Backed up"]);

    let token = preview().await;
    let vendor = format!("{PROJECTS}/{incoming}");
    let tag = get(&editor, &vendor).await;
    ask(
        &editor,
        "PATCH",
        &vendor,
        data(&tag, "revision"),
        json!({"title":"Incoming updated"}),
    )
    .await;
    sqlx::query(
        "ALTER TABLE security_audit ADD CONSTRAINT refuse_restore_success
         CHECK (event_type <> 'backup.restore' OR outcome <> 'succeeded') NOT VALID",
    )
    .execute(&pool)
    .await?;
    assert_eq!(
        code(
            owner
                .restore_backup(archive.clone(), None, Some(token.clone()))
                .await
        ),
        "INTERNAL_ERROR"
    );
    let unchanged: Uuid = sqlx::query_scalar("SELECT history FROM sealed_spaces WHERE id=$1")
        .bind(owner_id)
        .fetch_one(&pool)
        .await?;
    assert_eq!(unchanged, previous_history);
    assert_eq!(group_key().await?, previous_key);
    assert!(lies::has_key(&pool, group, editor_id).await);
    assert!(!lies::sealed_in(&pool, group).await.is_empty());
    assert!(lies::has_key(&pool, incoming_group, owner_id).await);
    sqlx::query("ALTER TABLE security_audit DROP CONSTRAINT refuse_restore_success")
        .execute(&pool)
        .await?;
    owner
        .restore_backup(archive, None, Some(token))
        .await
        .expect("atomic replacement");
    let outcomes: Vec<String> = sqlx::query_scalar(
        "SELECT outcome FROM security_audit WHERE event_type='backup.restore' AND actor_id=$1
         ORDER BY id",
    )
    .bind(owner_id)
    .fetch_all(&pool)
    .await?;
    assert_eq!(outcomes, ["failed", "failed", "succeeded"]);
    assert_eq!(titles(&owner, &owned_tasks).await, ["Backed up"]);
    assert_eq!(titles(&owner, &incoming_tasks).await, ["Keep access"]);
    assert_eq!(
        data(&get(&owner, &vendor).await, "title"),
        "Incoming updated"
    );
    let position: (Uuid, Option<Uuid>, i64) = sqlx::query_as(
        "SELECT history, previous_history, restore_seq FROM sealed_spaces WHERE id=$1",
    )
    .bind(owner_id)
    .fetch_one(&pool)
    .await?;
    assert_ne!(position.0, previous_history);
    assert_eq!((position.1, position.2), (Some(previous_history), 0));

    editor.sync().await.expect("revocation is visible");
    assert_eq!(
        try_ask(&editor, "GET", &owned_tasks, "", Value::Null)
            .await
            .status,
        404
    );
    assert!(lies::sealed_in(&pool, group).await.contains(&outgoing));
    assert!(lies::has_key(&pool, incoming_group, owner_id).await);
    assert_ne!(group_key().await?, previous_key);
    assert!(!lies::has_key(&pool, group, editor_id).await);
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM retired_groups")
            .fetch_one(&pool)
            .await?,
        0,
    );

    let session = crate::register(&router, "observer", None).await;
    let (observer, _) = start(&line(&router, &session, false), &session).await;
    for (engine, id) in [(&owner, observer.account()), (&observer, owner.account())] {
        let key = engine.key_of(id).await?.expect("contact key");
        engine.accept_key(id, &key.code, true).await?;
    }
    lies::share(&owner, outgoing, "observer", &observer).await;
    observer.sync().await?;
    assert_eq!(titles(&observer, &owned_tasks).await, ["Backed up"]);
    editor.sync().await?;
    assert_eq!(
        try_ask(&editor, "GET", &owned_tasks, "", Value::Null)
            .await
            .status,
        404
    );
    assert!(!lies::has_key(&pool, group, editor_id).await);
    Ok(())
}
