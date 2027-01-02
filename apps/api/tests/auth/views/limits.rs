//! Device filter boundaries and cancellation of a guarded server read.

use std::collections::BTreeMap;
use std::io::Cursor;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::extract::Request;
use axum::http::StatusCode;
use axum::http::header::ETAG;
use axum::middleware::{Next, from_fn};
use jiff::{Timestamp, ToSpan, tz::TimeZone};
use milestones_api::helpers::serve::{Limits, serve};
use milestones_backup::Writer;
use milestones_core::BoxError;
use milestones_database::DbPool;
use serde_json::json;
use tokio::io::AsyncWriteExt;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;
use tokio::time::timeout;
use uuid::Uuid;

use crate::data;
use crate::encrypted::{create, line, start};
use crate::resources::{Client, failure, raw_sessions, sessions};
use crate::sealed::{page_records, record_page};
use crate::tasks::{create_item, project};

const CREATED: i64 = 0;
const CYCLES: i64 = 3;
const TASKS: usize = 1;

fn imported_calendar(project: Uuid, field: Uuid) -> Result<(Vec<String>, Uuid), BoxError> {
    let today = TimeZone::UTC.to_datetime(Timestamp::now()).date();
    let next = Uuid::now_v7();
    let mut cycles = Vec::new();
    for index in 0..CYCLES {
        let id = if index == CYCLES / 2 + 1 {
            next
        } else {
            Uuid::now_v7()
        };
        let day = today.checked_add((index - CYCLES / 2).days())?.to_string();
        cycles.push(
            json!({
                "id":id,"projectId":project,"fieldId":field,"fieldType":"iteration",
                "ordinal":index+1,"firstDate":day,"lastDate":day,"durationDays":1,"name":null
            })
            .to_string(),
        );
    }
    Ok((cycles, next))
}

fn created(id: Uuid, kind: &str) -> String {
    json!({
        "recordId":id,"kind":kind,"revision":"1","occurredAt":CREATED,
        "title":true,"description":false,"icon":false,"color":false,"sortOrder":false,
        "goalLink":false,"readme":false,"startDate":false,"endDate":false,"archived":false,
        "status":false,"progress":false,"views":false,"deleted":false,"priority":false,
        "estimate":false,"trackedMinutes":false,"fields":false,"customFields":false,
        "links":false,"assignees":false,"project":false
    })
    .to_string()
}

fn imported_work(
    project: Uuid,
    field: Uuid,
    next: Uuid,
) -> (Vec<String>, Vec<String>, Vec<String>) {
    let mut tasks = Vec::with_capacity(TASKS);
    let mut values = Vec::with_capacity(TASKS);
    let mut activity = Vec::with_capacity(TASKS + 1);
    activity.push(created(project, "project"));
    for rank in 0..TASKS {
        let id = Uuid::now_v7();
        activity.push(created(id, "task"));
        tasks.push(
            json!({
                "id":id,"revision":"1","createdAt":CREATED,"updatedAt":CREATED,"projectId":project,
                "parentId":null,"title":"Plant","description":"","status":"todo",
                "priority":"medium","sortOrder":rank,"startDate":null,"dueDate":null,
                "estimatePoints":null,"trackedMinutes":null
            })
            .to_string(),
        );
        values.push(json!({
            "projectId":project,"taskId":id,"fieldId":field,"fieldType":"iteration",
            "textValue":null,"dateValue":null,"numberValue":null,"optionId":null,"iterationId":next
        }).to_string());
    }
    (tasks, values, activity)
}

fn imported_view(project: Uuid) -> Vec<String> {
    vec![json!({
        "id":Uuid::now_v7(),"revision":"1","createdAt":CREATED,"updatedAt":CREATED,"projectId":project,
        "title":"Table","layout":"table","taskFilter":"","sortOrder":0,"boardColumnFieldId":null,
        "boardSwimlane":"none","tableGrouping":"none","roadmapStartFieldId":null,
        "roadmapEndFieldId":null,"sortField":null,"sortDirection":null,"thenField":null,
        "thenDirection":null
    }).to_string()]
}

fn full_import(project: Uuid) -> Result<Vec<u8>, BoxError> {
    let field = Uuid::now_v7();
    let projects = vec![
        json!({
            "id":project,"revision":"1","createdAt":CREATED,"updatedAt":CREATED,"title":"Garden",
            "goalId":null,"shortDescription":"","readme":"","icon":"","color":null,
            "startDate":null,"endDate":null,"archived":false,"status":"open"
        })
        .to_string(),
    ];
    let fields = vec![
        json!({
            "id":field,"revision":"1","createdAt":CREATED,"updatedAt":CREATED,"projectId":project,
            "fieldType":"iteration","title":"Cycle","sortOrder":0,"unit":null,
            "autoDurationDays":null,"autoBreakDays":null
        })
        .to_string(),
    ];
    let (cycles, next) = imported_calendar(project, field)?;
    let (tasks, values, activity) = imported_work(project, field, next);
    let collections = BTreeMap::from([
        ("projects", projects),
        ("fields", fields),
        ("views", imported_view(project)),
        ("fieldIterations", cycles),
        ("tasks", tasks),
        ("fieldValues", values),
        ("activity", activity),
    ]);
    Ok(Writer::new(Cursor::new(Vec::new()))
        .finish(collections, None, false)?
        .into_inner())
}

fn maximum_filter() -> String {
    let mut filter = "-iteration:@next,@next".to_owned();
    for index in 0..31 {
        filter.push_str(&format!(" -label:{index:02}{}", "x".repeat(55)));
    }
    filter.push_str(&"x".repeat(2048 - filter.len()));
    filter
}

