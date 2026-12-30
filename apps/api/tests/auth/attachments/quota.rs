use std::path::Path;
use std::time::Duration;

use axum::body::Body;
use axum::http::StatusCode;
use axum::http::header::{AUTHORIZATION, CONTENT_LENGTH, CONTENT_TYPE};
use futures_util::{StreamExt, stream};
use milestones_api::LocalAttachments;
use milestones_database::DbPool;
use milestones_database::repositories::PgAttachmentRepository;
use tokio::task::JoinSet;
use tokio::time::{sleep, timeout};
use uuid::Uuid;

use crate::resources::{failure, raw_sessions_with_config};
use crate::sealed::{Device, seal_file};
use crate::{Reply, config, request, send};

fn pending_bytes(root: &Path) -> u64 {
    std::fs::read_dir(root)
        .unwrap()
        .map(Result::unwrap)
        .filter(|file| file.file_name().to_string_lossy().ends_with(".pending"))
        .filter_map(|file| file.metadata().ok().map(|metadata| metadata.len()))
        .sum()
}

async fn reserved(pool: &DbPool) -> (i64, i64) {
    sqlx::query_as("SELECT count(*), COALESCE(sum(byte_size),0)::bigint FROM attachment_uploads")
        .fetch_one(pool)
        .await
        .unwrap()
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn restart_reclaims_an_unpublished_reservation(pool: DbPool) {
    let (root, storage) = crate::sealed::storage(&pool).await;
    let (router, user, _) = raw_sessions_with_config(pool.clone(), None, config()).await;
    let device = Device::new(&router, &user).await;
    let account = Uuid::parse_str(&device.account).unwrap();
    let file = Uuid::now_v7();
    let repo = PgAttachmentRepository::new(pool.clone());
    repo.reserve_upload(account, file, Some(10), 10, 10)
        .await
        .unwrap();
    let partial = root.join(format!("{account}.{file}.pending"));
    tokio::fs::write(&partial, b"partial").await.unwrap();
    drop((router, storage));
    let reopened = LocalAttachments::open(&root, pool.clone()).await.unwrap();
    assert_eq!(reserved(&pool).await, (0, 0));
    assert!(!partial.exists());
    drop(reopened);
    tokio::fs::remove_dir_all(root).await.unwrap();
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn thirty_senders_cannot_fill_disk_or_leak_slots(pool: DbPool) {
    let (root, storage) = crate::sealed::storage(&pool).await;
    let mut settings = config();
    settings.attachment_owner_max_bytes = Some(20_000);
    let (router, user, _) =
        raw_sessions_with_config(pool.clone(), Some((storage, 25_000)), settings).await;
    let owner = Device::new(&router, &user).await;
    let path = owner
        .observed(&format!("/api/v1/sealed/spaces/{}/files", owner.account))
        .await;
    let fixture = |bytes: Vec<u8>| seal_file(&owner.keys, &Uuid::now_v7().to_string(), &bytes);
    let overhead = fixture(vec![0]).len() - 1;
    let mut requests = stalled(&owner, &path, 30);
    timeout(Duration::from_secs(10), async {
        for _ in 0..28 {
            let denied = requests.join_next().await.unwrap().unwrap();
            failure(&denied, StatusCode::TOO_MANY_REQUESTS, "UPLOAD_BUSY");
        }
        while reserved(&pool).await != (2, 20_000) || pending_bytes(&root) == 0 {
            sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    assert!(pending_bytes(&root) <= 20_000);
    requests.shutdown().await;
    timeout(Duration::from_secs(5), async {
        while reserved(&pool).await != (0, 0) || pending_bytes(&root) != 0 {
            sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();

    // No Content-Length. Grow the charge as each frame arrives and release
    // the whole rejected reservation before a retry at the exact limit.
    let rejected =
        upload_after_cancellation(&owner, &path, fixture(vec![0; 20_001 - overhead])).await;
    failure(
        &rejected,
        StatusCode::UNPROCESSABLE_ENTITY,
        "ATTACHMENT_QUOTA_EXCEEDED",
    );
    assert_eq!(reserved(&pool).await, (0, 0));
    assert_eq!(
        upload(&owner, &path, fixture(vec![0; 20_000 - overhead]))
            .await
            .status,
        StatusCode::CREATED
    );
    assert_eq!(reserved(&pool).await, (0, 0));
    tokio::fs::remove_dir_all(root).await.unwrap();
}

async fn upload_after_cancellation(device: &Device<'_>, path: &str, bytes: Vec<u8>) -> Reply {
    timeout(Duration::from_secs(5), async {
        loop {
            let reply = upload(device, path, bytes.clone()).await;
            if reply.status != StatusCode::TOO_MANY_REQUESTS || reply.body["code"] != "UPLOAD_BUSY"
            {
                return reply;
            }
            // Cancellation releases the caller slot after removing its pending file.
            sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("cancelled uploads released their slots")
}

async fn upload(device: &Device<'_>, path: &str, bytes: Vec<u8>) -> Reply {
    let frames = stream::iter(
        bytes
            .chunks(2400)
            .map(|part| Ok::<_, std::io::Error>(part.to_vec()))
            .collect::<Vec<_>>(),
    );
    let req = request("POST", path)
        .header(AUTHORIZATION, format!("Bearer {}", device.client.token))
        .header(CONTENT_TYPE, "application/octet-stream")
        .body(Body::from_stream(frames))
        .unwrap();
    send(device.client.router, req).await
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn editors_share_the_owner_quota_and_stream_growth_does_not_double_charge(pool: DbPool) {
    let (root, storage) = crate::sealed::storage(&pool).await;
    let mut settings = config();
    settings.attachment_owner_max_bytes = Some(10_000);
    let (router, user, admin) =
        raw_sessions_with_config(pool.clone(), Some((storage, 10_000)), settings).await;
    let owner = Device::new(&router, &user).await;
    let editor = Device::new(&router, &admin).await;
    let files = shared(&pool, &owner, &editor).await;
    let editor_path = editor.observed(&files).await;
    let owner_path = owner.observed(&files).await;
    let fixture = |size| seal_file(&owner.keys, &Uuid::now_v7().to_string(), &vec![0; size]);
    let overhead = fixture(1).len() - 1;
    let bytes = fixture(10_000 - overhead);
    assert_eq!(bytes.len(), 10_000);
    assert_eq!(
        upload(&editor, &editor_path, bytes).await.status,
        StatusCode::CREATED
    );
    assert_eq!(reserved(&pool).await, (0, 0));
    failure(
        &upload(&owner, &owner_path, fixture(1)).await,
        StatusCode::UNPROCESSABLE_ENTITY,
        "ATTACHMENT_QUOTA_EXCEEDED",
    );
    tokio::fs::remove_dir_all(root).await.unwrap();
}

fn stalled(sender: &Device<'_>, path: &str, count: usize) -> JoinSet<Reply> {
    let mut requests = JoinSet::new();
    for _ in 0..count {
        let start = seal_file(&sender.keys, &Uuid::now_v7().to_string(), &[1; 7000]);
        let frames = stream::iter([Ok::<_, std::io::Error>(start)]).chain(stream::pending());
        let req = request("POST", path)
            .header(AUTHORIZATION, format!("Bearer {}", sender.client.token))
            .header(CONTENT_TYPE, "application/octet-stream")
            .header(CONTENT_LENGTH, "10000")
            .body(Body::from_stream(frames))
            .unwrap();
        let app = sender.client.router.clone();
        requests.spawn(async move { send(&app, req).await });
    }
    requests
}

async fn shared(pool: &DbPool, owner: &Device<'_>, editor: &Device<'_>) -> String {
    let owner_id = Uuid::parse_str(&owner.account).unwrap();
    let editor_id = Uuid::parse_str(&editor.account).unwrap();
    let group = Uuid::now_v7();
    sqlx::query(
        "INSERT INTO sealed_spaces(id, owner_id, record_id, kind) VALUES ($1,$2,$3,'goal')",
    )
    .bind(group)
    .bind(owner_id)
    .bind(Uuid::now_v7())
    .execute(pool)
    .await
    .unwrap();
    sqlx::query("INSERT INTO sealed_members(space_id, account_id, role, accepted_at) VALUES ($1,$2,'editor',now())")
        .bind(group).bind(editor_id).execute(pool).await.unwrap();

    format!("/api/v1/sealed/spaces/{group}/files")
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn sealed_upload_slots_follow_the_authenticated_editor(pool: DbPool) {
    let (root, storage) = crate::sealed::storage(&pool).await;
    let (router, user, admin) =
        raw_sessions_with_config(pool.clone(), Some((storage, 10_000)), config()).await;
    let owner = Device::new(&router, &user).await;
    let editor = Device::new(&router, &admin).await;
    let files = shared(&pool, &owner, &editor).await;
    let editor_path = editor.observed(&files).await;
    let owner_path = owner.observed(&files).await;
    let mut requests = stalled(&editor, &editor_path, 2);
    let sealed = || seal_file(&owner.keys, &Uuid::now_v7().to_string(), b"new file");
    timeout(Duration::from_secs(10), async {
        while reserved(&pool).await != (2, 20_000) {
            sleep(Duration::from_millis(10)).await;
        }
        failure(
            &upload(&editor, &editor_path, sealed()).await,
            StatusCode::TOO_MANY_REQUESTS,
            "UPLOAD_BUSY",
        );
        assert_eq!(
            upload(&owner, &owner_path, sealed()).await.status,
            StatusCode::CREATED
        );
        requests.shutdown().await;
        while reserved(&pool).await != (0, 0) {
            sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(
            upload(&editor, &editor_path, sealed()).await.status,
            StatusCode::CREATED
        );
    })
    .await
    .expect("a stalled editor cannot block another actor");
    tokio::fs::remove_dir_all(root).await.unwrap();
}
