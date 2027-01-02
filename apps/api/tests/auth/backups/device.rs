//! Backups that a device writes and restores for an encrypted account. They are the same archives
//! as those of the server.

use std::collections::BTreeSet;
use std::sync::Arc;

use axum::{Router, http::StatusCode};
use milestones_api::LocalAttachments;
use milestones_client::{BackupChoice, Call, Engine, Payload};
use milestones_core::{
    Attachment, AttachmentFields, AttachmentTarget, BoxError, LabelAssignment, Record, WorkFields,
    WorkHeader, WorkParent, WorkScope,
};
use milestones_database::{DbPool, operations::migrate};
use milestones_device::rows::{AttachmentRow, WorkRow};
use rsauth::vault::{Keys, OsRandom};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::backups::merge::independent;
use crate::backups::replace::rows;
use crate::backups::{IMAGE, PASSPHRASE, put_photo};
use crate::encrypted::{Line, ask, code, create, line, me, start, titles};
use crate::resources::{Client, failure, raw_sessions_with_storage};
use crate::sealed::{seal, seal_file, send_file, tables_with};
use crate::{data, register};

const EVERYTHING: BackupChoice = BackupChoice {
    projects: None,
    include_attachments: true,
};
const GOALS: &str = "/api/v1/goals";

/// A device that still writes to the account space, before goals and projects got their own keys.
struct LegacyDevice<'a> {
    client: Client<'a>,
    keys: &'a Keys,
    owner: Uuid,
    history: Uuid,
}

impl<'a> LegacyDevice<'a> {
    async fn open(router: &'a Router, user: &'a Value, keys: &'a Keys) -> Self {
        let client = Client {
            router,
            token: data(user, "token"),
        };
        let owner = me(user).id;
        let spaces = client.get("/api/v1/sealed/spaces").await;
        let account = spaces.body["data"]["spaces"]
            .as_array()
            .expect("spaces")
            .iter()
            .find(|space| space["id"] == json!(owner))
            .expect("account");
        let history = account["history"]
            .as_str()
            .expect("history")
            .parse()
            .expect("history ID");
        Self {
            client,
            keys,
            owner,
            history,
        }
    }

    async fn save(&self, (kind, id): (&str, Uuid), row: Value, file: Option<Uuid>) {
        let content = seal(
            self.keys,
            &self.owner.to_string(),
            kind,
            &id.to_string(),
            1,
            &row,
        );
        let change = json!({
            "spaceId": self.owner, "history": self.history, "kind": kind, "id": id,
            "version": 1, "content": content, "fileId": file
        });
        let saved = self
            .client
            .write(
                "POST",
                "/api/v1/sealed/changes",
                None,
                json!({"changes":[change]}),
            )
            .await;
        assert_eq!(saved.status, StatusCode::OK, "{}", saved.body);
    }