fn filtered(path: &str, filter: &str) -> String {
    format!("{path}?filter={}", filter.replace(' ', "%20"))
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn maximum_filter_is_evaluated_on_the_device_within_the_account(
    pool: DbPool,
) -> Result<(), BoxError> {
    let (router, user, admin) = sessions(pool).await;
    let owner = Client {
        router: &router,
        token: data(&user, "token"),
    };
    let other = Client {
        router: &router,
        token: data(&admin, "token"),
    };
    let project = Uuid::now_v7();
    let archive = full_import(project)?;
    let (device, _) = start(&line(&router, &user, false), &user).await;
    let imported = device.restore_backup(archive, None, None).await?;
    assert_eq!(imported.tasks, TASKS as u32);
    let path = format!("/api/v1/projects/{project}/tasks");
    let unfiltered = owner.get(&path).await;
    assert_eq!(unfiltered.status, StatusCode::OK, "{}", unfiltered.body);
    assert_eq!(unfiltered.body["total"], TASKS);

    let filter = maximum_filter();
    assert_eq!(filter.len(), 2048);
    assert_eq!(filter.split_whitespace().count(), 32);
    let maximum = filtered(&path, &filter);
    let page = owner.get(&maximum).await;
    assert_eq!(page.status, StatusCode::OK, "{}", page.body);
    assert_eq!(page.body, json!({"items":[],"total":0}));
    failure(
        &other.get(&maximum).await,
        StatusCode::NOT_FOUND,
        "ENTITY_NOT_FOUND",
    );
    for too_large in [format!("{filter}x"), "-label:unused ".repeat(33)] {
        failure(
            &owner.get(&filtered(&path, &too_large)).await,
            StatusCode::BAD_REQUEST,
            "VALIDATION_ERROR",
        );
    }
    assert_eq!(owner.get(&path).await.body, unfiltered.body);
    Ok(())
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn disconnect_drops_one_pending_sealed_read(pool: DbPool) -> Result<(), BoxError> {
    let (router, user, _) = raw_sessions(pool).await;
    let (device, _) = start(&line(&router, &user, false), &user).await;
    let goal = create(&device, "/api/v1/goals", json!({"title":"Garden"})).await;
    let path = "/api/v1/sealed/records";
    let body = json!({"spaces": [{"id": goal, "after": 0}]}).to_string();
    let token = data(&user, "token");
    let (entered, waiting) = oneshot::channel();
    let (held, cancelled) = oneshot::channel::<()>();
    let signals = Arc::new(Mutex::new(Some((entered, held))));
    let gate = router.layer(from_fn(move |request: Request, next: Next| {
        let signals = Arc::clone(&signals);
        async move {
            let first = signals.lock().expect("test request gate").take();
            if let Some((entered, held)) = first {
                let _ = entered.send(());
                std::future::pending::<()>().await;
                drop(held);
            }
            next.run(request).await
        }
    }));
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let address = listener.local_addr()?;
    let (stop, stopped) = oneshot::channel();
    let server = tokio::spawn(serve(listener, gate.clone(), Limits::default(), async {
        let _ = stopped.await;
    }));
    let mut stream = TcpStream::connect(address).await?;
    stream
        .write_all(
            format!(
                "POST {path} HTTP/1.1\r\nHost: {address}\r\nAuthorization: Bearer {token}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
                body.len()
            )
            .as_bytes(),
        )
        .await?;
    timeout(Duration::from_secs(5), waiting).await??;
    drop(stream);
    assert!(timeout(Duration::from_secs(5), cancelled).await?.is_err());

    let owner = Client {
        router: &gate,
        token,
    };
    let read = record_page(&owner, &goal, 0).await;
    assert_eq!(read.status, StatusCode::OK, "{}", read.body);
    assert!(read.body["total"].as_u64().expect("record count") > 0);
    assert!(
        page_records(&read.body)
            .iter()
            .any(|record| record["kind"] == "goal" && record["id"] == goal.as_str())
    );
    stop.send(()).expect("server still running");
    server.await??;
    Ok(())
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn excluded_labels_remain_disjunctive_with_other_filters(pool: DbPool) {
    let (router, user, _) = sessions(pool).await;
    let owner = Client {
        router: &router,
        token: data(&user, "token"),
    };
    let project = project(&owner).await;
    let tasks = format!("{project}/tasks");
    let mut labels = BTreeMap::new();
    for name in ["Night", "Archived", "Keep"] {
        let reply = owner
            .write(
                "POST",
                "/api/v1/labels",
                None,
                json!({"name":name,"color":[1,2,3]}),
            )
            .await;
        assert_eq!(reply.status, StatusCode::CREATED, "{}", reply.body);
        labels.insert(name, data(&reply.body, "id").to_owned());
    }
    for (name, names) in [
        ("Evening work", &["Night", "Keep"][..]),
        ("Old work", &["Archived", "Keep"][..]),
        ("Current work", &["Keep"][..]),
        ("Other work", &[][..]),
    ] {
        let saved = owner.get(&project).await;
        let tag = saved.headers[ETAG].to_str().unwrap();
        let (task, _) = create_item(&owner, &tasks, tag, json!({"title":name})).await;
        for name in names {
            let reply = owner
                .write(
                    "POST",
                    &format!("{task}/label-assignments"),
                    None,
                    json!({"labelId":labels[name]}),
                )
                .await;
            assert_eq!(reply.status, StatusCode::CREATED, "{}", reply.body);
        }
    }
    let filtered = owner
        .get(&format!(
            "{tasks}?filter=-label:Night%20-label:Archived%20label:Keep"
        ))
        .await;
    assert_eq!(filtered.status, StatusCode::OK, "{}", filtered.body);
    assert_eq!(filtered.body["total"], 1);
    assert_eq!(filtered.body["items"][0]["title"], "Current work");
}
