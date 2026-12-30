use std::cell::RefCell;

use jiff::Timestamp;
use milestones_core::domains::taskies::{
    Accepted, Fields, Kind, MAX_PULL, PairedLabel, PairedTaskCreate, PlanningField, PullPage,
    PullRecord, ReferencePush, Rejected, SyncPage, TaskiesDetails, TaskiesFeed, TimeEntry,
    TimeImport,
};
use milestones_core::{
    ActivitySource, AppLink, AppLinks, DomainError, DomainResult, Edit, Estimate, Label,
    LabelAssignment, LabelFields, LabelScope, LinkApp, Priority, ProjectFields, ProjectHeader,
    Record, Schedule, TaskDetails, TaskStatus, WorkFields, WorkHeader, WorkParent, WorkRepository,
    WorkScope,
};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::rows::{Event, ProjectRow, WorkRow};
use crate::{Store, TaskiesChange, TaskiesScope};

const OWNER: Uuid = Uuid::from_u128(1);
const OTHER: Uuid = Uuid::from_u128(2);

fn record(owner: Uuid) -> Record {
    Record::new(owner, None, Timestamp::from_millisecond(1).unwrap()).unwrap()
}

fn link(id: &str) -> AppLink {
    AppLink::new(
        LinkApp::Taskies,
        "https://tasks.example.com".into(),
        id.into(),
    )
    .unwrap()
}

fn habit() -> AppLink {
    AppLink::new(
        LinkApp::Habits,
        "https://habits.example.com".into(),
        "habit".into(),
    )
    .unwrap()
}

fn change(row: &PullRecord) -> ReferencePush {
    ReferencePush {
        kind: "tasks".into(),
        id: row.id.to_string(),
        base: Some(row.sequence),
        data: row.data().unwrap(),
        completion_for: None,
        title_for: None,
        notes_for: None,
        planning_for: None,
        deletion_for: None,
    }
}

/// Model the storage feed. Only an upload advances a row's position.
#[derive(Default)]
struct Fixture {
    store: Store,
    feed: RefCell<TaskiesFeed>,
}

impl Fixture {
    fn upload(&self) {
        let mut feed = self.feed.borrow_mut();
        for row in self.store.pending().unwrap() {
            let seq = feed.records.len() as i64 + 1;
            feed.records.push((row.kind.into(), row.id, seq));
        }
        self.store.confirm();
    }

    fn project(&self, owner: Uuid) -> Uuid {
        let record = record(owner);
        let header = ProjectHeader::new(
            record,
            None,
            ProjectFields {
                title: "Home".into(),
                ..Default::default()
            },
        )
        .unwrap();
        self.store
            .write(|data| {
                data.projects.set(
                    record.id(),
                    ProjectRow {
                        header,
                        assistant_excluded: false,
                        samples: Default::default(),
                    },
                );
                Ok(())
            })
            .unwrap();
        self.upload();
        record.id()
    }

    fn label(&self, owner: Uuid, scope: LabelScope, deleted: bool) -> Uuid {
        let original = record(owner);
        let row = if deleted {
            Record::restore(
                owner,
                original.id(),
                original.created_at(),
                original.updated_at(),
                2,
                Some(original.updated_at()),
            )
            .unwrap()
        } else {
            original
        };
        let fields = LabelFields {
            name: "Important".into(),
            color: [0, 0, 123],
            description: "Keep this description".into(),
        };
        self.store
            .write(|data| {
                data.labels
                    .set(row.id(), Label::restore(row, scope, fields)?);
                Ok(())
            })
            .unwrap();
        self.upload();
        row.id()
    }

    fn task(
        &self,
        parent: WorkParent,
        reference: Option<AppLink>,
        status: TaskStatus,
        priority: Priority,
    ) -> Uuid {
        let record = record(OWNER);
        let fields = WorkFields {
            title: "Exercise".into(),
            details: TaskDetails {
                description: "Keep **Markdown**".into(),
                priority,
                estimate: Some(Estimate::new(8.0).unwrap()),
                tracked_minutes: Some(27),
                schedule: Schedule::new(None, Some(jiff::civil::date(2026, 2, 3))).unwrap(),
            },
            ..Default::default()
        };
        self.store
            .write(|data| {
                data.work.set(
                    record.id(),
                    WorkRow::new(parent, WorkHeader::restore(record, fields, status)?),
                );
                if let Some(link) = reference {
                    let mut links = AppLinks::default();
                    links.insert(link)?;
                    data.replace_links(record.id(), links);
                }
                Ok(())
            })
            .unwrap();
        self.upload();
        record.id()
    }