    async fn upload(&self, goal: Uuid) -> Result<Attachment, BoxError> {
        let record = Record::new(self.owner, None, jiff::Timestamp::UNIX_EPOCH)?;
        let bytes = b"late file";
        let keys = Keys::generate(&mut OsRandom);
        let sealed = seal_file(&keys, &record.id().to_string(), bytes);
        let path = format!(
            "/api/v1/sealed/spaces/{}/files?accountHistory={}",
            self.owner, self.history
        );
        let uploaded = send_file(&self.client, &path, &sealed).await;
        assert_eq!(uploaded.status, StatusCode::CREATED, "{}", uploaded.body);
        let file = data(&uploaded.body, "id").parse()?;
        let fields = AttachmentFields {
            file_name: "late.txt".to_owned(),
            media_type: "text/plain".to_owned(),
            byte_size: bytes.len().try_into()?,
        };
        let item = Attachment::restore_stored(record, AttachmentTarget::Goal(goal), fields, file)?;
        let row = AttachmentRow {
            item,
            key: Some(keys.export().to_string()),
        };
        self.save(("attachment", record.id()), json!(row), Some(file))
            .await;
        Ok(row.item)
    }
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn a_damaged_project_yields_a_merge_only_archive(pool: DbPool) -> Result<(), BoxError> {
    migrate::prepare(&pool, true).await?;
    let (_folder, storage) = crate::sealed::storage(&pool).await;
    let (router, user, admin) =
        raw_sessions_with_storage(pool.clone(), Some((storage, 1 << 20))).await;
    let source = line(&router, &user, false);
    let (engine, keys) = start(&source, &user).await;
    let projects = "/api/v1/projects";
    let lost = create(&engine, projects, json!({"title":"Beds"})).await;
    let kept = create(&engine, projects, json!({"title":"Paths"})).await;
    let token = engine
        .preview_backup(written(&engine).await, None)
        .await
        .expect("full backup")
        .replacement_token
        .expect("full");
    let changed = sqlx::query(
        "UPDATE sealed_records a SET sealed=b.sealed FROM sealed_records b
        WHERE a.kind='project' AND b.kind='project' AND a.id=$1 AND b.id=$2",
    )
    .bind(Uuid::parse_str(&lost)?)
    .bind(Uuid::parse_str(&kept)?)
    .execute(&pool)
    .await?;
    assert_eq!(changed.rows_affected(), 1);
    let fresh = Engine::open(line(&router, &user, false), me(&user), keys, None)
        .await
        .expect("unaffected project still opens");
    let (archive, omissions) = fresh.back_up_with_omissions(&EVERYTHING, None).await?;
    let partial = fresh
        .preview_backup(archive.clone(), None)
        .await
        .expect("preview");
    assert_eq!(partial.projects, 1);
    assert_eq!(omissions, partial.omissions);
    assert_eq!(
        partial.omissions,
        Some(vec![format!("1 missing (project), first ID {lost}")])
    );
    assert!(partial.replacement_token.is_none());
    let rejected = fresh
        .restore_backup(archive.clone(), None, Some(token.clone()))
        .await;
    assert_eq!(code(rejected), "FULL_BACKUP_REQUIRED");
    let (destination, _) = start(&line(&router, &admin, false), &admin).await;
    let shown = destination
        .preview_backup(archive.clone(), None)
        .await
        .expect("preview");
    assert_eq!(shown.omissions, partial.omissions);
    assert!(shown.replacement_token.is_none());
    let rejected = destination
        .restore_backup(archive.clone(), None, Some(token))
        .await;
    assert_eq!(code(rejected), "FULL_BACKUP_REQUIRED");
    let overlapping = destination
        .restore_backup(archive.clone(), None, None)
        .await;
    assert_eq!(code(overlapping), "RECORD_ID_RESERVED");
    let (archive, independent) = independent(&archive, |_| {})?;
    destination
        .restore_backup(archive, None, None)
        .await
        .expect("merged");
    let projects = read(&destination, projects).await;
    assert_eq!(projects["items"].as_array().expect("projects").len(), 1);
    assert_eq!(projects["items"][0]["id"], independent["projects"][0]["id"]);
    Ok(())
}

async fn written(engine: &Engine<Line>) -> Vec<u8> {
    let backup = engine.back_up(&EVERYTHING, None).await;
    backup.expect("the backup is written")
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn a_damaged_project_with_tasks_keeps_the_healthy_project_and_task(
    pool: DbPool,
) -> Result<(), BoxError> {
    let (router, user, admin) = raw_sessions_with_storage(pool.clone(), None).await;
    let (source, keys) = start(&line(&router, &user, false), &user).await;
    let projects = "/api/v1/projects";
    let lost = create(&source, projects, json!({"title":"Beds"})).await;
    let kept = create(&source, projects, json!({"title":"Paths"})).await;
    let healthy_tasks = format!("{projects}/{kept}/tasks");
    ask(
        &source,
        "POST",
        &healthy_tasks,
        "1",
        json!({"title":"Sweep"}),
    )
    .await;
    let legacy = LegacyDevice::open(&router, &user, &keys).await;
    let record = Record::new(legacy.owner, None, jiff::Timestamp::UNIX_EPOCH)?;
    let task = record.id();
    let row = WorkRow {
        parent: WorkParent::Project(lost.parse()?),
        item: WorkHeader::new(
            record,
            WorkFields {
                title: "Plant".to_owned(),
                ..WorkFields::default()
            },
        )?,
        values: Default::default(),
        ranks: Default::default(),
    };
    // A project that fails to open isolates its whole space. A task in the
    // account space still opens and must have its own omission in the archive.
    legacy.save(("work", task), json!(row), None).await;
    let changed = sqlx::query(
        "UPDATE sealed_records a SET sealed=b.sealed FROM sealed_records b
        WHERE a.kind='project' AND b.kind='project' AND a.id=$1 AND b.id=$2",
    )
    .bind(Uuid::parse_str(&lost)?)
    .bind(Uuid::parse_str(&kept)?)
    .execute(&pool)
    .await?;
    assert_eq!(changed.rows_affected(), 1);

    let fresh = Engine::open(line(&router, &user, false), me(&user), keys, None).await?;
    assert_eq!(
        code(
            fresh
                .back_up_for_assistant(Some(&[Uuid::parse_str(&kept)?]), true, None)
                .await
        ),
        "FULL_ACCOUNT_REQUIRED"
    );

    assert_eq!(
        code(fresh.back_up_for_assistant(None, true, None).await),
        "FULL_ACCOUNT_REQUIRED"
    );
    assert!(!fresh.current_backup_scope(None).await?.1);

    let archive = written(&fresh).await;
    let preview = fresh.preview_backup(archive.clone(), None).await?;
    assert_eq!((preview.projects, preview.tasks), (1, 1));
    assert_eq!(
        preview.omissions,
        Some(vec![
            format!("1 missing (project), first ID {lost}"),
            format!("1 work item with missing data, first ID {task}"),
        ])
    );
    assert!(preview.replacement_token.is_none());
    let (destination, _) = start(&line(&router, &admin, false), &admin).await;
    transfer(&destination, archive).await;
    let restored = read(&destination, projects).await;
    assert_eq!(restored["items"].as_array().expect("projects").len(), 1);
    assert_eq!(restored["items"][0]["title"], "Paths");
    let restored_id = restored["items"][0]["id"].as_str().expect("project ID");
    assert_eq!(
        titles(&destination, &format!("{projects}/{restored_id}/tasks")).await,
        ["Sweep"]
    );
    Ok(())
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn a_damaged_task_keeps_its_subtask_on_the_source_and_exports_other_work(
    pool: DbPool,
) -> Result<(), BoxError> {
    migrate::prepare(&pool, true).await?;
    let (_folder, storage) = crate::sealed::storage(&pool).await;
    let (router, user, admin) =
        raw_sessions_with_storage(pool.clone(), Some((storage, 1 << 20))).await;
    let (source, keys) = start(&line(&router, &user, false), &user).await;
    let projects = "/api/v1/projects";
    let project = create(&source, projects, json!({"title":"Beds"})).await;
    let tasks = format!("{projects}/{project}/tasks");
    let parent = ask(&source, "POST", &tasks, "1", json!({"title":"Plant"})).await;
    let parent = Uuid::parse_str(data(&parent, "id"))?;
    let kept = ask(&source, "POST", &tasks, "2", json!({"title":"Water"})).await;
    let kept = Uuid::parse_str(data(&kept, "id"))?;
    let subtasks = format!("{tasks}/{parent}/subtasks");
    let child = ask(&source, "POST", &subtasks, "1", json!({"title":"Sow"})).await;
    let child = Uuid::parse_str(data(&child, "id"))?;
    let child_path = format!("{subtasks}/{child}");
    let deleted = ask(&source, "POST", &subtasks, "2", json!({"title":"Old plan"})).await;
    let deleted = Uuid::parse_str(data(&deleted, "id"))?;
    ask(
        &source,
        "DELETE",
        &format!("{subtasks}/{deleted}"),
        "1",
        Value::Null,
    )
    .await;
    ask(
        &source,
        "POST",
        &format!("{child_path}/links"),
        "1",
        json!({"app":"habits","server":"https://peer.example","id":"sow"}),
    )
    .await;
    let label = create(
        &source,
        "/api/v1/labels",
        json!({"name":"Seeds","color":[0,1,2]}),
    )
    .await;
    let assignment = create(
        &source,
        &format!("{child_path}/label-assignments"),
        json!({"labelId":label}),
    )
    .await;
    let dependency = create(
        &source,
        "/api/v1/dependencies",
        json!({
            "blocker":{"kind":"subtask","projectId":project,"taskId":parent,"subtaskId":child},
            "blocked":{"kind":"task","projectId":project,"taskId":kept},
        }),
    )
    .await;
    let attachment = put_photo(
        &source,
        &format!("{child_path}/attachments"),
        "photo.png",
        IMAGE,
    )
    .await;
    let (_, attachment_id) = attachment.rsplit_once('/').expect("attachment ID");
    let original: String =
        sqlx::query_scalar("SELECT sealed FROM sealed_records WHERE kind='work' AND id=$1")
            .bind(parent)
            .fetch_one(&pool)
            .await?;
    let changed = sqlx::query(
        "UPDATE sealed_records a SET sealed=b.sealed FROM sealed_records b
        WHERE a.kind='work' AND b.kind='work' AND a.id=$1 AND b.id=$2",
    )
    .bind(parent)
    .bind(kept)
    .execute(&pool)
    .await?;
    assert_eq!(changed.rows_affected(), 1);

    let fresh = Engine::open(line(&router, &user, false), me(&user), keys.clone(), None).await?;
    assert_eq!(titles(&fresh, &tasks).await, ["Water"]);
    let selection = BackupChoice {
        projects: Some([Uuid::parse_str(&project)?].into()),
        include_attachments: true,
    };
    assert_eq!(
        code(fresh.back_up(&selection, None).await),
        "BACKUP_INCOMPLETE"
    );
    let (archive, omissions) = fresh.back_up_with_omissions(&EVERYTHING, None).await?;
    let preview = fresh.preview_backup(archive.clone(), None).await?;
    assert_eq!(
        (
            preview.projects,
            preview.tasks,
            preview.subtasks,
            preview.attachments
        ),
        (1, 1, 0, 0)
    );
    assert_eq!(omissions, preview.omissions);
    assert_eq!(
        preview.omissions,
        Some(vec![
            format!(
                "3 work items with missing data, first ID {}",
                parent.min(child).min(deleted)
            ),
            format!("1 missing (work links), first ID {child}"),
            format!("1 missing (label assignment), first ID {assignment}"),
            format!("1 missing (dependency), first ID {dependency}"),
            format!("1 missing (attachment), first ID {attachment_id}"),
        ])
    );
    assert!(preview.replacement_token.is_none());
    let assistant = fresh.back_up_for_assistant(None, true, None).await?;
    let connector_preview = fresh.preview_backup(assistant.file, None).await?;
    assert_eq!(connector_preview.omissions, preview.omissions);
    assert!(connector_preview.replacement_token.is_none());
    let (destination, _) = start(&line(&router, &admin, false), &admin).await;
    transfer(&destination, archive).await;
    let restored = read(&destination, projects).await;
    let restored_id = restored["items"][0]["id"].as_str().expect("project ID");
    assert_eq!(
        titles(&destination, &format!("{projects}/{restored_id}/tasks")).await,
        ["Water"]
    );

    let repaired = sqlx::query("UPDATE sealed_records SET sealed=$1 WHERE kind='work' AND id=$2")
        .bind(original)
        .bind(parent)
        .execute(&pool)
        .await?;
    assert_eq!(repaired.rows_affected(), 1);
    let recovered = Engine::open(line(&router, &user, false), me(&user), keys, None).await?;
    assert_eq!(titles(&recovered, &subtasks).await, ["Sow"]);
    check_file(&recovered, &attachment).await;
    Ok(())
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn a_missing_attachment_keeps_its_metadata_and_exports_healthy_files(
    pool: DbPool,
) -> Result<(), BoxError> {
    migrate::prepare(&pool, true).await?;
    let folder = tempfile::tempdir()?;
    let directory = folder.path().join("files");
    let storage = LocalAttachments::open(&directory, pool.clone()).await?;
    let (router, user, admin) =
        raw_sessions_with_storage(pool.clone(), Some((Arc::new(storage), 1 << 20))).await;
    let (source, _) = start(&line(&router, &user, false), &user).await;
    let goal = create(&source, GOALS, json!({"title":"Summer"})).await;
    let files = format!("{GOALS}/{goal}/attachments");
    let missing = put_photo(&source, &files, "lost.png", IMAGE).await;
    let kept = put_photo(&source, &files, "photo.png", IMAGE).await;
    check_file(&source, &kept).await;
    assert_eq!(source.download(&missing).await?.bytes, IMAGE);
    let (_, attachment) = missing.rsplit_once('/').expect("attachment ID");
    let attachment = Uuid::parse_str(attachment)?;
    let account = me(&user).id;
    let space = Uuid::parse_str(&goal)?;
    let inspect = async || {
        sqlx::query_as::<_, (Uuid, i64, i64, String)>(
            "SELECT file_id, version, seq, sealed FROM sealed_records
             WHERE space_id=$1 AND kind='attachment' AND id=$2 AND NOT removed",
        )
        .bind(space)
        .bind(attachment)
        .fetch_one(&pool)
        .await
    };
    let before = inspect().await?;
    let file = directory.join(format!("{account}.{}", before.0));
    let known = format!("/api/v1/sealed/files/{}", before.0);
    let unknown = format!("/api/v1/sealed/files/{}", Uuid::now_v7());
    let cipher = tokio::fs::read(&file).await?;
    tokio::fs::write(&file, &cipher[..1]).await?;
    assert_eq!(
        code(source.back_up(&EVERYTHING, None).await),
        "INTERNAL_ERROR"
    );
    let mut damaged = cipher;
    let last = damaged.last_mut().expect("sealed bytes");
    *last ^= 1;
    tokio::fs::write(&file, damaged).await?;
    assert_eq!(
        code(source.back_up(&EVERYTHING, None).await),
        "ENCRYPTION_FAILED"
    );
    tokio::fs::remove_file(&file).await?;

    let (archive, omissions) = source.back_up_with_omissions(&EVERYTHING, None).await?;
    let preview = source.preview_backup(archive.clone(), None).await?;
    assert_eq!((preview.goals, preview.attachments), (1, 1));
    assert!(preview.replacement_token.is_none());
    assert_eq!(omissions, preview.omissions);
    assert_eq!(
        preview.omissions,
        Some(vec![format!(
            "1 missing (attachment), first ID {attachment}"
        )])
    );
    assert_eq!(inspect().await?, before);
    assert_eq!(code(source.download(&missing).await), "FILE_MISSING");
    for path in [&known, &unknown] {
        let reply = crate::read(&router, path, Some(data(&admin, "token"))).await;
        failure(&reply, StatusCode::NOT_FOUND, "ENTITY_NOT_FOUND");
    }
    let (destination, _) = start(&line(&router, &admin, false), &admin).await;
    transfer(&destination, archive).await;
    check_restored_goal(&destination).await;
    Ok(())
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn crossed_links_converge_and_restore_on_another_device(
    pool: DbPool,
) -> Result<(), BoxError> {
    let (router, user, admin) = raw_sessions_with_storage(pool, None).await;
    let (first, keys) = start(&line(&router, &user, false), &user).await;
    let projects = "/api/v1/projects";
    let labels = "/api/v1/labels";
    let edges = "/api/v1/dependencies";
    let a = create(&first, projects, json!({"title":"Beds"})).await;
    let b = create(&first, projects, json!({"title":"Paths"})).await;
    let c = create(&first, projects, json!({"title":"Pond"})).await;
    let tasks = format!("{projects}/{a}/tasks");
    let task = ask(&first, "POST", &tasks, "1", json!({"title":"Plant"})).await;
    let task_id = data(&task, "id");
    let task = format!("{tasks}/{task_id}");
    let links = format!("{task}/label-assignments");
    let named = |name| json!({"name":name, "color":[0,1,2]});
    let kept = create(&first, labels, named("Keep")).await;
    let gone = create(&first, labels, named("Remove")).await;
    let second = Engine::open(line(&router, &user, false), me(&user), keys.clone(), None)
        .await
        .expect("second device");
    let link = |id: &str| json!({"labelId":id});
    let edge = |from: &str, to: &str| {
        json!({
            "blocker":{"kind":"project","projectId":from},
            "blocked":{"kind":"project","projectId":to}
        })
    };

    let left = create(&first, &links, link(&kept)).await;
    let duplicate = second
        .request(Call {
            method: "POST".to_owned(),
            path: links.clone(),
            headers: Vec::new(),
            payload: Payload::Json(link(&kept).to_string()),
        })
        .await;
    assert_eq!(duplicate.code(), Some("DUPLICATE_ASSIGNMENT"));

    // A device writing account records can still cross the project write.
    let legacy = LegacyDevice::open(&router, &user, &keys).await;
    let record = Record::new(legacy.owner, None, jiff::Timestamp::UNIX_EPOCH)?;
    let scope = WorkScope {
        parent: WorkParent::Project(a.parse()?),
        item_id: task_id.parse()?,
    };
    let assignment = LabelAssignment::new(record, scope, kept.parse()?);
    let right = record.id().to_string();
    legacy
        .save(("label_assignment", record.id()), json!(assignment), None)
        .await;
    ask(
        &first,
        "DELETE",
        &format!("{labels}/{gone}"),
        "1",
        Value::Null,
    )
    .await;
    create(&second, &links, link(&gone)).await;
    let one = create(&first, edges, edge(&a, &b)).await;
    let two = create(&second, edges, edge(&a, &b)).await;
    let forward = create(&first, edges, edge(&b, &c)).await;
    let reverse = create(&second, edges, edge(&c, &b)).await;
    // First comes the duplicate A -> B. Starting there visits B -> C before C -> B.
    let mut expected = [one.min(two), forward];
    expected.sort();
    assert!(!expected.contains(&reverse));
    second.sync().await.expect("repair");
    first.sync().await.expect("follow repair");
    let archive = written(&first).await;
    let result = rows(&archive)?;
    assert_eq!(rows(&written(&second).await)?, result);
    assert_eq!(result["labelAssignments"].as_array().unwrap().len(), 1);
    assert_eq!(result["labelAssignments"][0]["id"], left.min(right));
    let ids: Vec<_> = result["dependencies"]
        .as_array()
        .unwrap()
        .iter()
        .map(|edge| edge["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, expected);
    let (archive, expected) = independent(&archive, |_| {})?;
    let (destination, _) = start(&line(&router, &admin, false), &admin).await;
    destination
        .restore_backup(archive, None, None)
        .await
        .expect("restored");
    assert_eq!(rows(&written(&destination).await)?, expected);
    Ok(())
}

async fn set_field_value(engine: &Engine<Line>, path: &str, revision: &str, value: Value) {
    let reply = engine
        .request(Call {
            method: "PUT".to_owned(),
            path: path.to_owned(),
            headers: vec![
                ("if-match".to_owned(), "\"1\"".to_owned()),
                ("x-field-revision".to_owned(), revision.to_owned()),
            ],
            payload: Payload::Json(value.to_string()),
        })
        .await;
    assert!(
        reply.is_success(),
        "{}",
        String::from_utf8_lossy(&reply.body)
    );
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn converted_text_crossing_a_new_value_yields_a_merge_only_backup(
    pool: DbPool,
) -> Result<(), BoxError> {
    migrate::prepare(&pool, true).await?;
    let temp = tempfile::tempdir()?;
    let storage = LocalAttachments::open(&temp.path().join("files"), pool.clone()).await?;
    let (router, user, admin) =
        raw_sessions_with_storage(pool, Some((Arc::new(storage), 1024))).await;
    let (first, keys) = start(&line(&router, &user, false), &user).await;
    let project = create(&first, "/api/v1/projects", json!({"title":"Beds"})).await;
    let root = format!("/api/v1/projects/{project}");
    let field = ask(
        &first,
        "POST",
        &format!("{root}/fields"),
        "1",
        json!({"title":"Notes","type":"text"}),
    )
    .await;
    let field = data(&field, "id");
    let task = ask(
        &first,
        "POST",
        &format!("{root}/tasks"),
        "2",
        json!({"title":"Plant"}),
    )
    .await;
    let task = data(&task, "id");
    let value_path = format!("{root}/tasks/{task}/fields/{field}");
    let token = first
        .preview_backup(written(&first).await, None)
        .await
        .expect("full backup before the conversion")
        .replacement_token
        .expect("full");
    let second = Engine::open(line(&router, &user, false), me(&user), keys, None)
        .await
        .expect("second device");

    ask(
        &first,
        "POST",
        &format!("{root}/fields/{field}/convert"),
        "1",
        json!({"type":"singleSelect","tasks":[]}),
    )
    .await;
    let late = json!({"type":"text","value":"New text from the second device"});
    set_field_value(&second, &value_path, "1", late.clone()).await;
    first
        .sync()
        .await
        .expect("first device sees the late value");
    second
        .sync()
        .await
        .expect("second device sees the conversion");

    let archive = written(&first).await;
    let second_archive = written(&second).await;
    let archived = rows(&archive)?;
    assert_eq!(rows(&second_archive)?, archived);
    assert_eq!(archived["fieldValues"], json!([]));
    assert_eq!(archived["fields"][0]["fieldType"], "single_select");
    for (engine, bytes) in [(&first, archive.clone()), (&second, second_archive)] {
        let preview = engine
            .preview_backup(bytes, None)
            .await
            .expect("partial backup");
        assert_eq!((preview.projects, preview.tasks), (1, 1));
        assert_eq!(
            preview.omissions,
            Some(vec![format!(
                "1 work item with missing data, first ID {task}"
            )])
        );
        assert!(preview.replacement_token.is_none());
    }
    let replace = first
        .restore_backup(archive.clone(), None, Some(token))
        .await;
    assert_eq!(code(replace), "FULL_BACKUP_REQUIRED");
    for engine in [&first, &second] {
        let kept = ask(engine, "GET", &value_path, "", Value::Null).await;
        assert_eq!(kept["data"], late);
    }

    let (destination, _) = start(&line(&router, &admin, false), &admin).await;
    transfer(&destination, archive).await;
    check_converted_text(&destination).await;
    let task_value = ask(
        &first,
        "GET",
        &format!("{root}/tasks/{task}"),
        "",
        Value::Null,
    )
    .await;
    let field_value = ask(
        &first,
        "GET",
        &format!("{root}/fields/{field}"),
        "",
        Value::Null,
    )
    .await;
    let cleared = first
        .request(Call {
            method: "DELETE".to_owned(),
            path: value_path.clone(),
            headers: vec![
                (
                    "if-match".to_owned(),
                    format!("\"{}\"", data(&task_value, "revision")),
                ),
                (
                    "x-field-revision".to_owned(),
                    data(&field_value, "revision").to_owned(),
                ),
            ],
            payload: Payload::Empty,
        })
        .await;
    assert_eq!(cleared.status, StatusCode::NO_CONTENT.as_u16());
    second
        .sync()
        .await
        .expect("second device sees explicit clear");
    for engine in [&first, &second] {
        let value = ask(engine, "GET", &value_path, "", Value::Null).await;
        assert_eq!(value, json!({"data":null}));
    }

    let full = written(&first).await;
    assert_eq!(rows(&full)?, rows(&written(&second).await)?);
    let complete = second
        .preview_backup(full.clone(), None)
        .await
        .expect("complete backup after clearing the earlier text");
    assert!(complete.omissions.is_none());
    assert!(complete.replacement_token.is_some());
    let restored = transfer_repaired(&router, full).await;
    check_converted_text(&restored).await;
    let fresh = Engine::connect(line(&router, &user, false), me(&user), None, None)
        .await
        .expect("reopened");
    assert_eq!(read(&fresh, &value_path).await, json!({"data":null}));
    Ok(())
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn retired_option_crosses_task_choices_and_board_limits(
    pool: DbPool,
) -> Result<(), BoxError> {
    let (router, user, admin) = raw_sessions_with_storage(pool, None).await;
    let (first, keys) = start(&line(&router, &user, false), &user).await;
    let projects = "/api/v1/projects";
    let project = create(&first, projects, json!({"title":"Beds"})).await;
    let root = format!("{projects}/{project}");
    let created = ask(
        &first,
        "POST",
        &format!("{root}/fields"),
        "1",
        json!({"title":"Lane","type":"singleSelect"}),
    )
    .await;
    let field = data(&created, "id");
    let options = format!("{root}/fields/{field}/options");
    let choices = ask(
        &first,
        "PUT",
        &options,
        "1",
        json!({
            "options":[{"name":"Review","color":[255,0,0],"description":""},
                       {"name":"Later","color":[0,0,0],"description":""}]
        }),
    )
    .await;
    let (retired, active) = (
        &choices["data"]["options"][0],
        &choices["data"]["options"][1],
    );
    let tasks = format!("{root}/tasks");
    let plant = ask(&first, "POST", &tasks, "2", json!({"title":"Plant"})).await;
    let water = ask(&first, "POST", &tasks, "3", json!({"title":"Water"})).await;
    let plant_id = data(&plant, "id");
    let plant = format!("{tasks}/{plant_id}");
    let water = format!("{tasks}/{}", data(&water, "id"));
    let views = format!("{root}/views");
    let existing = ask(&first, "GET", &views, "", Value::Null).await;
    let board = existing["items"]
        .as_array()
        .expect("views")
        .iter()
        .find(|view| view["layout"] == "board")
        .expect("Board");
    let board_id = board["id"].as_str().expect("view ID");
    let board = format!("{views}/{board_id}");
    ask(
        &first,
        "PATCH",
        &board,
        "1",
        json!({"boardColumnFieldId":field}),
    )
    .await;
    let second = Engine::open(line(&router, &user, false), me(&user), keys.clone(), None)
        .await
        .expect("second device");

    // The second device keeps the original field until it syncs. Its compatible choices stay.
    ask(&first, "PUT", &options, "2", json!({"options":[active]})).await;
    for (task, option) in [(&plant, retired), (&water, active)] {
        set_field_value(
            &second,
            &format!("{task}/fields/{field}"),
            "2",
            json!({"type":"singleSelect","value":option["id"]}),
        )
        .await;
    }
    let limits = format!("{board}/wip-limits");
    let lane = |option: &Value| json!({"lane":{"kind":"singleSelect","id":option},"maxItems":2});
    ask(
        &second,
        "PUT",
        &limits,
        "2",
        json!({"limits":[lane(&retired["id"]),lane(&active["id"])]}),
    )
    .await;
    let fresh = Engine::open(line(&router, &user, false), me(&user), keys, None)
        .await
        .expect("fresh device opens with no retirement evidence");
    let unknown = ask(
        &fresh,
        "GET",
        &format!("{plant}/fields/{field}"),
        "",
        Value::Null,
    )
    .await;
    assert_eq!(unknown["data"]["value"], retired["id"]);
    // The device that saw the old option might stay offline. A fresh device must
    // still back up the readable data without changing the saved limits.
    let before = read(&fresh, &limits).await;
    assert_eq!(before["total"], 2);
    check_fresh_board_backup(&router, &fresh, plant_id, board_id).await?;
    assert_eq!(read(&fresh, &limits).await, before);
    second.sync().await.expect("reconcile retired references");
    first.sync().await.expect("see repaired references");

    let archive = written(&first).await;
    let result = rows(&archive)?;
    assert_eq!(rows(&written(&second).await)?, result);
    assert_eq!(result["fieldValues"].as_array().expect("values").len(), 1);
    assert_eq!(result["fieldValues"][0]["optionId"], active["id"]);
    assert_eq!(result["viewWipLimits"].as_array().expect("limits").len(), 1);
    assert_eq!(result["viewWipLimits"][0]["laneId"], active["id"]);
    let (archive, expected) = independent(&archive, |_| {})?;
    let (destination, _) = start(&line(&router, &admin, false), &admin).await;
    destination
        .restore_backup(archive, None, None)
        .await
        .expect("archive restores");
    assert_eq!(rows(&written(&destination).await)?, expected);
    Ok(())
}

async fn check_fresh_board_backup(
    router: &Router,
    fresh: &Engine<Line>,
    task: &str,
    board: &str,
) -> Result<(), BoxError> {
    let archive = written(fresh).await;
    let preview = fresh
        .preview_backup(archive.clone(), None)
        .await
        .expect("preview before the earlier device syncs");
    assert_eq!((preview.projects, preview.tasks), (1, 2));
    assert!(preview.replacement_token.is_none());
    let omissions = preview.omissions.expect("partial backup");
    assert_eq!(omissions.len(), 2);
    assert!(omissions.iter().any(|entry| entry.contains(task)));
    assert!(omissions.contains(&format!("Missing data from 1 view, first ID {board}")));

    let target = register(router, "reader", None).await;
    let (destination, _) = start(&line(router, &target, false), &target).await;
    transfer(&destination, archive).await;
    check_restored_choices(&destination).await;
    let restored = rows(&written(&destination).await)?;
    let limits = restored["viewWipLimits"].as_array().expect("limits");
    assert_eq!(limits.len(), 1);
    assert_eq!(limits[0]["laneKind"], "single_select");
    assert_eq!(limits[0]["laneId"], restored["fieldOptions"][0]["id"]);
    assert_eq!(limits[0]["maxItems"], 2);
    Ok(())
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn option_retirement_crossing_an_editors_choice_yields_a_merge_only_backup(
    pool: DbPool,
) -> Result<(), BoxError> {
    migrate::prepare(&pool, true).await?;
    let temp = tempfile::tempdir()?;
    let storage = LocalAttachments::open(&temp.path().join("files"), pool.clone()).await?;
    let (router, user, admin) =
        raw_sessions_with_storage(pool, Some((Arc::new(storage), 1024))).await;
    let (owner, _) = start(&line(&router, &user, false), &user).await;
    let (editor, _) = start(&line(&router, &admin, false), &admin).await;
    let project = create(&owner, "/api/v1/projects", json!({"title":"Beds"})).await;
    let root = format!("/api/v1/projects/{project}");
    let created = ask(
        &owner,
        "POST",
        &format!("{root}/fields"),
        "1",
        json!({"title":"Lane","type":"singleSelect"}),
    )
    .await;
    let field = data(&created, "id");
    let field_path = format!("{root}/fields/{field}");
    let options = format!("{field_path}/options");
    let choices = ask(
        &owner,
        "PUT",
        &options,
        "1",
        json!({
            "options":[{"name":"Review","color":[255,0,0],"description":""},
                       {"name":"Later","color":[0,0,0],"description":""}]
        }),
    )
    .await;
    let (retired, active) = (
        &choices["data"]["options"][0],
        &choices["data"]["options"][1],
    );
    let tasks = format!("{root}/tasks");
    let plant = ask(
        &owner,
        "POST",
        &tasks,
        "2",
        json!({"title":"Plant","description":"Sow beans"}),
    )
    .await;
    let water = ask(&owner, "POST", &tasks, "3", json!({"title":"Water"})).await;
    let (plant, water) = (data(&plant, "id"), data(&water, "id"));
    let plant_task = format!("{tasks}/{plant}");
    let plant_value = format!("{plant_task}/fields/{field}");
    let water_value = format!("{tasks}/{water}/fields/{field}");
    let value = |option: &Value| json!({"type":"singleSelect","value":option["id"]});
    set_field_value(&owner, &water_value, "2", value(active)).await;

    for (device, peer) in [(&owner, me(&admin).id), (&editor, me(&user).id)] {
        let key = device
            .key_of(peer)
            .await
            .expect("sharing key lookup")
            .expect("sharing key");
        device
            .accept_key(peer, &key.code, true)
            .await
            .expect("accept sharing key");
    }
    ask(
        &owner,
        "POST",
        &format!("{root}/members"),
        "",
        json!({"account":"root","role":"editor"}),
    )
    .await;
    let inbox = "/api/v1/invitations";
    editor.sync().await.expect("read invitation");
    let invitation = ask(&editor, "GET", inbox, "", Value::Null).await;
    let invite = invitation["items"][0]["id"]
        .as_str()
        .expect("invitation ID");
    ask(
        &editor,
        "POST",
        &format!("{inbox}/{invite}/accept"),
        "",
        Value::Null,
    )
    .await;
    editor.sync().await.expect("read current project");

    let before = ask(&editor, "GET", &plant_task, "", Value::Null).await;
    assert_eq!(data(&before, "revision"), "1");
    assert_eq!(
        ask(&editor, "GET", &plant_value, "", Value::Null).await["data"],
        Value::Null
    );
    let field_row = ask(
        &editor,
        "GET",
        &format!("{root}/fields/{field}"),
        "",
        Value::Null,
    )
    .await;
    let earlier_revision = data(&field_row, "revision");
    let updated = ask(
        &owner,
        "PUT",
        &options,
        earlier_revision,
        json!({"options":[active]}),
    )
    .await;
    assert_eq!(updated["data"]["options"], json!([active]));
    set_field_value(&editor, &plant_value, earlier_revision, value(retired)).await;
    owner.sync().await.expect("read the editor's saved task");
    editor
        .sync()
        .await
        .expect("read the owner's option removal");

    let archive = written(&owner).await;
    let preview = owner
        .preview_backup(archive.clone(), None)
        .await
        .expect("merge-only backup");
    assert_eq!((preview.projects, preview.tasks), (1, 2));
    assert_eq!(
        preview.omissions,
        Some(vec![format!(
            "1 work item with missing data, first ID {plant}"
        )])
    );
    assert!(preview.replacement_token.is_none());
    let archived = rows(&archive)?;
    assert_eq!(
        archived["fieldOptions"].as_array().expect("options").len(),
        1
    );
    assert_eq!(archived["fieldOptions"][0]["id"], active["id"]);
    assert_eq!(archived["fieldValues"].as_array().expect("values").len(), 1);
    assert_eq!(archived["fieldValues"][0]["taskId"], water);
    assert_eq!(archived["fieldValues"][0]["optionId"], active["id"]);

    for device in [&owner, &editor] {
        let seen = ask(device, "GET", &plant_task, "", Value::Null).await;
        assert_eq!(data(&seen, "id"), plant);
        assert_eq!(data(&seen, "title"), "Plant");
        assert_eq!(data(&seen, "description"), "Sow beans");
        assert_eq!(
            ask(device, "GET", &plant_value, "", Value::Null).await["data"],
            value(retired)
        );
        assert_eq!(
            ask(device, "GET", &water_value, "", Value::Null).await["data"],
            value(active)
        );
        let remaining = ask(device, "GET", &options, "", Value::Null).await;
        assert_eq!(remaining["data"]["options"], json!([active]));
    }

    let target = register(&router, "reader", None).await;
    let (destination, _) = start(&line(&router, &target, false), &target).await;
    transfer(&destination, archive).await;
    check_restored_choices(&destination).await;
    let task = ask(&editor, "GET", &plant_task, "", Value::Null).await;
    let definition = ask(&editor, "GET", &field_path, "", Value::Null).await;
    let cleared = editor
        .request(Call {
            method: "DELETE".to_owned(),
            path: plant_value.clone(),
            headers: vec![
                (
                    "if-match".to_owned(),
                    format!("\"{}\"", data(&task, "revision")),
                ),
                (
                    "x-field-revision".to_owned(),
                    data(&definition, "revision").to_owned(),
                ),
            ],
            payload: Payload::Empty,
        })
        .await;
    assert_eq!(cleared.status, StatusCode::NO_CONTENT.as_u16());
    owner.sync().await.expect("read the explicit clear");
    for device in [&owner, &editor] {
        assert_eq!(
            ask(device, "GET", &plant_value, "", Value::Null).await["data"],
            Value::Null
        );
    }
    let full = written(&owner).await;
    let complete = owner
        .preview_backup(full.clone(), None)
        .await
        .expect("complete backup after the editor clears the earlier choice");
    assert_eq!((complete.projects, complete.tasks), (1, 2));
    assert!(complete.omissions.is_none());
    assert!(complete.replacement_token.is_some());
    let restored = transfer_repaired(&router, full).await;
    check_restored_choices(&restored).await;
    Ok(())
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn projects_stay_when_their_new_goal_was_deleted(pool: DbPool) -> Result<(), BoxError> {
    let (router, user, admin) = raw_sessions_with_storage(pool, None).await;
    let (first, keys) = start(&line(&router, &user, false), &user).await;
    let projects = "/api/v1/projects";
    let removed = create(&first, GOALS, json!({"title":"Spring"})).await;
    let remaining = create(&first, GOALS, json!({"title":"Summer"})).await;
    let before = create(
        &first,
        projects,
        json!({"title":"Already linked","goalId":removed}),
    )
    .await;
    let kept = create(&first, projects, json!({"title":"Kept","goalId":remaining})).await;
    let moved = create(&first, projects, json!({"title":"Moved"})).await;
    let second = Engine::open(line(&router, &user, false), me(&user), keys, None)
        .await
        .expect("second device");

    // Commit the links before the stale deletion. Once the goal space is
    // retired the second device must refresh and cannot link new projects.
    ask(
        &second,
        "PATCH",
        &format!("{projects}/{moved}"),
        "1",
        json!({"goalId":removed,"readme":"Keep these notes"}),
    )
    .await;
    let added = create(
        &second,
        projects,
        json!({"title":"Late project","goalId":removed}),
    )
    .await;
    let task_path = format!("{projects}/{added}/tasks");
    ask(
        &second,
        "POST",
        &task_path,
        "1",
        json!({"title":"Plant beans"}),
    )
    .await;
    ask(
        &first,
        "DELETE",
        &format!("{GOALS}/{removed}"),
        "1",
        Value::Null,
    )
    .await;
    first.sync().await.expect("detach the late projects");
    second.sync().await.expect("see the detached projects");

    let archive = written(&first).await;
    let result = rows(&archive)?;
    assert_eq!(rows(&written(&second).await)?, result);
    let list = result["projects"].as_array().expect("projects");
    assert_eq!(list.len(), 4);
    let project = |id: &str| list.iter().find(|row| row["id"] == id).expect("project");
    for id in [&before, &moved, &added] {
        assert!(project(id)["goalId"].is_null());
    }
    assert_eq!(project(&kept)["goalId"], remaining);
    assert_eq!(project(&moved)["readme"], "Keep these notes");
    assert_eq!(result["tasks"][0]["projectId"], added);
    assert_eq!(result["tasks"][0]["title"], "Plant beans");
    assert_eq!(result["goals"].as_array().expect("goals").len(), 1);
    assert_eq!(result["goals"][0]["id"], remaining);
    let (archive, expected) = independent(&archive, |_| {})?;
    let (destination, _) = start(&line(&router, &admin, false), &admin).await;
    destination
        .restore_backup(archive, None, None)
        .await
        .expect("archive restores");
    assert_eq!(rows(&written(&destination).await)?, expected);
    Ok(())
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn goal_deletion_crossing_a_file_upload_yields_a_merge_only_backup(
    pool: DbPool,
) -> Result<(), BoxError> {
    migrate::prepare(&pool, true).await?;
    let temp = tempfile::tempdir()?;
    let storage = LocalAttachments::open(&temp.path().join("files"), pool.clone()).await?;
    let (router, user, admin) =
        raw_sessions_with_storage(pool.clone(), Some((Arc::new(storage), 1024))).await;
    let owner = me(&user).id;
    let (first, _) = start(&line(&router, &user, false), &user).await;
    let earlier_history: Uuid = sqlx::query_scalar("SELECT history FROM sealed_spaces WHERE id=$1")
        .bind(owner)
        .fetch_one(&pool)
        .await?;
    let deleted = create(&first, GOALS, json!({"title":"Spring"})).await;
    let kept = create(&first, GOALS, json!({"title":"Summer"})).await;
    let original = first
        .upload(
            &format!("{GOALS}/{kept}/attachments"),
            "photo.png",
            "image/png",
            IMAGE,
        )
        .await;
    assert_eq!(original.status, StatusCode::CREATED.as_u16());
    let original: Value = serde_json::from_slice(&original.body)?;
    let original = data(&original, "id");

    // Start a new history with the same goal and attachment IDs. A removal
    // confirmed on the previous history must not apply to the replacement.
    let intact = written(&first).await;
    let reviewed = first
        .preview_backup(intact.clone(), None)
        .await
        .expect("preview the intact account")
        .replacement_token
        .expect("full backup");
    first
        .restore_backup(intact, None, Some(reviewed))
        .await
        .expect("replace with the reviewed snapshot");
    let (first, keys) = start(&line(&router, &user, false), &user).await;
    check_file(&first, &format!("{GOALS}/{kept}/attachments/{original}")).await;

    let token = first
        .preview_backup(written(&first).await, None)
        .await
        .expect("full backup before deletion")
        .replacement_token
        .expect("full");
    let second = Engine::open(line(&router, &user, false), me(&user), keys.clone(), None)
        .await
        .expect("second device");

    let legacy = LegacyDevice::open(&router, &user, &keys).await;
    let path = format!("{GOALS}/{deleted}");
    let goal = read(&first, &path).await;
    // The deletion must retry with the file that reached the goal space first.
    let attachments = format!("{path}/attachments");
    let earlier = second
        .upload(&attachments, "earlier.txt", "text/plain", b"earlier")
        .await;
    assert_eq!(earlier.status, StatusCode::CREATED.as_u16());
    ask(
        &first,
        "DELETE",
        &path,
        data(&goal, "revision"),
        Value::Null,
    )
    .await;
    let late = second
        .upload(&attachments, "late.txt", "text/plain", b"late file")
        .await;
    assert_eq!(late.status, StatusCode::NOT_FOUND.as_u16());
    assert_eq!(late.code(), Some("ENTITY_NOT_FOUND"));

    // The closed goal space rejects the upload. A pending account-space
    // upload can still arrive and must be recoverable by the owner.
    let saved = legacy.upload(deleted.parse()?).await?;
    let late_id = saved.id();
    first.sync().await.expect("first device sees the late file");
    second
        .sync()
        .await
        .expect("second device sees the deletion");

    let archive = written(&first).await;
    let second_archive = written(&second).await;
    let archived = rows(&archive)?;
    assert!(rows(&second_archive)? == archived, "device archives differ");
    assert_eq!(archived["attachments"].as_array().expect("files").len(), 1);
    assert_eq!(archived["attachments"][0]["id"], original);
    assert_eq!(archived["tombstones"][0]["id"], deleted);
    for (engine, bytes) in [(&first, archive.clone()), (&second, second_archive)] {
        let preview = engine
            .preview_backup(bytes, None)
            .await
            .expect("partial backup");
        assert_eq!((preview.goals, preview.attachments), (1, 1));
        assert_eq!(
            preview.omissions,
            Some(vec![format!("1 missing (attachment), first ID {late_id}")])
        );
        assert!(preview.replacement_token.is_none());
    }
    let replace = first
        .restore_backup(archive.clone(), None, Some(token))
        .await;
    assert_eq!(code(replace), "FULL_BACKUP_REQUIRED");
    let saved_late: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT FROM sealed_records WHERE space_id=$1 AND id=$2 AND kind='attachment' AND NOT removed)"
    ).bind(owner).bind(saved.id()).fetch_one(&pool).await?;
    assert!(saved_late);
    let fresh = Engine::open(line(&router, &user, false), me(&user), keys, None)
        .await
        .expect("fresh owner device");
    let available = fresh
        .retained_goal_attachments()
        .await
        .expect("list the retained files");
    assert_eq!(available.len(), 1);
    assert_eq!(available[0].id, saved.id());
    assert_eq!(available[0].file_name, "late.txt");
    assert!(
        fresh
            .download(&format!("{GOALS}/{deleted}/attachments/{late_id}"))
            .await
            .is_err(),
        "the deleted goal's ordinary download route stays closed"
    );
    let active = fresh
        .download_retained_goal_attachment(original.parse()?)
        .await
        .expect_err("an ordinary attachment is only on its live goal");
    assert_eq!(active.code(), "ENTITY_NOT_FOUND");
    let copy = fresh
        .download_retained_goal_attachment(saved.id())
        .await
        .expect("recover the retained file");
    assert_eq!(copy.file_name, "late.txt");
    assert_eq!(copy.media_type, "text/plain");
    assert!(copy.bytes == b"late file");
    assert_eq!(
        fresh
            .retained_goal_attachments()
            .await
            .expect("list after download")
            .len(),
        1
    );

    let retained_file: Uuid = sqlx::query_scalar(
        "SELECT file_id FROM sealed_records
         WHERE space_id=$1 AND kind='attachment' AND id=$2 AND NOT removed",
    )
    .bind(owner)
    .bind(saved.id())
    .fetch_one(&pool)
    .await?;
    assert_eq!(retained_file, saved.file_id());
    for engine in [&first, &second] {
        let file = engine
            .read_attachment(&saved)
            .await
            .expect("late file remains");
        assert!(file == b"late file");
    }

    let no_files = BackupChoice {
        projects: None,
        include_attachments: false,
    };
    let archive_without_files = first
        .back_up(&no_files, None)
        .await
        .expect("backup without files");
    let preview_without_files = first
        .preview_backup(archive_without_files, None)
        .await
        .expect("preview without files");
    assert_eq!(preview_without_files.attachments, 0);
    assert!(preview_without_files.omissions.is_none());

    let (destination, _) = start(&line(&router, &admin, false), &admin).await;
    transfer(&destination, archive).await;
    check_restored_goal(&destination).await;
    let revision = available[0].revision.parse::<i64>()?;
    let history = available[0].history;
    let active = fresh
        .remove_retained_goal_attachment(original.parse()?, revision, history)
        .await
        .expect_err("recovery removal only acts on retained goal files");
    assert_eq!(active.code(), "ENTITY_NOT_FOUND");
    let stale = fresh
        .remove_retained_goal_attachment(saved.id(), revision + 1, history)
        .await
        .expect_err("removal requires the confirmed revision");
    assert_eq!(stale.code(), "STALE_REVISION");
    assert_ne!(earlier_history, history);
    let stale = fresh
        .remove_retained_goal_attachment(saved.id(), revision, earlier_history)
        .await
        .expect_err("removal requires the confirmed account history");
    assert_eq!(stale.code(), "STALE_REVISION");
    fresh
        .remove_retained_goal_attachment(saved.id(), revision, history)
        .await
        .expect("owner confirms removal of the retained copy");

    assert!(
        fresh
            .retained_goal_attachments()
            .await
            .expect("refreshed file list")
            .is_empty()
    );
    let removed: bool = sqlx::query_scalar(
        "SELECT removed AND file_id IS NULL FROM sealed_records
         WHERE space_id=$1 AND kind='attachment' AND id=$2",
    )
    .bind(owner)
    .bind(saved.id())
    .fetch_one(&pool)
    .await?;
    assert!(removed);
    assert!(
        fresh
            .download_retained_goal_attachment(saved.id())
            .await
            .is_err()
    );
    assert!(fresh.read_attachment(&saved).await.is_err());
    let retained = fresh
        .download(&format!("{GOALS}/{kept}/attachments/{original}"))
        .await
        .expect("unrelated sealed file is unaffected");
    assert!(retained.bytes == IMAGE);
    let full = written(&fresh).await;
    let complete = fresh
        .preview_backup(full.clone(), None)
        .await
        .expect("complete backup after removing the retained file");
    assert!(complete.omissions.is_none());
    assert!(complete.replacement_token.is_some());
    let restored = transfer_repaired(&router, full).await;
    check_restored_goal(&restored).await;
    let reopened = Engine::connect(line(&router, &user, false), me(&user), None, None)
        .await
        .expect("reopened");
    check_file(&reopened, &format!("{GOALS}/{kept}/attachments/{original}")).await;
    Ok(())
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn a_move_crossing_labels_keeps_only_account_wide_labels(
    pool: DbPool,
) -> Result<(), BoxError> {
    let (router, user, admin) = raw_sessions_with_storage(pool, None).await;
    let (first, keys) = start(&line(&router, &user, false), &user).await;
    let projects = "/api/v1/projects";
    let labels = "/api/v1/labels";
    let from = create(&first, projects, json!({"title":"Beds"})).await;
    let to = create(&first, projects, json!({"title":"Paths"})).await;
    let tasks = format!("{projects}/{from}/tasks");
    let task = ask(&first, "POST", &tasks, "1", json!({"title":"Plant"})).await;
    let task_id = data(&task, "id");
    let task = format!("{tasks}/{task_id}");
    let steps = format!("{task}/subtasks");
    let step = ask(&first, "POST", &steps, "1", json!({"title":"Dig"})).await;
    let step_id = data(&step, "id");
    let step = format!("{steps}/{step_id}");
    let local = create(
        &first,
        labels,
        json!({"name":"Local", "projectId":from, "color":[1,2,3]}),
    )
    .await;
    let global = create(&first, labels, json!({"name":"Shared", "color":[1,2,3]})).await;
    let second = Engine::open(line(&router, &user, false), me(&user), keys, None)
        .await
        .expect("second device");
    // Moving the task rechecks the source position and sees these assignments.
    for item in [&task, &step] {
        for id in [&local, &global] {
            create(
                &second,
                &format!("{item}/label-assignments"),
                json!({"labelId":id}),
            )
            .await;
        }
    }
    ask(
        &first,
        "POST",
        &format!("{task}/move"),
        "2",
        json!({"projectId":to}),
    )
    .await;
    first.sync().await.expect("repair");
    second.sync().await.expect("follow repair");
    let moved = format!("{projects}/{to}/tasks/{task_id}");
    let assignment_paths = [
        (format!("{moved}/label-assignments"), None),
        (
            format!("{moved}/subtasks/{step_id}/label-assignments"),
            Some(step_id),
        ),
    ];
    let check_assignment = |page: &Value, subtask: Option<&str>| {
        assert_eq!(page["total"], 1);
        let item = &page["items"][0];
        assert_eq!(item["labelId"], global);
        assert_eq!(item["projectId"], to);
        assert_eq!(item["taskId"], task_id);
        assert_eq!(item["subtaskId"], json!(subtask));
    };
    let local_label = format!("{labels}/{local}");
    for engine in [&first, &second] {
        for (path, subtask) in &assignment_paths {
            let assignments = ask(engine, "GET", path, "", Value::Null).await;
            check_assignment(&assignments, *subtask);
        }
        let label = ask(engine, "GET", &local_label, "", Value::Null).await;
        assert_eq!(data(&label, "projectId"), from);
    }

    let archive = written(&first).await;
    let result = rows(&archive)?;
    assert_eq!(rows(&written(&second).await)?, result);
    let assignments = result["labelAssignments"].as_array().unwrap();
    assert_eq!(assignments.len(), 2);
    for assignment in assignments {
        assert_eq!(assignment["projectId"], to);
        assert_eq!(assignment["labelId"], global);
    }
    let (archive, expected) = independent(&archive, |_| {})?;
    let (destination, _) = start(&line(&router, &admin, false), &admin).await;
    destination
        .restore_backup(archive, None, None)
        .await
        .expect("restored");
    assert_eq!(rows(&written(&destination).await)?, expected);
    let reopened = Engine::connect(line(&router, &user, false), me(&user), None, None)
        .await
        .expect("reopened");
    for (path, subtask) in &assignment_paths {
        check_assignment(&read(&reopened, path).await, *subtask);
    }
    let label = read(&reopened, &local_label).await;
    assert_eq!(data(&label, "projectId"), from);
    Ok(())
}

/// Whether the archive has these rows. Records without a history go on from the revision of those
/// they replaced.
fn same(bytes: &[u8], expected: &Value) -> Result<bool, BoxError> {
    let [mut written, mut expected] = [rows(bytes)?, expected.clone()];
    for rows in [&mut written, &mut expected] {
        for name in [
            "fields",
            "views",
            "labels",
            "labelAssignments",
            "dependencies",
            "attachments",
        ] {
            for row in rows[name].as_array_mut().ok_or(name)? {
                row["revision"] = Value::Null;
            }
        }
    }
    Ok(written == expected)
}

async fn read(device: &Engine<Line>, path: &str) -> Value {
    ask(device, "GET", path, "", Value::Null).await
}

async fn check_file(device: &Engine<Line>, path: &str) {
    let file = device.download(path).await.expect("attachment");
    assert_eq!(
        (file.file_name.as_str(), file.bytes.as_slice()),
        ("photo.png", IMAGE)
    );
}

async fn transfer(destination: &Engine<Line>, archive: Vec<u8>) {
    let preview = destination
        .preview_backup(archive.clone(), None)
        .await
        .expect("preview");
    let token = preview
        .transfer_token
        .expect("occupied source IDs can be reassigned");
    destination
        .transfer_backup(archive, None, token)
        .await
        .expect("restored");
}

// Use an empty recipient so the earlier merge cannot supply any of the restored rows.
async fn transfer_repaired(router: &Router, archive: Vec<u8>) -> Engine<Line> {
    let target = register(router, "repaired", None).await;
    let (destination, _) = start(&line(router, &target, false), &target).await;
    transfer(&destination, archive).await;
    destination
}

async fn check_converted_text(destination: &Engine<Line>) {
    let projects = read(destination, "/api/v1/projects").await;
    let project = projects["items"][0]["id"]
        .as_str()
        .expect("restored project");
    let tasks = read(destination, &format!("/api/v1/projects/{project}/tasks")).await;
    assert_eq!(tasks["items"][0]["title"], "Plant");
    let task = tasks["items"][0]["id"].as_str().expect("restored task");
    let fields = read(destination, &format!("/api/v1/projects/{project}/fields")).await;
    assert_eq!(fields["items"][0]["title"], "Notes");
    assert_eq!(fields["items"][0]["type"], "singleSelect");
    let field = fields["items"][0]["id"].as_str().expect("restored field");
    let path = format!("/api/v1/projects/{project}/tasks/{task}/fields/{field}");
    assert_eq!(read(destination, &path).await, json!({"data":null}));
}

async fn check_restored_choices(destination: &Engine<Line>) {
    let list = read(destination, "/api/v1/projects").await;
    let project = list["items"][0]["id"].as_str().expect("restored project");
    let root = format!("/api/v1/projects/{project}");
    let fields = read(destination, &format!("{root}/fields")).await;
    let field = fields["items"][0]["id"].as_str().expect("restored field");
    let options = read(destination, &format!("{root}/fields/{field}/options")).await;
    let options = options["data"]["options"]
        .as_array()
        .expect("restored options");
    assert_eq!(options.len(), 1);
    assert_eq!(options[0]["name"], "Later");
    let list = read(destination, &format!("{root}/tasks")).await;
    let tasks = list["items"].as_array().expect("restored tasks");
    assert_eq!(tasks.len(), 2);
    let later = json!({"type":"singleSelect","value":options[0]["id"]});
    for (name, value) in [("Plant", Value::Null), ("Water", later)] {
        let task = tasks
            .iter()
            .find(|task| task["title"] == name)
            .expect("restored task");
        let id = task["id"].as_str().expect("restored task ID");
        let result = read(destination, &format!("{root}/tasks/{id}/fields/{field}")).await;
        assert_eq!(result["data"], value);
    }
}

async fn check_restored_goal(destination: &Engine<Line>) {
    let goals = read(destination, GOALS).await;
    assert_eq!(goals["items"].as_array().expect("goals").len(), 1);
    assert_eq!(goals["items"][0]["title"], "Summer");
    let goal = goals["items"][0]["id"].as_str().expect("restored goal");
    let files = format!("{GOALS}/{goal}/attachments");
    let attachments = read(destination, &files).await;
    assert_eq!(attachments["items"].as_array().expect("files").len(), 1);
    let file = attachments["items"][0]["id"]
        .as_str()
        .expect("restored file");
    check_file(destination, &format!("{files}/{file}")).await;
}

/// An archive with an attachment on a subtask, and a distinct copy for another account.
async fn archives(source: &Engine<Line>) -> Result<(Vec<u8>, Vec<u8>, Value), BoxError> {
    let goal = create(source, GOALS, json!({"title":"Garden"})).await;
    let project = create(
        source,
        "/api/v1/projects",
        json!({"title":"Seedlings","goalId":goal}),
    )
    .await;
    let tasks = format!("/api/v1/projects/{project}/tasks");
    let task = ask(source, "POST", &tasks, "1", json!({"title":"Plant"})).await;
    let subtasks = format!("{tasks}/{}/subtasks", data(&task, "id"));
    let leaf = ask(source, "POST", &subtasks, "1", json!({"title":"Water"})).await;
    let path = format!("{subtasks}/{}/attachments", data(&leaf, "id"));
    let uploaded = source.upload(&path, "photo.png", "image/png", IMAGE).await;
    assert_eq!(uploaded.status, StatusCode::CREATED.as_u16());
    let original = written(source).await;
    let (archive, expected) = independent(&original, |_| {})?;
    Ok((original, archive, expected))
}

fn file_path(rows: &Value) -> String {
    let file = &rows["attachments"][0];
    let subtask = &file["workId"];
    let tasks = rows["tasks"].as_array().expect("tasks");
    let row = tasks.iter().find(|row| row["id"] == *subtask);
    let row = row.expect("the subtask of the file");
    let text = |value: &Value| value.as_str().expect("ID").to_owned();
    format!(
        "/api/v1/projects/{}/tasks/{}/subtasks/{}/attachments/{}",
        text(&row["projectId"]),
        text(&row["parentId"]),
        text(subtask),
        text(&file["id"])
    )
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn device_archives_round_trip_without_server_plaintext(pool: DbPool) -> Result<(), BoxError> {
    migrate::prepare(&pool, true).await?;
    let (_folder, storage) = crate::sealed::storage(&pool).await;
    let (router, user, admin) =
        raw_sessions_with_storage(pool.clone(), Some((storage, 1 << 20))).await;
    let (source, _) = start(&line(&router, &user, false), &user).await;
    let line = line(&router, &admin, false);
    let (engine, keys) = start(&line, &admin).await;
    let (original, archive, expected) = archives(&source).await?;

    // The device cannot see IDs owned by another account. The server
    // refuses the whole write, and a distinct archive still works.
    let taken = engine.restore_backup(original.clone(), None, None).await;
    assert_eq!(code(taken), "RECORD_ID_RESERVED");

    let shown = engine.preview_backup(archive.clone(), None).await;
    let shown = shown.expect("preview");
    assert_eq!((shown.projects, shown.attachments), (1, 1));
    assert!(shown.replacement_token.is_some());
    let restored = engine.restore_backup(archive.clone(), None, None).await;
    restored.expect("restored");
    assert_eq!(rows(&written(&engine).await)?, expected);
    // Nothing of it is readable on the server.
    assert!(tables_with(&pool, "Seedlings").await.is_empty());

    // Another device reads the same, with the file.
    let second = Engine::open(line.clone(), me(&admin), keys, None).await;
    let second = second.expect("another device opens");
    assert_eq!(rows(&written(&second).await)?, expected);
    let file = second.download(&file_path(&expected)).await;
    let file = file.expect("the file opens");
    assert_eq!(
        (file.file_name.as_str(), &file.bytes[..]),
        ("photo.png", IMAGE)
    );

    // The same records are not added twice.
    let again = engine.restore_backup(archive, None, None).await;
    assert_eq!(code(again), "BACKUP_CONFLICT");

    // A second device opens the password-protected archive on its own.
    let sealed = second
        .back_up(&EVERYTHING, Some(PASSPHRASE.to_owned()))
        .await;
    let sealed = sealed.expect("a protected backup");
    let wrong = second.preview_backup(sealed.clone(), Some("wrong".to_owned()));
    assert_eq!(code(wrong.await), "BACKUP_DECRYPTION_FAILED");
    assert_eq!(
        code(second.preview_backup(sealed.clone(), None).await),
        "INVALID_ARCHIVE"
    );
    let opened = second.preview_backup(sealed, Some(PASSPHRASE.to_owned()));
    assert!(opened.await.expect("preview").replacement_token.is_some());
    let (back, _) = independent(&written(&second).await, |_| {})?;
    let preview = source
        .preview_backup(back.clone(), None)
        .await
        .expect("preview");
    let token = preview.replacement_token.expect("full backup");
    source
        .restore_backup(back, None, Some(token))
        .await
        .expect("replaced");
    assert!(same(&written(&source).await, &rows(&original)?)?);
    check_file(&source, &file_path(&rows(&original)?)).await;
    Ok(())
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn a_device_replaces_only_what_the_person_saw(pool: DbPool) -> Result<(), BoxError> {
    migrate::prepare(&pool, true).await?;
    let (_folder, storage) = crate::sealed::storage(&pool).await;
    let (router, user, admin) =
        raw_sessions_with_storage(pool.clone(), Some((storage, 1 << 20))).await;
    let (source, _) = start(&line(&router, &user, false), &user).await;
    let (engine, keys) = start(&line(&router, &admin, false), &admin).await;
    // The device confirming replacement cannot clear another device's local copy.
    let wire = line(&router, &admin, false);
    let open = |seen| Engine::open(wire.clone(), me(&admin), keys.clone(), seen);
    let mut second = open(None).await.expect("another device opens");
    let (_, archive, expected) = archives(&source).await?;
    let token = async || {
        let preview = engine.preview_backup(archive.clone(), None).await;
        preview.expect("preview").replacement_token
    };
    let replace = |token| engine.restore_backup(archive.clone(), None, token);

    engine
        .restore_backup(archive.clone(), None, None)
        .await
        .expect("restored");
    let stale = token().await;
    let orchard = create(&second, GOALS, json!({"title":"Orchard"})).await;
    second.sync().await.expect("keep the later edit");
    assert_eq!(code(replace(stale).await), "BACKUP_REPLACE_CONFLICT");
    assert!(titles(&engine, GOALS).await.contains(&"Orchard".to_owned()));

    // Twice, because the second one takes the place of restored records.
    for had_orchard in [true, false] {
        replace(token().await).await.expect("replaced");
        assert!(same(&written(&engine).await, &expected)?);
        assert_eq!(engine.problems().await, []);
        if had_orchard {
            second.sync().await.expect("sync");
        } else {
            second = open(Some(second.seen().await)).await.expect("cold sync");
        }

        // A replacement starts a new history. The first earlier copy contains
        // Orchard. The next contains only the reviewed replacement.
        let problems = second.problems().await;
        let [notice] = problems.as_slice() else {
            panic!("expected only a changed history notice, got {problems:?}");
        };
        assert_eq!(
            (notice.code, notice.account, notice.count),
            ("WENT_BACK", Some(me(&admin).id), 1)
        );
        let (previous, receipt) = second.previous_backup().await.expect("earlier copy");
        let earlier = rows(&previous)?;
        let goals = earlier["goals"].as_array().expect("earlier goals");
        assert_eq!(goals.len(), if had_orchard { 2 } else { 1 });
        assert_eq!(goals.iter().any(|goal| goal["id"] == orchard), had_orchard);
        assert_eq!(titles(&second, GOALS).await, ["Garden"]);
        assert!(same(&written(&second).await, &expected)?);
        check_file(&second, &file_path(&expected)).await;

        second.accept_server_copy(&receipt).await.expect("reviewed");
        second = open(Some(second.seen().await)).await.expect("reopen");
        assert_eq!(second.problems().await, []);
        assert!(same(&written(&second).await, &expected)?);
        check_file(&second, &file_path(&expected)).await;
        engine.sync().await.expect("check for replay");
        assert_eq!(titles(&engine, GOALS).await, ["Garden"]);
    }

    // A part of an account cannot take the place of all of it.
    let project: Uuid = expected["projects"][0]["id"]
        .as_str()
        .expect("ID")
        .parse()?;
    let part = BackupChoice {
        projects: Some(BTreeSet::from([project])),
        include_attachments: false,
    };
    let part = engine.back_up(&part, None).await.expect("selection");
    let selected = rows(&part)?;
    assert_eq!(selected["projects"].as_array().map(Vec::len), Some(1));
    assert_eq!(selected["attachments"], json!([]));
    let preview = engine.preview_backup(part.clone(), None).await;
    assert_eq!(preview.expect("preview").replacement_token, None);
    let refused = engine.restore_backup(part, None, token().await).await;
    assert_eq!(code(refused), "FULL_BACKUP_REQUIRED");
    let nobody = BackupChoice {
        projects: Some(BTreeSet::from([Uuid::now_v7()])),
        include_attachments: true,
    };
    assert_eq!(
        code(engine.back_up(&nobody, None).await),
        "ENTITY_NOT_FOUND"
    );

    // Replacement ends outgoing access and restores the contents privately.
    let them = source;
    let goal = expected["goals"][0]["id"].as_str().expect("ID").to_owned();
    let their = them.key_of(me(&admin).id).await.expect("key").expect("key");
    let own = engine
        .key_of(me(&user).id)
        .await
        .expect("key")
        .expect("key");
    engine
        .accept_key(me(&user).id, &own.code, true)
        .await
        .expect("accepted");
    them.accept_key(me(&admin).id, &their.code, true)
        .await
        .expect("accepted");
    let invite = json!({"account":"gardener","role":"viewer"});
    ask(
        &engine,
        "POST",
        &format!("{GOALS}/{goal}/members"),
        "",
        invite,
    )
    .await;
    second
        .sync()
        .await
        .expect("observe the invitation's group keys");
    replace(token().await)
        .await
        .expect("replaced with outgoing invitation");
    them.sync().await.expect("invitation removed");
    assert_eq!(read(&them, "/api/v1/invitations").await["total"], 0);
    second
        .sync()
        .await
        .expect("open the replacement on another device");
    assert!(same(&written(&second).await, &expected)?);
    let (_, receipt) = second
        .previous_backup()
        .await
        .expect("keep the earlier planning records");
    second.accept_server_copy(&receipt).await.expect("reviewed");
    second = open(Some(second.seen().await))
        .await
        .expect("cache the accepted copy");

    let empty = milestones_backup::Writer::new(std::io::Cursor::new(Vec::new()))
        .finish(Default::default(), None, true)?
        .into_inner();
    let preview = engine.preview_backup(empty.clone(), None).await?;
    let token = preview.replacement_token.expect("full empty backup");
    engine.restore_backup(empty, None, Some(token)).await?;
    let cold = open(Some(second.seen().await))
        .await
        .expect("open an empty replacement");
    assert!(titles(&cold, GOALS).await.is_empty());
    let (previous, _) = cold
        .previous_backup()
        .await
        .expect("retain all missing groups");
    assert_eq!(rows(&previous)?["goals"][0]["id"], goal);
    Ok(())
}

/// More records than one ordinary upload takes, over a connection that breaks at each request.
async fn interrupted(pool: DbPool, is_answer_lost: bool) -> Result<(), BoxError> {
    const MORE: u64 = 1200;
    migrate::prepare(&pool, true).await?;
    let (_folder, storage) = crate::sealed::storage(&pool).await;
    let (router, user, admin) =
        raw_sessions_with_storage(pool.clone(), Some((storage, 1 << 20))).await;
    let (source, _) = start(&line(&router, &user, false), &user).await;
    let (original, _, _) = archives(&source).await?;
    let (archive, _) = independent(&original, |rows| {
        let goal = rows["goals"][0].clone();
        let activity = rows["activity"].as_array_mut().expect("activity");
        let events: Vec<Value> = activity
            .iter()
            .filter(|event| event["recordId"] == goal["id"])
            .cloned()
            .collect();
        let ids: Vec<Uuid> = (0..MORE).map(|_| Uuid::now_v7()).collect();
        for id in &ids {
            activity.extend(events.iter().cloned().map(|mut event| {
                event["recordId"] = json!(id);
                event
            }));
        }
        let goals = rows["goals"].as_array_mut().expect("goals");
        goals.extend(ids.iter().map(|id| {
            let mut goal = goal.clone();
            goal["id"] = json!(id);
            goal
        }));
    })?;
    let line = line(&router, &admin, is_answer_lost);
    let (engine, keys) = start(&line, &admin).await;
    for left in 0.. {
        line.left.set(Some(left));
        let result = engine.restore_backup(archive.clone(), None, None).await;
        line.left.set(None);
        let watcher = Engine::open(line.clone(), me(&admin), keys.clone(), None).await;
        let watcher = watcher.expect("another device opens");
        let count = ask(&watcher, "GET", GOALS, "", Value::Null).await["total"].clone();
        if count != 0 {
            assert_eq!(count, MORE + 1);
            assert!(result.is_ok() || is_answer_lost);
            break;
        }
        assert_eq!(code(result), "OFFLINE");
    }
    // Whoever lost the answer tries again, and the records are not there twice.
    let again = engine.restore_backup(archive, None, None).await;
    assert_eq!(code(again), "BACKUP_CONFLICT");
    assert_eq!(engine.problems().await, []);
    let outcomes: Vec<String> = sqlx::query_scalar(
        "SELECT outcome FROM security_audit WHERE event_type='backup.restore' AND actor_id=$1
         ORDER BY id",
    )
    .bind(me(&admin).id)
    .fetch_all(&pool)
    .await?;
    assert_eq!(outcomes, ["succeeded"]);
    Ok(())
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn a_backup_restores_as_a_whole_when_requests_get_lost(pool: DbPool) -> Result<(), BoxError> {
    interrupted(pool, false).await
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn a_backup_restores_as_a_whole_when_answers_get_lost(pool: DbPool) -> Result<(), BoxError> {
    interrupted(pool, true).await
}
