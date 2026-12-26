use super::*;

use axum::body::Body;
use axum::http::{HeaderValue, Request};
use axum::response::IntoResponse;
use milestones_core::domains::taskies::Fields;
use milestones_core::{AppLinks, Priority};
use serde_json::json;

use crate::helpers::testing::{app_with, config, get, send};

#[test]
fn gate_requires_opt_in_and_one_exact_header_on_native_route() {
    let mut headers = HeaderMap::new();
    assert!(gate(true, false, &headers).is_err());
    for value in ["0", "true", "1,1"] {
        headers.insert(&LINK_HEADER, HeaderValue::from_static(value));
        assert!(gate(true, false, &headers).is_err());
    }
    headers.insert(&LINK_HEADER, HeaderValue::from_static("1"));
    assert!(gate(true, false, &headers).is_ok());
    assert!(gate(false, false, &headers).is_err());
    assert!(gate(true, true, &headers).is_err());
    headers.append(&LINK_HEADER, HeaderValue::from_static("1"));
    assert!(gate(true, false, &headers).is_err());
}

#[tokio::test]
async fn capability_advertises_only_enabled_pull() {
    let path = "/api/v1/links/taskies";
    let disabled = get(app_with(config()).await, path).await;
    assert_eq!(disabled.status, StatusCode::FORBIDDEN);
    let enabled = get(
        app_with(crate::AppConfig {
            taskies_links_enabled: true,
            ..config()
        })
        .await,
        path,
    )
    .await;
    assert_eq!(enabled.status, StatusCode::OK);
    assert_eq!(enabled.headers["cache-control"], "private, no-store");
    assert_eq!(
        enabled.body,
        json!({"app": "milestones", "enabled": true, "mode": "pull", "referenceWrites": false, "completionWrites": false, "leafCompletionWrites": false, "recurrenceWrites": false, "titleWrites": false, "notesWrites": false, "pairedTaskCreates": false, "planningWrites": false, "deletionWrites": false, "projectPreviews": true, "timeWrites": false, "labelLinks": false})
    );
}

#[tokio::test]
async fn capabilities_respect_separate_write_permissions() {
    for references in [false, true] {
        let router = app_with(crate::AppConfig {
            taskies_links_enabled: true,
            taskies_reference_writes_enabled: references,
            taskies_task_creates_enabled: true,
            taskies_task_deletions_enabled: false,
            ..config()
        })
        .await;
        let reply = get(router, "/api/v1/links/taskies").await;
        assert_eq!(reply.status, StatusCode::OK);
        for feature in [
            "referenceWrites",
            "timeWrites",
            "labelLinks",
            "pairedTaskCreates",
            "recurrenceWrites",
            "titleWrites",
        ] {
            assert_eq!(reply.body[feature], references, "{feature}");
        }
        assert_eq!(reply.body["deletionWrites"], false);
    }
}

#[tokio::test]
async fn marked_requests_still_require_a_session() {
    let app = app_with(crate::AppConfig {
        taskies_links_enabled: true,
        ..config()
    })
    .await;
    let request = Request::post("/api/v1/sync")
        .header(&LINK_HEADER, "1")
        .header("content-type", "application/json")
        .body(Body::from("{}"))
        .unwrap();
    assert_eq!(send(app, request).await.status, StatusCode::UNAUTHORIZED);
}

#[test]
fn preview_refuses_writes_and_requires_safe_change_revisions() {
    let change = || WirePush {
        kind: "tasks".into(),
        id: "one".into(),
        base: Some(1 << 53),
        data: Value::Null,
        updated_at: 1,
        completion_for: None,
        notes_for: None,
        title_for: None,
        planning_for: None,
        deletion_for: None,
    };
    for (writes, status) in [
        (true, StatusCode::BAD_REQUEST),
        (false, StatusCode::UNPROCESSABLE_ENTITY),
    ] {
        let refused = references(vec![change()], writes).unwrap_err();
        assert_eq!(refused.into_response().status(), status);
    }
}