    fn linked(&self, project: Uuid) -> Uuid {
        self.task(
            WorkParent::Project(project),
            Some(link("exercise")),
            TaskStatus::InProgress,
            Priority::High,
        )
    }

    fn assign(&self, project: Uuid, task: Uuid, label: Uuid) {
        let record = record(OWNER);
        let assignment = LabelAssignment::new(
            record,
            WorkScope {
                parent: WorkParent::Project(project),
                item_id: task,
            },
            label,
        );
        self.store
            .write(|data| data.assign_label(OWNER, &assignment))
            .unwrap();
        self.upload();
    }

    fn read(
        &self,
        owner: Uuid,
        after: i64,
        scope: TaskiesScope,
        proof: Option<&AppLink>,
    ) -> DomainResult<PullPage> {
        let outcome = self.store.taskies_read(owner, scope, proof);
        Ok(self
            .store
            .taskies_response(owner, after, &self.feed.borrow(), outcome)?
            .page)
    }

    fn pull(&self, owner: Uuid, after: i64) -> PullPage {
        self.read(owner, after, TaskiesScope::Account, None)
            .unwrap()
    }

    fn row(&self, id: Uuid) -> PullRecord {
        self.read(OWNER, 0, TaskiesScope::Task(id), None)
            .unwrap()
            .records
            .remove(0)
    }

    fn history(&self, id: Uuid) -> Vec<Event> {
        let mut events: Vec<_> = self.store.read(|data| {
            data.events
                .values()
                .filter(|row| row.record == id)
                .cloned()
                .collect()
        });
        events.sort_by_key(|event| event.revision);
        events
    }

    fn item(&self, id: Uuid) -> WorkHeader {
        self.store
            .read(|data| data.work.get(id).unwrap().item.clone())
    }

    fn write(&self, owner: Uuid, after: i64, change: TaskiesChange) -> DomainResult<SyncPage> {
        let result = self
            .store
            .taskies_write(owner, after, &self.feed.borrow(), &change)?;
        self.upload();
        self.store
            .taskies_response(owner, after, &self.feed.borrow(), result)
    }

    fn single(&self, owner: Uuid, change: TaskiesChange) -> DomainResult<Accepted> {
        Ok(self.write(owner, 0, change)?.accepted.remove(0))
    }

    fn push(&self, owner: Uuid, id: Uuid, change: ReferencePush) -> DomainResult<SyncPage> {
        self.write(owner, 0, TaskiesChange::Push(vec![change], Some(id)))
    }

    fn invalid(&self, owner: Uuid, id: Uuid, change: ReferencePush) {
        let result = self.push(owner, id, change).unwrap();
        assert!(result.accepted.is_empty());
        assert!(matches!(
            result.rejected.as_slice(),
            [Rejected::Invalid { .. }]
        ));
    }

    fn conflict(&self, id: Uuid, change: ReferencePush) -> Box<PullRecord> {
        let mut result = self.push(OWNER, id, change).unwrap();
        assert!(result.accepted.is_empty());
        let Rejected::Conflict(winner) = result.rejected.remove(0) else {
            panic!("expected a conflict")
        };
        winner
    }

    async fn native_delete(&self, id: Uuid) {
        let (parent, mut item) = self.store.lookup(OWNER, id).await.unwrap().unwrap();
        let edit = edit(&item);
        item.delete(edit).unwrap();
        self.store.save(parent, edit, &item).await.unwrap();
        self.upload();
    }
}

fn edit(item: &WorkHeader) -> Edit {
    Edit {
        owner: OWNER,
        actor: OWNER,
        id: item.id(),
        expected_revision: item.record().revision(),
        at: item.record().updated_at(),
    }
}

