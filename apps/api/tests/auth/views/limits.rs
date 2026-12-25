//! A blocked read gives the same deterministic pressure on the pool on fast and slow hosts.

use std::collections::BTreeMap;
use std::io::Cursor;
use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use axum::http::StatusCode;
use axum::http::header::{AUTHORIZATION, CONTENT_TYPE, ETAG};
use jiff::{Timestamp, ToSpan, tz::TimeZone};
use milestones_api::LocalAttachments;
use milestones_api::helpers::serve::{Limits, serve};
use milestones_backup::Writer;
use milestones_core::BoxError;
use milestones_database::{DbPool, operations::migrate};
use serde_json::json;
use tokio::io::AsyncWriteExt;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;
use tokio::time::{sleep, timeout};
use uuid::Uuid;

use crate::resources::{Client, sessions, sessions_with_storage};
use crate::tasks::{create_item, project};
use crate::{data, request, send};

const CREATED: i64 = 0;
const CYCLES: i64 = 999;
const TASKS: usize = 32_999;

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
    assert_eq!(collections.values().map(Vec::len).sum::<usize>(), 100_000);
    Ok(Writer::new(Cursor::new(Vec::new()))
        .finish(collections, None, false)?
        .into_inner())
}

async fn fixture(owner: &Client<'_>) -> Result<String, BoxError> {
    let project = Uuid::now_v7();
    let archive = full_import(project)?;
    let upload = request("POST", "/api/v1/backups/merge")
        .header(AUTHORIZATION, format!("Bearer {}", owner.token))
        .header(CONTENT_TYPE, "application/zip")
        .body(Body::from(archive))?;
    let imported = send(owner.router, upload).await;
    assert_eq!(imported.status, StatusCode::OK, "{}", imported.body);
    assert_eq!(imported.body["data"]["tasks"], TASKS);
    let path = format!("/api/v1/projects/{project}");
    let mut filter = "-iteration:@next,@next".to_owned();
    for index in 0..31 {
        filter.push_str(&format!(" -label:{index:02}{}", "x".repeat(55)));
    }
    filter.push_str(&"x".repeat(2048 - filter.len()));
    Ok(format!(
        "{path}/tasks?filter={}",
        filter.replace(' ', "%20")
    ))
}

async fn waiting(pool: &DbPool) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT count(*) FROM pg_stat_activity WHERE datname=current_database()
         AND application_name LIKE 'milestones-read-%' AND state='active' AND wait_event_type='Lock'",
    ).fetch_one(pool).await
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn eight_long_filters_leave_room_and_disconnect_cancels_their_queries(
    pool: DbPool,
) -> Result<(), BoxError> {
    migrate::prepare(&pool, true).await?;
    let root = tempfile::tempdir()?;
    let storage = LocalAttachments::open(&root.path().join("files"), pool.clone()).await?;
    let (router, user, admin) =
        sessions_with_storage(pool.clone(), Some((Arc::new(storage), 1024))).await;
    let owner = Client {
        router: &router,
        token: data(&user, "token"),
    };
    let other = Client {
        router: &router,
        token: data(&admin, "token"),
    };
    let path = fixture(&owner).await?;
    // Slow hosts can reach the read deadline before completing this query. It must
    // return within that deadline and leave the owner able to use the next read slot.
    let page = timeout(Duration::from_secs(31), owner.get(&path)).await?;
    match page.status {
        StatusCode::OK => assert_eq!(page.body["total"], 0),
        StatusCode::REQUEST_TIMEOUT => assert_eq!(page.body["code"], "REQUEST_TIMEOUT"),
        status => panic!("longest filter returned {status}: {}", page.body),
    }

    let mut blocker = pool.begin().await?;
    sqlx::query("LOCK TABLE work_items IN ACCESS EXCLUSIVE MODE")
        .execute(&mut *blocker)
        .await?;
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let address = listener.local_addr()?;
    let (stop, stopped) = oneshot::channel();
    let server = tokio::spawn(serve(listener, router.clone(), Limits::default(), async {
        let _ = stopped.await;
    }));
    let request = format!(
        "GET {path} HTTP/1.1\r\nHost: {address}\r\nAuthorization: Bearer {}\r\n\r\n",
        owner.token
    );
    let mut clients = Vec::new();
    for _ in 0..8 {
        let mut stream = TcpStream::connect(address).await?;
        stream.write_all(request.as_bytes()).await?;
        clients.push(stream);
    }
    timeout(Duration::from_secs(5), async {
        while waiting(&pool).await? == 0 {
            sleep(Duration::from_millis(10)).await;
        }
        Ok::<_, sqlx::Error>(())
    })
    .await??;
    let reply = timeout(Duration::from_secs(2), other.get("/api/v1/goals")).await?;
    assert_eq!(reply.status, StatusCode::OK);
    assert!((1..=3).contains(&waiting(&pool).await?));
    drop(clients);
    // Keep the table locked while the endpoint loses its sockets. A leaked query
    // would remain blocked until the server-side timeout.
    timeout(Duration::from_secs(2), async {
        while waiting(&pool).await? != 0 {
            sleep(Duration::from_millis(10)).await;
        }
        Ok::<_, sqlx::Error>(())
    })
    .await??;
    blocker.rollback().await?;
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
