use milestones_device::Store;

use super::*;

// The compact rows exceed 16 MiB. Fully indenting every activity flag would
// also exceed the 64 MiB import limit. The export must preserve every revision.
#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn full_history_at_the_row_limit_restores_into_an_empty_store(
    pool: DbPool,
) -> Result<(), BoxError> {
    migrate::prepare(&pool, true).await?;
    let root = tempfile::tempdir()?;
    let storage = Arc::new(LocalAttachments::open(&root.path().join("files"), pool.clone()).await?);
    let (router, user, _) =
        sessions_with_storage(pool.clone(), Some((storage.clone(), 1024))).await;
    let owner = Client {
        router: &router,
        token: data(&user, "token"),
    };
    let goal = Uuid::parse_str(&crate::projects::goal(&owner).await)?;
    let seeded = sqlx::query(
        "WITH changed AS (
            UPDATE records SET revision=99999, updated_at=created_at+99998
            WHERE id=$1 AND kind='goal' AND revision=1 RETURNING owner_id, id, created_at
         )
         INSERT INTO record_activity (owner_id, record_id, kind, user_id, revision, occurred_at, title)
         SELECT owner_id, id, 'goal', owner_id, n, created_at+n-1, true
         FROM changed CROSS JOIN generate_series(2, 99999) n",
    )
    .bind(goal)
    .execute(&pool)
    .await?;
    assert_eq!(seeded.rows_affected(), 99_998);
    let queued = owner.write("POST", PATH, None, json!({})).await;
    assert_eq!(queued.status, StatusCode::ACCEPTED);
    let path = queued.headers[LOCATION].to_str()?;
    wait_for_export(
        pool,
        storage,
        &owner,
        path,
        "ready",
        Duration::from_secs(280),
    )
    .await?;
    let request = request("GET", &format!("{path}/download"))
        .header(AUTHORIZATION, format!("Bearer {}", owner.token))
        .body(Body::empty())?;
    let response = router.oneshot(request).await?;
    assert_eq!(response.status(), StatusCode::OK);
    let bytes = response.into_body().collect().await?.to_bytes();
    {
        let mut zip = ZipArchive::new(Cursor::new(&bytes[..]))?;
        let mut json = zip.by_name("data.json")?;
        assert!(json.size() > 16 * 1024 * 1024 && json.size() <= 64 * 1024 * 1024);
        let mut prefix = [0; 5];
        json.read_exact(&mut prefix)?;
        assert_eq!(&prefix, b"{\n  \"");
    }

    let destination = Uuid::now_v7();
    let (preview, plan) =
        milestones_backup::merge::plan(Cursor::new(bytes), destination, |_, _| {
            panic!("this account has no attachments")
        })
        .expect("the published ZIP passes the import planner");
    assert_eq!(preview.goals, 1);
    assert_eq!(plan.data().history.len(), 99_999);
    let store = Store::default();
    store.restore(&plan, &Default::default(), false)?;
    assert!(store.has("goal", goal));
    assert_eq!(store.placed().len(), 100_000);
    Ok(())
}