#[test]
fn taskies_pull_pages_only_owner_records_and_tracks_assignment_changes() {
    let repo = Fixture::default();
    let project = repo.project(OWNER);
    let task = repo.task(
        WorkParent::Project(project),
        None,
        TaskStatus::Done,
        Priority::Medium,
    );
    let label = repo.label(OWNER, LabelScope::Shared, false);
    let foreign = repo.label(OTHER, LabelScope::Shared, false);
    let first = repo.pull(OWNER, 0);
    assert_eq!(
        first.records.iter().map(|row| row.id).collect::<Vec<_>>(),
        [project, task, label]
    );
    assert!(!first.more);
    assert_eq!(repo.pull(OTHER, 0).records[0].id, foreign);
    repo.assign(project, task, label);
    let page = repo.pull(OWNER, first.cursor);
    assert_eq!(page.records.len(), 1);
    let row = &page.records[0];
    assert_eq!(row.id, task);
    assert_eq!((row.created_at, row.updated_at), (1, 1));
    let Some(Fields::Task {
        labels,
        due,
        completed_at,
        ..
    }) = &row.fields
    else {
        panic!("expected a task")
    };
    assert_eq!(labels, &[label]);
    assert_eq!(due.as_deref(), Some("2026-02-03"));
    assert_eq!(*completed_at, Some(1));
    for _ in 0..=MAX_PULL {
        repo.label(OWNER, LabelScope::Shared, true);
    }
    let next = repo.pull(OWNER, page.cursor);
    assert!(next.more);
    assert_eq!(next.records.len(), MAX_PULL as usize);
    assert!(
        next.records
            .iter()
            .all(|row| row.kind == Kind::Label && row.fields.is_none())
    );
    assert!(
        next.records
            .windows(2)
            .all(|pair| pair[0].sequence < pair[1].sequence)
    );
    let last = repo.pull(OWNER, next.cursor);
    assert!(!last.more);
    assert_eq!(last.records.len(), 1);
    assert!(last.cursor > next.cursor && repo.pull(OWNER, last.cursor).records.is_empty());
}

#[test]
fn taskies_project_preview_is_owner_scoped_and_preserves_subtasks() {
    let repo = Fixture::default();
    let selected = repo.project(OWNER);
    let unrelated = repo.project(OWNER);
    let foreign = repo.project(OTHER);
    let task = repo.linked(selected);
    let child = repo.task(
        WorkParent::Task {
            project_id: selected,
            task_id: task,
        },
        None,
        TaskStatus::Todo,
        Priority::Medium,
    );
    let outside = repo.linked(unrelated);
    let view = |owner, project, task, after| {
        repo.read(owner, after, TaskiesScope::Project(project, task), None)
    };
    let preview = view(OWNER, selected, None, 0).unwrap();
    assert_eq!(
        preview.records.iter().map(|r| r.id).collect::<Vec<_>>(),
        [selected, task, child]
    );
    assert_eq!(preview.records[2].data().unwrap()["parentId"], json!(task));
    assert!(!preview.more);
    let one = view(OWNER, selected, Some(child), 0).unwrap();
    assert_eq!(one.records.len(), 1);
    assert_eq!(one.records[0].id, child);
    assert!(
        view(OWNER, selected, Some(outside), 0)
            .unwrap()
            .records
            .is_empty()
    );
    let next = view(OWNER, selected, None, preview.cursor).unwrap();
    assert_eq!(next.cursor, preview.cursor);
    assert!(next.records.is_empty());
    assert!(view(OWNER, foreign, None, 0).is_err());
    assert!(view(OTHER, selected, None, 0).is_err());
    repo.store
        .write(|data| {
            let row = data.projects.edit(selected).unwrap();
            row.header = ProjectHeader::new(
                *row.record(),
                None,
                ProjectFields {
                    archived: true,
                    ..row.header.fields().clone()
                },
            )?;
            Ok(())
        })
        .unwrap();
    assert!(view(OWNER, selected, None, 0).is_err());
}

