use std::os::unix::fs::{PermissionsExt, symlink};
use tokio::fs;

use super::*;
use crate::helpers::testing::config;

#[tokio::test]
async fn registry_protects_active_writes_and_database_errors_preserve_bytes() {
    let root = std::env::temp_dir().join(Uuid::now_v7().to_string());
    let pool = milestones_database::create_pool(&config().db);
    let repo = Arc::new(PgAttachmentRepository::new(pool.clone()));
    let identity = Uuid::now_v7();
    let storage = LocalAttachments::bind(&root, identity, repo.clone())
        .await
        .expect("lock");
    assert!(
        LocalAttachments::bind(&root, identity, repo.clone())
            .await
            .is_err()
    );
    let owner = Uuid::new_v4();
    let (upload, mut file) = storage.begin(owner).await.expect("new file");
    let name = format!("{owner}.{}.pending", upload.id);
    let path = root.join(&name);
    assert_eq!(
        fs::metadata(&path)
            .await
            .expect("file")
            .permissions()
            .mode()
            & 0o777,
        0o600
    );
    file.write_all(b"data").await.expect("write");
    upload.sync(file).await.expect("sync");
    assert_eq!(
        directory::create(&storage.directory, &name)
            .expect_err("no clobber")
            .kind(),
        ErrorKind::AlreadyExists
    );
    let guard = Arc::new(storage.reconciliation.clone().lock_owned().await);
    storage
        .reconcile_files(guard)
        .await
        .expect("active file skipped");
    assert_eq!(fs::read(&path).await.expect("active bytes"), b"data");
    drop(upload);
    pool.close().await;
    assert!(storage.reconcile().await.is_err());
    assert_eq!(fs::read(&path).await.expect("retained"), b"data");
    drop(storage);
    let restarted = LocalAttachments::bind(&root, identity, repo)
        .await
        .expect("released");
    drop(restarted);
    fs::remove_file(root.join(".milestones"))
        .await
        .expect("identity");
    fs::remove_file(path).await.expect("test file");
    fs::remove_dir(root).await.expect("test directory");
}

#[tokio::test]
async fn refuses_symlinked_or_public_directories_and_preserves_existing_permissions() {
    let root = std::env::temp_dir().join(Uuid::now_v7().to_string());
    let alias = root.with_extension("alias");
    let pool = milestones_database::create_pool(&config().db);
    let repo = Arc::new(PgAttachmentRepository::new(pool.clone()));
    let identity = Uuid::now_v7();
    fs::create_dir(&root).await.expect("directory");
    fs::set_permissions(&root, std::fs::Permissions::from_mode(0o755))
        .await
        .expect("mode");
    assert!(
        LocalAttachments::bind(&root, identity, repo.clone())
            .await
            .is_err()
    );
    assert_eq!(
        fs::metadata(&root)
            .await
            .expect("root")
            .permissions()
            .mode()
            & 0o777,
        0o755
    );
    fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700))
        .await
        .expect("mode");
    symlink(&root, &alias).expect("alias");
    assert!(
        LocalAttachments::bind(&alias, identity, repo)
            .await
            .is_err()
    );
    fs::remove_file(alias).await.expect("test alias");
    fs::remove_dir(root).await.expect("test directory");
}

#[tokio::test]
async fn directory_replacement_cannot_redirect_uploads_or_cleanup() {
    let root = std::env::temp_dir().join(Uuid::now_v7().to_string());
    let original = root.with_extension("original");
    let repo = Arc::new(PgAttachmentRepository::new(
        milestones_database::create_pool(&config().db),
    ));
    let identity = Uuid::now_v7();
    let storage = LocalAttachments::bind(&root, identity, repo.clone())
        .await
        .expect("lock");
    fs::rename(&root, &original).await.expect("move directory");
    fs::create_dir(&root).await.expect("replacement directory");
    let owner = Uuid::new_v4();
    let (upload, mut file) = storage.begin(owner).await.expect("new file");
    let name = format!("{owner}.{}", upload.id);
    file.write_all(b"data").await.expect("write");
    upload.sync(file).await.expect("sync");
    fs::write(root.join(&name), b"unrelated")
        .await
        .expect("replacement");
    upload.publish().await.expect("promote in original");
    assert_eq!(fs::read(original.join(&name)).await.expect("file"), b"data");
    directory::remove(&storage.directory, &name).expect("unlink in original");
    drop(storage);
    assert_eq!(
        fs::read(root.join(&name)).await.expect("other file"),
        b"unrelated"
    );
    fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700))
        .await
        .expect("private");
    assert!(LocalAttachments::bind(&root, identity, repo).await.is_err());
    fs::remove_file(root.join(&name)).await.expect("other file");
    fs::remove_dir(root).await.expect("replacement");
    fs::remove_file(original.join(".milestones"))
        .await
        .expect("identity");
    fs::remove_dir(original).await.expect("original");
}

#[test]
fn only_incomplete_pending_root_markers_are_replaced() -> io::Result<()> {
    let root = std::env::temp_dir().join(Uuid::now_v7().to_string());
    let directory = directory::lock(&root, Uuid::now_v7())?;
    let pending = root.join(".milestones-root.pending");
    let marker = root.join(".milestones-root");
    std::fs::write(&pending, [7; 17])?;
    assert!(root_marker(&directory).is_err());
    assert_eq!(std::fs::read(&pending)?, [7; 17]);
    std::fs::write(&pending, [7; 8])?;
    let id = root_marker(&directory)?;
    assert_eq!(root_marker(&directory)?, id);
    assert!(!pending.exists());
    std::fs::write(&marker, [7; 8])?;
    assert!(root_marker(&directory).is_err());
    assert_eq!(std::fs::read(&marker)?, [7; 8]);
    drop(directory);
    std::fs::remove_dir_all(root)
}

#[test]
fn pending_uploads_hold_their_slots_while_resuming() {
    let slots = Arc::default();
    let owner = Uuid::new_v4();
    let first = UploadSlot::reserve(&slots, owner).unwrap();
    let second = UploadSlot::reserve(&slots, owner).unwrap();
    let mut pending = vec![first, second];
    let resuming = pending.pop().unwrap();
    assert!(UploadSlot::reserve(&slots, owner).is_none());
    for _ in 2..16 {
        pending.push(UploadSlot::reserve(&slots, Uuid::new_v4()).unwrap());
    }
    assert!(UploadSlot::reserve(&slots, Uuid::new_v4()).is_none());
    drop(resuming);
    assert!(UploadSlot::reserve(&slots, owner).is_some());
}
