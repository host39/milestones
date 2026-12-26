use axum::http::StatusCode;
use axum::http::header::{CONTENT_LENGTH, CONTENT_TYPE};
use milestones_core::domains::sealed::MAX_SEALED;
use milestones_database::DbPool;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::resources::{failure, raw_sessions_with_config};
use crate::sealed::{Device, SEALED, done, seal, send_file};
use crate::{config, request};

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn atomic_restore_refuses_oversized_records_before_saving_any(pool: DbPool) {
    let mut settings = config();
    settings.sealed_owner_max_bytes = 1;
    let (router, user, _) = raw_sessions_with_config(pool, None, settings).await;
    let device = Device::new(&router, &user).await;
    let before = device.records(&device.account).await;
    let restore = super::restore_body(&device, "Quota").await;
    let refused = device
        .client
        .write("POST", "/api/v1/sealed/restore", None, restore)
        .await;
    failure(
        &refused,
        StatusCode::UNPROCESSABLE_ENTITY,
        "SEALED_QUOTA_EXCEEDED",
    );
    assert_eq!(device.records(&device.account).await, before);
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn three_readers_page_large_existing_records_and_the_owner_can_reduce_usage(pool: DbPool) {
    const PAGE_BYTES: usize = 4 * 1024 * 1024;

    let mut settings = config();
    settings.sealed_owner_max_bytes = 1024;
    let (router, user, _) = raw_sessions_with_config(pool.clone(), None, settings).await;
    let device = Device::new(&router, &user).await;
    let space = &device.account;
    let id = Uuid::now_v7().to_string();
    let content = seal(
        &device.keys,
        space,
        "goal",
        &id,
        1,
        &json!({"title":"seed"}),
    );
    done(&device.save(json!([{"spaceId":space,"kind":"goal","id":id,"version":1,"content":content,"fileId":null}])).await);

    // Seed above the configured quota to model an operator lowering it.
    let account = Uuid::parse_str(space).unwrap();
    sqlx::query("UPDATE sealed_records SET sealed=repeat('a',$2) WHERE space_id=$1")
        .bind(account)
        .bind(i32::try_from(MAX_SEALED).unwrap())
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO sealed_records(space_id, id, seq, kind, version, kid, sealed)
        SELECT space_id, gen_random_uuid(), n, kind, version, kid,
               CASE WHEN n = 2 THEN repeat('a', $2 - octet_length(sealed) - 2 * octet_length(kid))
                    ELSE sealed END
        FROM sealed_records CROSS JOIN generate_series(2, 6) n WHERE space_id=$1 AND seq=1",
    )
    .bind(account)
    .bind(i32::try_from(PAGE_BYTES + 1).unwrap())
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query("UPDATE sealed_spaces SET seq=6 WHERE id=$1")
        .bind(account)
        .execute(&pool)
        .await
        .unwrap();
    let path = format!("{SEALED}/spaces/{space}/records?after=0&limit=1000");
    let read = || device.client.get(&path);
    let envelope_bytes = |item: &Value| {
        let content = &item["content"];
        content["kid"].as_str().unwrap().len() + content["sealed"].as_str().unwrap().len()
    };
    let (one, two, three) = tokio::join!(read(), read(), read());
    for page in [&one, &two, &three] {
        assert_eq!(page.status, StatusCode::OK);
        let items = page.body["items"].as_array().unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0]["seq"], 1);
        assert_eq!(
            items[0]["content"]["sealed"].as_str().unwrap().len(),
            MAX_SEALED
        );
    }
    let next = device.client.get(&path.replace("after=0", "after=1")).await;
    assert_eq!(next.status, StatusCode::OK);
    assert_eq!(next.body["items"][0]["seq"], 2);
    assert_eq!(
        envelope_bytes(&one.body["items"][0]) + envelope_bytes(&next.body["items"][0]),
        PAGE_BYTES + 1
    );

    sqlx::query("UPDATE sealed_records SET sealed=left(sealed,-1) WHERE space_id=$1 AND seq=2")
        .bind(account)
        .execute(&pool)
        .await
        .unwrap();
    let exact = read().await;
    assert_eq!(exact.status, StatusCode::OK);
    let items = exact.body["items"].as_array().unwrap();
    assert_eq!(items.len(), 2);
    assert_eq!(items[0]["seq"], 1);
    assert_eq!(items[1]["seq"], 2);
    assert_eq!(items.iter().map(envelope_bytes).sum::<usize>(), PAGE_BYTES);
    let after = &items[1]["seq"];
    let next = device
        .client
        .get(&path.replace("after=0", &format!("after={after}")))
        .await;
    assert_eq!(next.status, StatusCode::OK);
    assert_eq!(next.body["items"][0]["seq"], 3);

    let new_id = Uuid::now_v7().to_string();
    let change = |id: &str, version: i64, content: Value| json!([{"spaceId":space,"kind":"goal","id":id,"version":version,"content":content,"fileId":null}]);
    let added = seal(
        &device.keys,
        space,
        "goal",
        &new_id,
        1,
        &json!({"title":"new"}),
    );
    failure(
        &device.save(change(&new_id, 1, added)).await,
        StatusCode::UNPROCESSABLE_ENTITY,
        "SEALED_QUOTA_EXCEEDED",
    );
    let shorter = seal(
        &device.keys,
        space,
        "goal",
        &id,
        2,
        &json!({"title":"short"}),
    );
    done(&device.save(change(&id, 2, shorter)).await);
    let marker = seal(&device.keys, space, "goal", &id, 3, &Value::Null);
    let mut removal = change(&id, 3, marker);
    removal[0]["removed"] = json!(true);
    done(&device.save(removal).await);
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn sealed_files_reserve_their_announced_size_before_polling_the_body(pool: DbPool) {
    let (root, storage) = crate::sealed::storage(&pool).await;
    let mut settings = config();
    settings.attachment_owner_max_bytes = Some(8);
    let (router, user, _) =
        raw_sessions_with_config(pool.clone(), Some((storage, 100)), settings).await;
    let device = Device::new(&router, &user).await;
    let path = device
        .observed(&format!("{SEALED}/spaces/{}/files", device.account))
        .await;
    let held = device
        .client
        .headers_only(
            request("POST", &path)
                .header(CONTENT_TYPE, "application/octet-stream")
                .header(CONTENT_LENGTH, "8"),
        )
        .await;
    let owner: Uuid = device.account.parse().expect("account ID");
    let bytes: i64 =
        sqlx::query_scalar("SELECT byte_size FROM attachment_uploads WHERE owner_id=$1")
            .bind(owner)
            .fetch_one(&pool)
            .await
            .expect("the owner's reservation exists before the body is polled");
    assert_eq!(bytes, 8);
    failure(
        &send_file(&device.client, &path, b"RSF1data").await,
        StatusCode::UNPROCESSABLE_ENTITY,
        "ATTACHMENT_QUOTA_EXCEEDED",
    );
    drop(held);
    drop(router);
    tokio::fs::remove_dir_all(root).await.unwrap();
}