#[tokio::test]
async fn taskies_reference_writes_keep_exact_sequences_and_native_data() -> DomainResult<()> {
    let repo = Fixture::default();
    let project = repo.project(OWNER);
    let task = repo.task(
        WorkParent::Project(project),
        Some(habit()),
        TaskStatus::Todo,
        Priority::Medium,
    );
    let row = repo.row(task);
    let add = || {
        let mut push = change(&row);
        push.data["links"]
            .as_array_mut()
            .unwrap()
            .push(json!({"app":"taskies","server":"https://tasks.example.com","id":"exercise"}));
        push
    };
    repo.invalid(OTHER, task, add());
    let mut unsafe_edit = add();
    unsafe_edit.data["title"] = json!("Overwrite");
    repo.invalid(OWNER, task, unsafe_edit);
    for _ in 0..=MAX_PULL {
        repo.label(OWNER, LabelScope::Shared, true);
    }
    let result = repo.write(OWNER, 0, TaskiesChange::Push(vec![add()], None))?;
    assert!(result.page.more && result.accepted[0].sequence > result.page.cursor);
    assert!(result.page.records.iter().all(|row| row.id != task));
    let last = repo.store.last_changes(OWNER, task, 2).await?;
    assert_eq!(last[0].1, "exercise");
    assert!(repo.store.last_changes(OTHER, task, 2).await?.is_empty());
    assert!(repo.store.last_changes(OWNER, task, 1).await?.is_empty());
    assert!(
        repo.read(OTHER, 0, TaskiesScope::Task(task), None)?
            .records
            .is_empty()
    );
    assert!(
        repo.read(OWNER, 0, TaskiesScope::Task(project), None)?
            .records
            .is_empty()
    );
    assert!(repo.push(OWNER, project, add()).is_err());
    let item = repo.item(task);
    assert_eq!(item.fields().title, "Exercise");
    assert_eq!(item.fields().details.estimate, Some(Estimate::new(8.0)?));
    let winner = repo.conflict(task, add());
    assert_eq!(winner.sequence, result.accepted[0].sequence);
    assert_eq!(winner.data().unwrap()["links"], add().data["links"]);
    assert_eq!(repo.store.last_changes(OWNER, task, 2).await?, last);
    let mut remove = change(&winner);
    remove.data = row.data().unwrap();
    let unlink = repo.push(OWNER, task, remove)?;
    assert!(unlink.page.records.is_empty());
    assert_eq!(unlink.page.cursor, unlink.accepted[0].sequence);
    assert_eq!(
        repo.row(task).data().unwrap()["links"],
        row.data().unwrap()["links"]
    );
    assert!(repo.store.last_changes(OWNER, task, 3).await?.is_empty());
    let stale = change(&repo.row(task));
    repo.native_delete(task).await;
    assert!(repo.conflict(task, stale).fields.is_none());
    Ok(())
}

#[tokio::test]
async fn taskies_completion_uses_exact_base_and_native_status_activity() -> DomainResult<()> {
    let repo = Fixture::default();
    let project = repo.project(OWNER);
    let task = repo.linked(project);
    let completion = |row: &PullRecord, done: bool| {
        let mut push = change(row);
        push.data["completedAt"] = if done { json!(42) } else { Value::Null };
        push.completion_for = Some(link("exercise"));
        push
    };
    let before = repo.row(task);
    let mut wrong = completion(&before, true);
    wrong.completion_for = Some(link("other"));
    repo.invalid(OWNER, task, wrong);
    let mut mixed = completion(&before, true);
    mixed.data["title"] = json!("Overwrite");
    repo.invalid(OWNER, task, mixed);
    let accepted = repo.push(OWNER, task, completion(&before, true))?;
    let done = repo.row(task);
    assert_eq!(accepted.accepted[0].sequence, done.sequence);
    assert!(done.data().unwrap()["completedAt"].is_i64());
    assert_eq!(repo.item(task).status(), TaskStatus::Done);
    assert_eq!(
        repo.item(task).fields().details.estimate,
        Some(Estimate::new(8.0)?)
    );
    let last = repo.store.last_changes(OWNER, task, 2).await?;
    assert_eq!(last[0].1, "exercise");
    assert_eq!(
        repo.conflict(task, completion(&before, true)).sequence,
        done.sequence
    );
    assert_eq!(repo.store.last_changes(OWNER, task, 2).await?, last);
    repo.push(OWNER, task, completion(&done, false))?;
    assert_eq!(repo.item(task).status(), TaskStatus::Todo);
    assert_eq!(
        repo.history(task)
            .iter()
            .filter(
                |event| event.source == Some(ActivitySource::Taskies) && event.fields == ["status"]
            )
            .count(),
        2
    );
    let child = repo.task(
        WorkParent::Task {
            project_id: project,
            task_id: task,
        },
        None,
        TaskStatus::Todo,
        Priority::Medium,
    );
    let row = repo.row(task);
    assert!(repo.push(OWNER, task, completion(&row, true)).is_err());
    assert_eq!(repo.row(task).sequence, row.sequence);
    assert!(repo.row(child).data().unwrap()["completedAt"].is_null());
    repo.store
        .change_link(
            WorkParent::Project(project),
            edit(&repo.item(task)),
            milestones_core::LinkChange::Add(habit()),
        )
        .await?;
    repo.upload();
    repo.invalid(OWNER, task, completion(&repo.row(task), true));
    assert_eq!(repo.store.last_changes(OWNER, task, 4).await?.len(), 1);
    Ok(())
}