#[test]
fn project_preview_only_allows_cursor_and_optional_task_filter() {
    let (project, task) = (Uuid::now_v7(), Uuid::now_v7());
    let action = |body: Value| {
        let request: SyncRequest = serde_json::from_value(body).unwrap();
        request.action()
    };
    let preview = action(json!({"projectId": project, "taskId": task, "cursor": 42}));
    assert!(matches!(
        preview,
        Ok(SyncAction::Project(id, Some(item))) if (id, item) == (project, task)
    ));
    let push = json!([{"kind": "tasks", "id": "ignored", "data": null, "updatedAt": 1}]);
    let deletion = json!({"taskId": task, "server": "https://tasks.example.com", "id": "one"});
    for other in [
        json!({"projectId": project, "push": push}),
        json!({"projectId": project, "pairedDeletionState": deletion}),
        json!({"labelsProjectId": project, "projectId": project}),
        json!({"pairedDeletionState": deletion, "cursor": 1}),
        json!({"pairedDeletionState": deletion, "taskId": task}),
    ] {
        let error = HttpError::from(action(other).err().expect("one request asks for one thing"));
        assert_eq!(error.into_response().status(), StatusCode::BAD_REQUEST);
    }
}

#[test]
fn serializes_taskies_calendar_dates_parent_and_tombstone() {
    let project = Uuid::from_u128(1);
    let parent = Uuid::from_u128(2);
    let task = Uuid::from_u128(3);
    let label = Uuid::from_u128(4);
    let reply: SyncResponse = PullPage {
        cursor: 31,
        records: vec![
            PullRecord {
                id: task,
                kind: Kind::Task,
                sequence: 30,
                created_at: 1000,
                updated_at: 3000,
                fields: Some(Fields::Task {
                    project,
                    parent: Some(parent),
                    title: "Child".into(),
                    notes: "first\nsecond".into(),
                    start: Some("2026-01-03".into()),
                    due: None,
                    priority: Priority::Urgent,
                    completed_at: Some(2000),
                    order: 0,
                    labels: vec![label],
                    links: AppLinks::default(),
                }),
            },
            PullRecord {
                id: label,
                kind: Kind::Label,
                sequence: 31,
                created_at: 1000,
                updated_at: 3000,
                fields: None,
            },
        ],
        more: true,
    }
    .into();
    assert_eq!(
        serde_json::to_value(reply).unwrap(),
        json!({
            "cursor": 31, "accepted": [], "rejected": [], "more": true,
            "pull": [
                { "kind": "tasks", "id": task, "seq": 30, "updatedAt": 3000, "data": {
                    "id": task, "projectId": project, "parentId": parent, "sectionId": null,
                    "title": "Child", "notes": "first\nsecond", "start": { "date": "2026-01-03", "time": null },
                    "due": null, "priority": 1, "completedAt": 2000, "order": 0, "labels": [label],
                    "createdAt": 1000, "updatedAt": 3000, "links": []
                }},
                { "kind": "labels", "id": label, "seq": 31, "updatedAt": 3000, "data": null }
            ]
        })
    );
}

#[test]
fn paired_create_uses_delimited_accounts_and_the_source_creation_time() {
    let owner = Uuid::parse_str("5dd911bc-59fa-450f-8b10-d472dd0316ec").unwrap();
    let draft = |created_at| WireCreate {
        project_id: Uuid::parse_str("01934567-89ab-7cde-8fab-123456789abc").unwrap(),
        title: "Cycle".into(),
        taskies_server: "https://tasks.example.com".into(),
        taskies_owner: Uuid::parse_str("7fd55387-74eb-4cbc-b070-518435babfc9").unwrap(),
        taskies_id: "exercise".into(),
        created_at,
    };
    let created = draft(1_700_000_000_000).bind(owner).unwrap();
    assert_eq!(
        created.id.to_string(),
        "018bcfe5-6800-711b-b7aa-fa97a5c2c32c"
    );
    assert_eq!(created.reference.id(), "exercise");
    assert!(draft(-1).bind(owner).is_err());
    assert!(draft(253_402_300_800_000).bind(owner).is_err());
    let mut wrong = draft(1_700_000_000_000);
    wrong.taskies_owner = Uuid::nil();
    assert!(wrong.bind(owner).is_err());
    let mut another_project = draft(1_700_000_000_000);
    another_project.project_id = Uuid::now_v7();
    assert_eq!(another_project.bind(owner).unwrap().id, created.id);
}
