//! Peer changes go through the same planning store as an ordinary device.

use std::sync::Arc;

use jiff::Timestamp;
use milestones_core::domains::taskies::{
    PairedLabel, PairedTaskCreate, ReferencePush, TaskiesDetails, TaskiesFeed, TimeEntry,
    TimeImport,
};
use milestones_core::{AppLink, DomainResult, LabelFields, LabelScope, LinkApp, ProjectFields};
use milestones_device::{Store, TaskiesChange, TaskiesScope, planning};
use milestones_middleware::People;
use serde_json::{Value, json};
use uuid::Uuid;

const OWNER: Uuid = Uuid::from_u128(77);

fn reference(id: &str) -> AppLink {
    AppLink::new(
        LinkApp::Taskies,
        "https://tasks.example/home".into(),
        id.to_owned(),
    )
    .unwrap()
}

fn projected(store: &Store, feed: &TaskiesFeed, task: Uuid) -> Value {
    let outcome = store.taskies_read(OWNER, TaskiesScope::Task(task), None);
    let response = store.taskies_response(OWNER, 0, feed, outcome).unwrap();
    response.page.records[0].data().unwrap()
}

#[tokio::test]
async fn paired_details_are_private_survive_sync_and_disappear_on_unlink() -> DomainResult<()> {
    let store = Store::default();
    let services = planning(&store, People::new(Arc::new(store.clone())));
    let project = services
        .projects
        .create(
            OWNER,
            None,
            Timestamp::now(),
            None,
            ProjectFields {
                title: "Growing season".into(),
                ..Default::default()
            },
        )
        .await?
        .id();
    let label = services
        .labels
        .create(
            OWNER,
            LabelScope::Project(project),
            None,
            Timestamp::now(),
            LabelFields {
                name: "Spring".into(),
                ..Default::default()
            },
        )
        .await?
        .id();
    let task = Uuid::now_v7();
    let link = reference(" Water/日 ");
    let mut feed = TaskiesFeed {
        records: vec![("project".into(), project, 1), ("label".into(), label, 2)],
        ..Default::default()
    };
    let create = TaskiesChange::Create(PairedTaskCreate {
        id: task,
        project,
        title: "Sow herbs".into(),
        reference: link.clone(),
    });
    assert!(
        store
            .taskies_write(Uuid::now_v7(), 0, &feed, &create)
            .is_err()
    );
    store.taskies_write(OWNER, 0, &feed, &create)?;
    feed.records.push(("work".into(), task, 3));
    let label_change = |base, assign_project| {
        TaskiesChange::Label(PairedLabel {
            label,
            base,
            task,
            task_base: 3,
            task_reference: link.clone(),
            label_reference: reference("Spring"),
            linked: true,
            assign_project,
        })
    };
    let outcome = store.taskies_write(OWNER, 0, &feed, &label_change(2, None))?;
    assert_eq!(outcome.accepted_kind(), "labels");
    feed.records.push(("label".into(), label, 4));
    let outcome = store.taskies_write(OWNER, 0, &feed, &label_change(4, Some(project)))?;
    let assignment = store
        .pending()?
        .into_iter()
        .find(|row| row.kind == "label_assignment")
        .unwrap();
    feed.records
        .push(("label_assignment".into(), assignment.id, 5));
    assert_eq!(
        store.taskies_response(OWNER, 0, &feed, outcome)?.accepted[0].sequence,
        5
    );
    assert_eq!(projected(&store, &feed, task)["labels"], json!([label]));

    let time = |source_owner, base| {
        TaskiesChange::Time(TimeImport {
            task,
            base,
            source_owner,
            reference: link.clone(),
            task_created_at: 1,
            generation: 1,
            entries: vec![TimeEntry {
                id: "one".into(),
                started_at: 1,
                ended_at: Some(601),
                paused_at: None,
                paused_ms: 0,
                note: "Private note".into(),
                created_at: 1,
                updated_at: 601,
            }],
        })
    };
    let remote = Uuid::now_v7();
    store.taskies_write(OWNER, 0, &feed, &time(remote, 5))?;
    feed.records.push(("work".into(), task, 6));
    assert!(
        store
            .taskies_write(OWNER, 0, &feed, &time(Uuid::now_v7(), 6))
            .is_err()
    );

    let push = |data, base, completion_for| {
        TaskiesChange::Push(
            vec![ReferencePush {
                kind: "tasks".into(),
                id: task.to_string(),
                base: Some(base),
                data,
                completion_for,
                title_for: None,
                notes_for: None,
                planning_for: None,
                deletion_for: None,
            }],
            Some(task),
        )
    };
    let mut data = projected(&store, &feed, task);
    data["recurrenceSummary"] = json!({"id":Uuid::now_v7(),"version":3,"total":1,"lastCompletedAt":100,"nextOccurrence":"2027-01-03"});
    store.taskies_write(OWNER, 0, &feed, &push(data, 6, Some(link.clone())))?;
    feed.records.push(("work".into(), task, 7));

    let saved = store.pending()?;
    for row in &saved {
        if row.kind != "work_links" {
            let text = String::from_utf8_lossy(row.content.as_deref().unwrap_or_default());
            assert!(!text.contains("Private note") && !text.contains(" Water/日 "));
        }
    }
    let second = Store::default();
    second.load(
        saved
            .iter()
            .map(|row| (row.kind, row.id, row.content.as_deref())),
    )?;
    assert_eq!(
        second.time_entries(OWNER, task, &link).await?[0].note,
        "Private note"
    );
    assert_eq!(
        second.recurrence_summaries(OWNER, task).await?[0].2.total,
        1
    );
    assert!(
        second
            .time_entries(Uuid::now_v7(), task, &link)
            .await
            .is_err()
    );
    let mut data = projected(&second, &feed, task);
    data["links"] = json!([]);
    second.taskies_write(OWNER, 0, &feed, &push(data, 7, None))?;
    assert!(second.time_entries(OWNER, task, &link).await.is_err());
    assert!(second.recurrence_summaries(OWNER, task).await?.is_empty());
    Ok(())
}