#[tokio::test]
async fn taskies_recurrence_keeps_one_correctable_summary() -> DomainResult<()> {
    let repo = Fixture::default();
    let project = repo.project(OWNER);
    let task = repo.linked(project);
    let receipt = Uuid::now_v7();
    let summary = |row: &PullRecord, version: u32, total: u32| {
        let mut push = change(row);
        push.completion_for = Some(link("exercise"));
        push.data["recurrenceSummary"] = json!({"id":receipt,"version":version,"total":total,"lastCompletedAt":(total==1).then_some(123),"nextOccurrence":"2027-01-03"});
        push
    };
    let before = repo.row(task);
    let first = repo.push(OWNER, task, summary(&before, 1, 1))?;
    let current = repo.row(task);
    assert!(current.sequence > before.sequence);
    let last = repo.store.last_changes(OWNER, task, 2).await?;
    assert_eq!(
        repo.push(OWNER, task, summary(&current, 1, 1))?.accepted[0].sequence,
        first.accepted[0].sequence
    );
    assert_eq!(repo.store.last_changes(OWNER, task, 2).await?, last);
    repo.conflict(task, summary(&before, 2, 0));
    repo.push(OWNER, task, summary(&current, 2, 0))?;
    assert!(repo.row(task).sequence > current.sequence);
    let history = repo.history(task);
    assert_eq!(history.len(), 2);
    assert!(history.iter().all(|event|event.fields==["links"] && event.source==Some(ActivitySource::Taskies)));
    let summaries = repo.store.recurrence_summaries(OWNER, task).await?;
    assert_eq!(summaries.len(), 1);
    assert_eq!((summaries[0].2.total, summaries[0].2.version), (0, 2));
    assert!(
        repo.store
            .recurrence_summaries(OTHER, task)
            .await?
            .is_empty()
    );
    repo.store
        .change_link(
            WorkParent::Project(project),
            edit(&repo.item(task)),
            milestones_core::LinkChange::Add(habit()),
        )
        .await?;
    repo.upload();
    assert!(
        repo.store
            .recurrence_summaries(OWNER, task)
            .await?
            .is_empty()
    );
    repo.invalid(OWNER, task, summary(&repo.row(task), 3, 1));
    Ok(())
}

#[tokio::test]
async fn taskies_paired_title_keeps_other_milestones_fields() -> DomainResult<()> {
    let repo = Fixture::default();
    let project = repo.project(OWNER);
    let task = repo.linked(project);
    let row = repo.row(task);
    let title = |id: &str| {
        let mut push = change(&row);
        push.title_for = Some(link(id));
        push.data["title"] = json!("Cycle");
        push
    };
    repo.invalid(OTHER, task, title("exercise"));
    repo.invalid(OWNER, task, title("other"));
    let mut mixed = title("exercise");
    mixed.data["notes"] = json!("Overwrite");
    repo.invalid(OWNER, task, mixed);
    repo.push(OWNER, task, title("exercise"))?;
    repo.conflict(task, title("exercise"));
    let mut item = repo.item(task);
    assert_eq!(item.fields().title, "Cycle");
    assert_eq!(item.fields().details.description, "Keep **Markdown**");
    assert_eq!(item.fields().details.estimate, Some(Estimate::new(8.0)?));
    let last = repo.store.last_changes(OWNER, task, 2).await?;
    let edit = edit(&item);
    let mut fields = item.fields().clone();
    fields.title = "Manual title".into();
    item.update(edit, fields, item.status())?;
    repo.store
        .save(WorkParent::Project(project), edit, &item)
        .await?;
    repo.upload();
    assert_eq!(repo.store.last_changes(OWNER, task, 3).await?, last);
    let row = repo.row(task);
    let notes = |text: &str| {
        let mut push = change(&row);
        push.notes_for = Some(link("exercise"));
        push.data["notes"] = json!(text);
        push
    };
    let raw = "  **Cycle**\r\n\r\n- café 🚲\n  ";
    let mut mixed = notes(raw);
    mixed.data["title"] = json!("Unsafe edit");
    repo.invalid(OWNER, task, mixed);
    repo.invalid(OWNER, task, notes(&"🚲".repeat(5_001)));
    repo.push(OWNER, task, notes(raw))?;
    let mut exact = repo.row(task).data().unwrap();
    exact["updatedAt"] = json!(row.updated_at);
    assert_eq!(exact, notes(raw).data);
    repo.conflict(task, notes(raw));
    assert_eq!(
        repo.history(task)
            .iter()
            .map(|event| (event.revision, event.source, event.fields[0].as_str()))
            .collect::<Vec<_>>(),
        [
            (2, Some(ActivitySource::Taskies), "title"),
            (3, None, "title"),
            (4, Some(ActivitySource::Taskies), "description")
        ]
    );
    Ok(())
}

