use std::path::Path;
use std::time::Duration;

use axum::body::Body;
use axum::http::StatusCode;
use axum::http::header::{AUTHORIZATION, CONTENT_LENGTH, CONTENT_TYPE};
use futures_util::{StreamExt, stream};
use milestones_api::LocalAttachments;
use milestones_database::DbPool;
use milestones_database::repositories::{FilePurpose, PgAttachmentRepository};
use tokio::task::JoinSet;
use tokio::time::{sleep, timeout};
use uuid::Uuid;

use crate::attachments::{chunk, part, upload};
use crate::resources::{Client, failure, sessions_with_config};
use crate::{config, data, request, send};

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
    let (router, user, _) = sessions_with_config(pool.clone(), None, config()).await;
    let account = Uuid::parse_str(crate::sharing::account(&user)).unwrap();
    let file = Uuid::now_v7();
    let repo = PgAttachmentRepository::new(pool.clone());
    repo.reserve_upload(account, file, FilePurpose::Attachment, Some(10), 10, 10)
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
        sessions_with_config(pool.clone(), Some((storage, 25_000)), settings).await;
    let owner = Client {
        router: &router,
        token: data(&user, "token"),
    };
    let path = format!(
        "/api/v1/goals/{}/attachments",
        crate::projects::goal(&owner).await
    );
    let mut requests = JoinSet::new();
    for _ in 0..30 {
        let start = part("file", &[1; 7000]);
        let frames = stream::iter([Ok::<_, std::io::Error>(start)]).chain(stream::pending());
        let req = request("POST", &path)
            .header(AUTHORIZATION, format!("Bearer {}", owner.token))
            .header(CONTENT_TYPE, "multipart/form-data; boundary=boundary")
            .header(CONTENT_LENGTH, "10000")
            .body(Body::from_stream(frames))
            .unwrap();
        let app = router.clone();
        requests.spawn(async move { send(&app, req).await });
    }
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
    failure(
        &upload(&owner, &path, "large", &vec![0; 20_001]).await,
        StatusCode::UNPROCESSABLE_ENTITY,
        "ATTACHMENT_QUOTA_EXCEEDED",
    );
    assert_eq!(reserved(&pool).await, (0, 0));
    assert_eq!(
        upload(&owner, &path, "fits", &vec![0; 20_000]).await.status,
        StatusCode::CREATED
    );
    assert_eq!(reserved(&pool).await, (0, 0));
    tokio::fs::remove_dir_all(root).await.unwrap();
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn editors_share_the_owner_quota_and_resuming_does_not_double_charge(pool: DbPool) {
    let (root, storage) = crate::sealed::storage(&pool).await;
    let mut settings = config();
    settings.attachment_owner_max_bytes = Some(6);
    let (router, user, admin) =
        sessions_with_config(pool.clone(), Some((storage, 100)), settings).await;
    let owner = Client {
        router: &router,
        token: data(&user, "token"),
    };
    let editor = Client {
        router: &router,
        token: data(&admin, "token"),
    };
    let goal = format!("/api/v1/goals/{}", crate::projects::goal(&owner).await);
    crate::sharing::join(&owner, &editor, &goal, "root", "editor").await;
    let files = format!("{goal}/attachments");
    let first = chunk(&editor, &files, None, 0, b"abc").await;
    assert_eq!(first.status, StatusCode::NO_CONTENT);
    assert_eq!(reserved(&pool).await, (1, 6));
    failure(
        &upload(&owner, &files, "new", b"x").await,
        StatusCode::UNPROCESSABLE_ENTITY,
        "ATTACHMENT_QUOTA_EXCEEDED",
    );
    let id = first.headers["upload-id"].to_str().unwrap();
    assert_eq!(
        chunk(&editor, &files, Some(id), 3, b"def").await.status,
        StatusCode::CREATED
    );
    assert_eq!(reserved(&pool).await, (0, 0));
    failure(
        &upload(&owner, &files, "new", b"x").await,
        StatusCode::UNPROCESSABLE_ENTITY,
        "ATTACHMENT_QUOTA_EXCEEDED",
    );
    tokio::fs::remove_dir_all(root).await.unwrap();
}
