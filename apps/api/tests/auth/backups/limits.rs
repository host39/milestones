use milestones_backup::Writer;
use milestones_client::BackupChoice;
use milestones_core::MAX_BACKUP_ROWS;
use milestones_device::Store;

use std::io::{Cursor, Read};

use milestones_core::BoxError;
use milestones_database::DbPool;
use serde_json::json;
use uuid::Uuid;
use zip::ZipArchive;

use crate::backups::replace::rows;
use crate::encrypted::{create, line, start};

// The compact rows exceed 16 MiB. Fully indenting every activity flag would
// also exceed the 64 MiB import limit. The export must preserve every revision.
#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn full_history_at_the_row_limit_restores_into_an_empty_store(
    pool: DbPool,
) -> Result<(), BoxError> {
    let (router, user, _) = crate::resources::raw_sessions(pool).await;
    let (owner, _) = start(&line(&router, &user, false), &user).await;
    let id = create(&owner, "/api/v1/goals", json!({"title":"History"})).await;
    let goal = id.parse::<Uuid>()?;
    let sample = owner
        .back_up(
            &BackupChoice {
                projects: None,
                include_attachments: true,
            },
            None,
        )
        .await
        .expect("seed archive");
    let sample = rows(&sample)?;
    let mut record = sample["goals"][0].clone();
    // The exported ZIP has RFC 3339 timestamps. The writer takes microseconds.
    let created: jiff::Timestamp = record["createdAt"].as_str().expect("timestamp").parse()?;
    let occurred = created.as_microsecond();
    record["createdAt"] = json!(occurred);
    let revisions = i64::try_from(MAX_BACKUP_ROWS - 1)?;
    record["revision"] = json!(revisions.to_string());
    record["updatedAt"] = json!(occurred + revisions - 1);
    let mut activity = sample["activity"][0].clone();
    let entries =
        std::iter::once(Ok(("goals", record.to_string()))).chain((1..=revisions).map(|revision| {
            activity["revision"] = json!(revision.to_string());
            activity["occurredAt"] = json!(occurred + revision - 1);
            Ok(("activity", activity.to_string()))
        }));
    let bytes = Writer::new(Cursor::new(Vec::new()))
        .finish_rows(entries, None, true)?
        .into_inner();
    {
        let mut zip = ZipArchive::new(Cursor::new(&bytes))?;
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
        .expect("the device ZIP passes the import planner");
    assert_eq!(preview.goals, 1);
    assert_eq!(plan.data().history.len(), MAX_BACKUP_ROWS - 1);
    let store = Store::default();
    store.restore(&plan, &Default::default(), false, false)?;
    assert!(store.has("goal", goal));
    assert_eq!(store.placed().len(), MAX_BACKUP_ROWS);
    let exported = store.back_up(destination, None, true)?;
    assert_eq!(exported.rows["activity"].len(), MAX_BACKUP_ROWS - 1);
    Ok(())
}