#[tokio::test]
async fn taskies_paired_create_replays_only_the_original_live_task() -> DomainResult<()> {
    let repo = Fixture::default();
    let project = repo.project(OWNER);
    let other = repo.project(OWNER);
    let occupied = repo.label(OWNER, LabelScope::Shared, false);
    let id = Uuid::now_v7();
    let draft = |id, project| {
        TaskiesChange::Create(PairedTaskCreate {
            id,
            project,
            title: "Cycle".into(),
            reference: link("exercise"),
        })
    };
    assert!(matches!(
        repo.single(OTHER, draft(id, project)),
        Err(DomainError::EntityNotFound { .. })
    ));
    let first = repo.single(OWNER, draft(id, project))?;
    let replay = repo.single(OWNER, draft(id, project))?;
    assert_eq!((first.id, first.sequence), (id, replay.sequence));
    let row = repo.row(id).data().unwrap();
    assert_eq!(row["title"], "Cycle");
    assert_eq!(row["links"][0]["id"], "exercise");
    assert!(row["parentId"].is_null());
    let history = repo.history(id);
    assert_eq!(history.len(), 1);
    assert_eq!(
        (history[0].revision, history[0].source, history[0].actor),
        (1, Some(ActivitySource::Taskies), OWNER)
    );
    assert!(history[0].fields.contains(&"links".into()));
    assert_eq!(repo.store.last_changes(OWNER, id, 1).await?.len(), 1);
    for change in [draft(id, other), draft(occupied, project)] {
        assert!(
            matches!(repo.single(OWNER,change),Err(DomainError::BusinessRule{rule_code,..}) if rule_code=="PAIRED_CREATE_CONFLICT")
        );
    }
    repo.native_delete(id).await;
    assert!(
        matches!(repo.single(OWNER,draft(id,project)),Err(DomainError::BusinessRule{rule_code,..}) if rule_code=="PAIRED_CREATE_CONFLICT")
    );
    assert!(repo.row(id).fields.is_none());
    Ok(())
}

#[test]
fn taskies_paired_planning_only_changes_lossless_fields_on_the_exact_base() -> DomainResult<()> {
    let repo = Fixture::default();
    let project = repo.project(OWNER);
    let task = repo.linked(project);
    let low = repo.task(
        WorkParent::Project(project),
        Some(link("exercise")),
        TaskStatus::Todo,
        Priority::Low,
    );
    let schedule = |row: &PullRecord| {
        let mut push = change(row);
        push.planning_for = Some((link("exercise"), PlanningField::Schedule));
        push.data["start"] = json!({"date":"2026-12-20","time":null});
        push.data["due"] = json!({"date":"2026-12-26","time":null});
        push
    };
    let priority = |row: &PullRecord| {
        let mut push = change(row);
        push.planning_for = Some((link("exercise"), PlanningField::Priority));
        push.data["priority"] = json!(1);
        push
    };
    let initial = repo.row(task);
    repo.push(OWNER, task, schedule(&initial))?;
    repo.conflict(task, schedule(&initial));
    let current = repo.row(task);
    let mut timed = schedule(&current);
    timed.data["due"] = json!({"date":"2026-12-27","time":"09:00:00"});
    repo.invalid(OWNER, task, timed);
    let mut mixed = priority(&current);
    mixed.data["notes"] = json!("Replace");
    repo.invalid(OWNER, task, mixed);
    repo.invalid(OTHER, task, priority(&current));
    repo.push(OWNER, task, priority(&current))?;
    let updated = repo.row(task).data().unwrap();
    assert_eq!(updated["priority"], 1);
    for field in ["start", "due", "notes"] {
        assert_eq!(updated[field], current.data().unwrap()[field]);
    }
    assert_eq!(
        repo.item(task).fields().details.estimate,
        Some(Estimate::new(8.0)?)
    );
    repo.invalid(OWNER, low, priority(&repo.row(low)));
    let history = repo.history(task);
    assert_eq!(history.len(), 2);
    assert!(
        history
            .iter()
            .all(|row| row.source == Some(ActivitySource::Taskies))
    );
    Ok(())
}

