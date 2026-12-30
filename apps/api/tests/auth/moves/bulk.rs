//! Exercise the device copy limit and cancellation during ciphertext publication.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, BTreeSet};
use std::io::Cursor;
use std::rc::Rc;
use std::time::Duration;

use async_trait::async_trait;
use axum::http::StatusCode;
use milestones_api::helpers::serve::{Limits, serve};
use milestones_client::{BackupChoice, Call, Engine, Payload, Reply, Server};
use milestones_core::{BoxError, Edit, WorkFields, WorkParent, WorkScope, clock};
use milestones_database::DbPool;
use serde_json::json;
use tokio::io::AsyncWriteExt;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;
use tokio::time::timeout;
use uuid::Uuid;

use crate::data;
use crate::encrypted::{Line, line, me, start};
use crate::moves::{label, project_id};
use crate::resources::{Client, sessions};
use crate::tasks::project;

async fn add_tasks(engine: &Engine<Line>, project: Uuid, count: i64, labels: &[Uuid]) {
    let owner = engine.account();
    let services = engine.services();
    let parent = WorkParent::Project(project);
    engine
        .change(async || {
            let header = services.projects.get(owner, project).await.unwrap();
            let initial = header.record().revision();
            for index in 0..count {
                let at = clock::now();
                let edit = Edit {
                    owner,
                    actor: owner,
                    id: project,
                    expected_revision: initial + index,
                    at,
                };
                let task = services
                    .work
                    .create(
                        parent,
                        edit,
                        None,
                        WorkFields {
                            title: format!("Plant {index}"),
                            ..Default::default()
                        },
                    )
                    .await
                    .unwrap();
                let scope = WorkScope {
                    parent,
                    item_id: task.id(),
                };
                for label in labels {
                    services
                        .labels
                        .assign(owner, scope, *label, None, at)
                        .await
                        .unwrap();
                }
            }
            ((), true)
        })
        .await
        .expect("seed through encrypted device");
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn five_hundred_tasks_with_four_labels_finish_within_the_http_deadline(
    pool: DbPool,
) -> Result<(), BoxError> {
    const LABELED_TASKS: i64 = 500;
    const DEVICE_COPY_LIMIT: i64 = 1_200;

    let (router, user, outsider) = sessions(pool).await;
    let owner = Client {
        router: &router,
        token: data(&user, "token"),
    };
    let outsider = Client {
        router: &router,
        token: data(&outsider, "token"),
    };
    let source = project(&owner).await;
    let id = Uuid::parse_str(project_id(&source))?;
    let mut labels = Vec::new();
    for name in ["North", "East", "South", "West"] {
        labels.push(
            label(&owner, Some(project_id(&source)), name)
                .await
                .parse()?,
        );
    }
    let wire = line(&router, &user, false);
    let (device, _) = start(&wire, &user).await;
    add_tasks(&device, id, LABELED_TASKS, &labels).await;

    let action = format!("{source}/copy");
    let payload = json!({"title":"Orchard","includeTasks":true});
    let denied = outsider.write("POST", &action, None, payload.clone()).await;
    assert_eq!(denied.status, StatusCode::NOT_FOUND);
    assert_eq!(denied.body["code"], "ENTITY_NOT_FOUND");
    assert_eq!(outsider.get("/api/v1/projects").await.body["total"], 0);
    let copied = timeout(
        Duration::from_secs(30),
        owner.write("POST", &action, None, payload.clone()),
    )
    .await?;
    assert_eq!(copied.status, StatusCode::CREATED, "{}", copied.body);
    let target = Uuid::parse_str(data(&copied.body, "id"))?;
    device.sync().await?;
    let choice = BackupChoice {
        projects: Some(BTreeSet::from([target])),
        include_attachments: false,
    };
    let archive = device.back_up(&choice, None).await?;
    let (_, plan) =
        milestones_backup::merge::plan(Cursor::new(archive), device.account(), |_, _| Ok(None))
            .expect("preview the copied project");
    let copied = plan.data();
    assert_eq!(
        (
            copied.work.len(),
            copied.assignments.len(),
            copied.labels.len()
        ),
        (500, 2000, 4)
    );

    let copied_labels: BTreeSet<_> = copied.labels.iter().map(|label| label.id()).collect();
    assert!(copied_labels.iter().all(|label| !labels.contains(label)));
    let mut by_task: BTreeMap<_, BTreeSet<_>> = BTreeMap::new();
    for assignment in &copied.assignments {
        let scope = assignment.scope();
        assert_eq!(scope.parent, WorkParent::Project(target));
        assert!(
            by_task
                .entry(scope.item_id)
                .or_default()
                .insert(assignment.label_id())
        );
    }
    for (parent, task) in &copied.work {
        assert_eq!(*parent, WorkParent::Project(target));
        assert_eq!(by_task.remove(&task.id()).as_ref(), Some(&copied_labels));
    }
    assert!(by_task.is_empty());

    add_tasks(&device, id, DEVICE_COPY_LIMIT + 1 - LABELED_TASKS, &[]).await;
    let refused = owner.write("POST", &action, None, payload).await;
    assert_eq!(refused.status, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(refused.body["code"], "COPY_LIMIT");
    assert_eq!(owner.get("/api/v1/projects").await.body["total"], 2);
    assert_eq!(
        owner.get(&format!("{source}/tasks")).await.body["total"],
        DEVICE_COPY_LIMIT + 1
    );
    assert_eq!(
        owner
            .get(&format!("/api/v1/projects/{target}/tasks"))
            .await
            .body["total"],
        LABELED_TASKS
    );
    Ok(())
}

#[derive(Clone)]
struct HeldCopy {
    line: Line,
    on: Rc<Cell<bool>>,
    request: Rc<RefCell<Option<Call>>>,
}

#[async_trait(?Send)]
impl Server for HeldCopy {
    async fn send(&self, call: Call) -> Option<Reply> {
        if self.on.get() && call.path == "/api/v1/sealed/changes" {
            *self.request.borrow_mut() = Some(call);
            return None;
        }
        self.line.send(call).await
    }
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn closing_the_connection_mid_copy_leaves_no_partial_project(
    pool: DbPool,
) -> Result<(), BoxError> {
    let (router, user, _) = sessions(pool.clone()).await;
    let owner = Client {
        router: &router,
        token: data(&user, "token"),
    };
    let source = project(&owner).await;
    let project = Uuid::parse_str(project_id(&source))?;
    let wire = line(&router, &user, false);
    let (device, _) = start(&wire, &user).await;
    add_tasks(&device, project, 10, &[]).await;
    let holding = HeldCopy {
        line: wire,
        on: Rc::default(),
        request: Rc::default(),
    };
    let copier = Engine::connect(holding.clone(), me(&user), None, None).await?;
    holding.on.set(true);
    let call = Call {
        method: "POST".into(),
        path: format!("{source}/copy"),
        headers: Vec::new(),
        payload: Payload::Json(json!({"title":"Interrupted","includeTasks":true}).to_string()),
    };
    assert!(!copier.request(call).await.is_success());
    let captured = holding
        .request
        .borrow_mut()
        .take()
        .expect("sealed copy request");
    let Payload::Json(body) = captured.payload else {
        panic!("ciphertext changes")
    };

    let rows =
        || sqlx::query_scalar::<_, i64>("SELECT count(*) FROM sealed_records").fetch_one(&pool);
    let before = rows().await?;
    sqlx::raw_sql(
        "CREATE FUNCTION pause_copy() RETURNS trigger LANGUAGE plpgsql AS $$
         BEGIN PERFORM pg_advisory_xact_lock(282, 1); RETURN NULL; END $$;
         CREATE TRIGGER pause_copy AFTER INSERT ON sealed_records FOR EACH STATEMENT
         EXECUTE FUNCTION pause_copy()",
    )
    .execute(&pool)
    .await?;
    let mut blocker = pool.begin().await?;
    sqlx::query("SELECT pg_advisory_xact_lock(282, 1)")
        .execute(&mut *blocker)
        .await?;
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let address = listener.local_addr()?;
    let (stop, stopped) = oneshot::channel();
    let server = tokio::spawn(serve(listener, router.clone(), Limits::default(), async {
        let _ = stopped.await;
    }));
    let mut stream = TcpStream::connect(address).await?;
    let request = format!(
        "POST {} HTTP/1.1\r\nHost: {address}\r\nAuthorization: Bearer {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
        captured.path,
        owner.token,
        body.len(),
    );
    stream.write_all(request.as_bytes()).await?;
    timeout(Duration::from_secs(10), async {
        while !sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS(SELECT FROM pg_locks WHERE locktype='advisory'
             AND database=(SELECT oid FROM pg_database WHERE datname=current_database())
             AND classid=282 AND objid=1 AND NOT granted)",
        )
        .fetch_one(&mut *blocker)
        .await?
        {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        Ok::<_, sqlx::Error>(())
    })
    .await??;
    assert_eq!(rows().await?, before);
    drop(stream);
    stop.send(()).expect("server still running");
    timeout(Duration::from_secs(5), server).await???;
    blocker.rollback().await?;
    assert_eq!(rows().await?, before);
    assert_eq!(owner.get("/api/v1/projects").await.body["total"], 1);
    Ok(())
}
