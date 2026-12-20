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
        json!({"app": "milestones", "enabled": true, "mode": "pull", "referenceWrites": false, "completionWrites": false, "recurrenceWrites": false, "titleWrites": false})
    );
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
    let request = SyncRequest {
        task_id: None,
        cursor: 0,
        push: vec![WirePush {
            kind: "tasks".into(),
            id: "one".into(),
            base: Some(1 << 53),
            data: Value::Null,
            updated_at: 1,
            completion_for: None,
            title_for: None,
        }],
    };
    assert_eq!(
        request.writes(true).unwrap_err().into_response().status(),
        StatusCode::BAD_REQUEST
    );
    let request = SyncRequest {
        task_id: None,
        cursor: 0,
        push: vec![],
    };
    assert_eq!(
        request.writes(false).unwrap_err().into_response().status(),
        StatusCode::UNPROCESSABLE_ENTITY
    );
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