#[tokio::test]
async fn taskies_paired_deletion_uses_leaf_proof_and_exact_revision_without_cascading()
-> DomainResult<()> {
    let repo = Fixture::default();
    let project = repo.project(OWNER);
    let leaf = repo.linked(project);
    let parent = repo.task(
        WorkParent::Project(project),
        Some(link("walk")),
        TaskStatus::Todo,
        Priority::High,
    );
    let child = repo.task(
        WorkParent::Task {
            project_id: project,
            task_id: parent,
        },
        Some(link("footpaths")),
        TaskStatus::Todo,
        Priority::Medium,
    );
    let label = repo.label(OWNER, LabelScope::Shared, false);
    repo.assign(project, leaf, label);
    let proof = |actor, id, reference: &str| {
        repo.read(actor, 0, TaskiesScope::Task(id), Some(&link(reference)))
            .unwrap()
    };
    let source = proof(OWNER, leaf, "exercise");
    assert!(source.records[0].fields.is_some());
    assert!(proof(OTHER, leaf, "exercise").records.is_empty());
    assert!(proof(OWNER, leaf, "walk").records.is_empty());
    assert!(proof(OWNER, parent, "walk").records.is_empty());
    let delete = |row: &PullRecord, reference: &str| {
        let mut push = change(row);
        push.data = Value::Null;
        push.deletion_for = Some(link(reference));
        push
    };
    let mut stale = delete(&source.records[0], "exercise");
    stale.base = Some(source.cursor - 1);
    repo.conflict(leaf, stale);
    repo.invalid(OWNER, leaf, delete(&source.records[0], "walk"));
    assert!(
        matches!(repo.push(OWNER,parent,delete(&repo.row(parent),"walk")),Err(DomainError::BusinessRule{rule_code,..}) if rule_code=="PAIRED_DELETE_UNAVAILABLE")
    );
    assert!(repo.row(child).fields.is_some());
    let accepted = repo.push(OWNER, leaf, delete(&source.records[0], "exercise"))?;
    let deleted = proof(OWNER, leaf, "exercise");
    assert!(deleted.records[0].fields.is_none());
    assert!(deleted.cursor >= accepted.accepted[0].sequence);
    assert_eq!(repo.history(leaf)[0].source, Some(ActivitySource::Taskies));
    repo.native_delete(parent).await;
    assert!(repo.row(child).fields.is_none());
    assert!(proof(OWNER, parent, "walk").records.is_empty());
    assert!(proof(OWNER, child, "footpaths").records.is_empty());
    Ok(())
}

#[tokio::test]
async fn taskies_time_snapshots_replace_only_the_original_pair_and_preserve_manual_time()
-> DomainResult<()> {
    let repo = Fixture::default();
    let task = repo.linked(repo.project(OWNER));
    let source = Uuid::now_v7();
    let entry = TimeEntry {
        id: "session".into(),
        started_at: 20,
        ended_at: Some(5020),
        paused_at: None,
        paused_ms: 500,
        note: "Keep this note".into(),
        created_at: 20,
        updated_at: 5020,
    };
    let snapshot = |base, generation, source_owner, entries| {
        TaskiesChange::Time(TimeImport {
            task,
            base,
            reference: link("exercise"),
            source_owner,
            task_created_at: 1,
            generation,
            entries,
        })
    };
    let base = repo.row(task).sequence;
    assert!(
        repo.single(OTHER, snapshot(base, 11, source, vec![entry.clone()]))
            .is_err()
    );
    let first = repo
        .single(OWNER, snapshot(base, 11, source, vec![entry.clone()]))?
        .sequence;
    assert!(first > base);
    let read = repo
        .store
        .time_entries(OWNER, task, &link("exercise"))
        .await?;
    assert_eq!(read, [entry]);
    assert_eq!(read[0].elapsed_ms(), Some(4500));
    assert!(
        repo.store
            .time_entries(OTHER, task, &link("exercise"))
            .await
            .is_err()
    );
    assert_eq!(
        repo.single(OWNER, snapshot(first, 11, source, read.clone()))?
            .sequence,
        first
    );
    assert!(
        repo.single(OWNER, snapshot(first, 11, source, vec![]))
            .is_err()
    );
    assert_eq!(
        repo.single(OWNER, snapshot(first, 12, source, read.clone()))?
            .sequence,
        first
    );
    assert!(
        repo.single(OWNER, snapshot(first, 13, OTHER, vec![]))
            .is_err()
    );
    let removed = repo
        .single(OWNER, snapshot(first, 13, source, vec![]))?
        .sequence;
    assert!(removed > first);
    assert!(
        repo.store
            .time_entries(OWNER, task, &link("exercise"))
            .await?
            .is_empty()
    );
    assert!(
        repo.single(OWNER, snapshot(removed, 12, source, read))
            .is_err()
    );
    let item = repo.item(task);
    assert_eq!(item.fields().details.tracked_minutes, Some(27));
    assert_eq!(item.fields().details.estimate, Some(Estimate::new(8.0)?));
    let mut unlink = change(&repo.row(task));
    unlink.data["links"] = json!([]);
    assert_eq!(repo.push(OWNER, task, unlink)?.accepted.len(), 1);
    assert!(repo.store.time_links(OWNER, task).await?.is_empty());
    assert!(
        !String::from_utf8(repo.store.content("work_links", task)?.unwrap().bytes)
            .unwrap()
            .contains("generation")
    );
    Ok(())
}

#[test]
fn taskies_label_links_require_the_current_pair_and_the_label_scope() -> DomainResult<()> {
    let repo = Fixture::default();
    let project = repo.project(OWNER);
    let outside = repo.project(OWNER);
    let task = repo.linked(project);
    let label = repo.label(OWNER, LabelScope::Shared, false);
    let blocked = repo.label(OWNER, LabelScope::Project(outside), false);
    let eligible = repo.read(OWNER, 0, TaskiesScope::Labels(project), None)?;
    assert_eq!(
        eligible
            .records
            .iter()
            .map(|row| row.id)
            .collect::<Vec<_>>(),
        [label]
    );
    let before = repo.pull(OWNER, 0);
    let sequence = |id| {
        before
            .records
            .iter()
            .find(|row| row.id == id)
            .unwrap()
            .sequence
    };
    let edit = |label, base, task_base, linked, assign_project| {
        TaskiesChange::Label(PairedLabel {
            label,
            base,
            task,
            task_base,
            task_reference: link("exercise"),
            label_reference: link("tag"),
            linked,
            assign_project,
        })
    };
    let base = sequence(label);
    let task_base = sequence(task);
    assert!(
        repo.single(OTHER, edit(label, base, task_base, true, None))
            .is_err()
    );
    assert!(
        repo.single(
            OWNER,
            edit(blocked, sequence(blocked), task_base, true, None)
        )
        .is_err()
    );
    assert!(
        repo.single(OWNER, edit(label, base, task_base + 1, true, None))
            .is_err()
    );
    assert!(
        repo.single(OWNER, edit(label, base, task_base, true, Some(project)))
            .is_err()
    );
    let saved = repo
        .single(OWNER, edit(label, base, task_base, true, None))?
        .sequence;
    assert!(
        repo.single(OWNER, edit(label, base, task_base, false, None))
            .is_err()
    );
    let linked = repo
        .pull(OWNER, base)
        .records
        .into_iter()
        .find(|row| row.id == label)
        .unwrap()
        .data()
        .unwrap();
    assert_eq!(linked["projectId"], Value::Null);
    assert_eq!(
        linked["links"],
        json!([{"app":"taskies","server":"https://tasks.example.com","id":"tag"}])
    );
    let fields = repo
        .store
        .read(|data| data.labels.get(label).unwrap().clone());
    assert_eq!(
        (fields.name(), fields.color(), fields.description()),
        ("Important", [0, 0, 123], "Keep this description")
    );
    assert_eq!(
        repo.single(OWNER, edit(label, saved, task_base, true, None))?
            .sequence,
        saved
    );
    assert!(
        repo.single(OWNER, edit(label, saved, task_base, true, Some(outside)))
            .is_err()
    );
    let assigned = repo.single(OWNER, edit(label, saved, task_base, true, Some(project)))?;
    assert_eq!(assigned.id, task);
    assert!(assigned.sequence > task_base);
    assert_eq!(repo.row(task).data().unwrap()["labels"], json!([label]));
    let again = repo.single(
        OWNER,
        edit(label, saved, assigned.sequence, true, Some(project)),
    )?;
    assert_eq!(again.sequence, assigned.sequence);
    assert!(
        repo.single(OWNER, edit(label, saved, assigned.sequence, false, None))?
            .sequence
            > saved
    );
    assert_eq!(repo.row(task).sequence, assigned.sequence);
    Ok(())
}
