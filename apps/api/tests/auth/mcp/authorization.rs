//! Change access while a hosted job is waiting, using only the test database's own locks.

use std::time::Duration;

use axum::Router;
use axum::http::StatusCode;
use jiff::Timestamp;
use milestones_core::{Edit, LabelFields, LabelScope, WorkFields, WorkParent, WorkScope};

use futures_util::future::{Either, select};
use milestones_database::{DbPool, operations::migrate};
use rsauth::ports::{RandomTokens, TokenIssuer};
use rsauth::{GroupId, RsAuth};
use serde_json::{Value, json};
use sqlx::PgConnection;
use tokio::time::timeout;
use uuid::Uuid;

use crate::encrypted::{ask, line, start};
use crate::mcp::moves::share_goal;
use crate::mcp::{
    MCP, app_with_storage, call, connection, group_ids, message, project, rpc, tokens,
};
use crate::resources::Client;
use crate::{Reply, config, data, register};

pub(super) async fn blocked(connection: &mut PgConnection) {
    timeout(Duration::from_secs(10), async {
        while !sqlx::query_scalar::<_, bool>(
            "SELECT EXISTS (SELECT FROM pg_locks WHERE NOT granted
             AND pg_backend_pid() = ANY(pg_blocking_pids(pid)))",
        )
        .fetch_one(&mut *connection)
        .await
        .unwrap()
        {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the hosted request reached the test lock");
}

fn refused(reply: Reply) {
    assert_eq!(reply.body["error"]["code"], -32000, "{}", reply.body);
    assert!(reply.body.get("result").is_none());
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn hosted_requests_recheck_access_after_waiting(pool: DbPool) {
    migrate::prepare(&pool, true).await.unwrap();
    let setup = RandomTokens.issue().0;
    let auth = tokens(&pool, setup.expose(), true).await;
    let app = app_with_storage(pool.clone(), &auth, None, config());
    let account = register(&app, "root", Some(setup.expose())).await;
    let owner = Client {
        router: &app,
        token: data(&account, "token"),
    };
    let first = project(&owner, "First project").await;
    let second = project(&owner, "Second project").await;
    let (reader, reader_id) = connection(&owner, "Reader", false, false, None).await;
    let (writer, writer_id) = connection(&owner, "Writer", true, false, None).await;
    let read = message(
        "tools/call",
        json!({"name":"get_project","arguments":{"projectId":first}}),
    );
    let create = message(
        "tools/call",
        json!({"name":"create_task","arguments":{"projectId":first,"title":"Test"}}),
    );

    // Hold the first request in the engine after its initial grant check.
    let mut lock = pool.begin().await.unwrap();
    sqlx::query("LOCK TABLE sealed_records IN ACCESS EXCLUSIVE MODE")
        .execute(&mut *lock)
        .await
        .unwrap();
    let active = rpc(&app, Some(&reader), MCP, read, &[]);
    tokio::pin!(active);
    tokio::select! {
        () = blocked(&mut lock) => {}
        _ = &mut active => panic!("read finished before opening the records"),
    }

    // One waiting place remains. A busy reply proves that the other job is queued.
    let submit = || Box::pin(rpc(&app, Some(&writer), MCP, create.clone(), &[]));
    let (busy, waiting) = match timeout(Duration::from_secs(10), select(submit(), submit()))
        .await
        .unwrap()
    {
        Either::Left(pair) | Either::Right(pair) => pair,
    };
    assert!(
        busy.body["error"]["message"]
            .as_str()
            .unwrap()
            .contains("one waiting")
    );
    let revoked = owner
        .write(
            "DELETE",
            &format!("/api/v1/mcp/connections/{writer_id}"),
            None,
            Value::Null,
        )
        .await;
    assert_eq!(revoked.status, axum::http::StatusCode::NO_CONTENT);
    sqlx::query("UPDATE mcp_connections SET project_ids=ARRAY[$1::uuid] WHERE token_id=$2")
        .bind(second)
        .bind(reader_id.parse::<Uuid>().unwrap())
        .execute(&mut *lock)
        .await
        .unwrap();
    lock.commit().await.unwrap();

    let (read, queued) = tokio::join!(active, waiting);
    refused(read);
    refused(queued);
    assert_eq!(owner.get("/api/v1/mcp/actions").await.body["total"], 0);

    // Narrow a connection after authorization, while the write waits for its row lock.
    let (token, id) = connection(&owner, "Planner", true, true, None).await;
    let mut lock = pool.begin().await.unwrap();
    sqlx::query("UPDATE mcp_connections SET project_ids=ARRAY[$1::uuid] WHERE token_id=$2")
        .bind(second)
        .bind(id.parse::<Uuid>().unwrap())
        .execute(&mut *lock)
        .await
        .unwrap();
    let change = rpc(&app, Some(&token), MCP, create, &[]);
    tokio::pin!(change);
    tokio::select! {
        () = blocked(&mut lock) => {}
        _ = &mut change => panic!("write finished before locking the grant"),
    }
    lock.commit().await.unwrap();
    refused(change.await);
    let tasks = owner.get(&format!("/api/v1/projects/{first}/tasks")).await;
    assert_eq!(tasks.body["total"], 0);
    call(
        &app,
        &token,
        "create_task",
        json!({"projectId":second, "title":"Allowed"}),
    )
    .await
    .unwrap();
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn hosted_project_move_requires_current_grant_and_provider_seats(pool: DbPool) {
    migrate::prepare(&pool, true).await.unwrap();
    let setup = RandomTokens.issue().0;
    let auth = tokens(&pool, setup.expose(), true).await;
    let app = app_with_storage(pool.clone(), &auth, None, config());
    let account = register(&app, "root", Some(setup.expose())).await;
    let colleague = register(&app, "colleague", None).await;
    let owner = Client {
        router: &app,
        token: data(&account, "token"),
    };
    let member = Client {
        router: &app,
        token: data(&colleague, "token"),
    };
    let goal = owner
        .write(
            "POST",
            "/api/v1/goals",
            None,
            json!({"title":"Shared goal"}),
        )
        .await;
    let goal = data(&goal.body, "id");
    let path = format!("/api/v1/goals/{goal}");
    crate::sharing::join(&owner, &member, &path, "colleague", "editor").await;
    let private = project(&owner, "Keep private").await;
    let (writer, id) = connection(&owner, "First", true, false, None).await;
    let (other, other_id) = connection(&owner, "Second", true, false, None).await;
    assert_eq!(member.get(&path).await.status, axum::http::StatusCode::OK);
    let owner = auth.service().verify(owner.token).await.unwrap();
    let member = auth.service().verify(member.token).await.unwrap();
    let groups = group_ids(&auth, &owner).await;
    let goal_group = GroupId::parse(goal, "goalId").unwrap();
    assert_eq!(groups.len(), 2);
    assert!(groups.contains(&goal_group));
    assert!(groups.contains(&private.into()));
    assert_eq!(group_ids(&auth, &member).await, [goal_group]);
    let request = message(
        "tools/call",
        json!({"name":"update_project",
        "arguments":{"projectId":private,"revision":1,"goalId":goal,"confirmSharing":true}}),
    );

    // The hosted snapshot sees the old grant. Its first write has to wait for this change.
    let mut lock = pool.begin().await.unwrap();
    sqlx::query("UPDATE mcp_connections SET project_ids=ARRAY[$1::uuid] WHERE token_id=$2")
        .bind(private)
        .bind(id.parse::<Uuid>().unwrap())
        .execute(&mut *lock)
        .await
        .unwrap();
    let change = rpc(&app, Some(&writer), MCP, request.clone(), &[]);
    tokio::pin!(change);
    tokio::select! {
        () = blocked(&mut lock) => {}
        _ = &mut change => panic!("move finished before locking the grant"),
    }
    lock.commit().await.unwrap();
    refused(change.await);
    assert_eq!(group_ids(&auth, &owner).await, groups);

    // Keep the app's initial audience intact but make the corresponding provider
    // seat unavailable before the job asks RSAuth to authorize publication.
    let mut lock = pool.begin().await.unwrap();
    sqlx::query("SELECT token_id FROM mcp_connections WHERE token_id=$1 FOR UPDATE")
        .bind(other_id.parse::<Uuid>().unwrap())
        .fetch_one(&mut *lock)
        .await
        .unwrap();
    let change = rpc(&app, Some(&other), MCP, request, &[]);
    tokio::pin!(change);
    tokio::select! {
        () = blocked(&mut lock) => {}
        _ = &mut change => panic!("move finished before locking the grant"),
    }
    auth.sharing().leave(&member, goal_group).await.unwrap();
    lock.commit().await.unwrap();
    refused(change.await);
    assert_eq!(group_ids(&auth, &owner).await, groups);
    let unchanged = call(&app, &other, "get_project", json!({"projectId":private}))
        .await
        .unwrap();
    assert_eq!(unchanged["revision"], 1);
    assert_eq!(unchanged["goalId"], Value::Null);
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn hosted_create_and_copy_inherit_a_shared_goal_atomically(pool: DbPool) {
    migrate::prepare(&pool, true).await.unwrap();
    let setup = RandomTokens.issue().0;
    let auth = tokens(&pool, setup.expose(), true).await;
    let app = app_with_storage(pool.clone(), &auth, None, config());
    let account = register(&app, "root", Some(setup.expose())).await;
    let colleague = register(&app, "colleague", None).await;
    let owner = Client {
        router: &app,
        token: data(&account, "token"),
    };
    let member = Client {
        router: &app,
        token: data(&colleague, "token"),
    };
    let shared = owner
        .write("POST", "/api/v1/goals", None, json!({"title":"Shared"}))
        .await;
    let shared = data(&shared.body, "id");
    crate::sharing::join(
        &owner,
        &member,
        &format!("/api/v1/goals/{shared}"),
        "colleague",
        "editor",
    )
    .await;
    let private = owner
        .write("POST", "/api/v1/goals", None, json!({"title":"Private"}))
        .await;
    let private = data(&private.body, "id");
    let (writer, _) = connection(&owner, "Planner", true, false, None).await;
    let created = call(
        &app,
        &writer,
        "create_project",
        json!({"title":"Original","goalId":private,"readme":"Private notes"}),
    )
    .await
    .unwrap();
    let source = &created["id"];
    call(
        &app,
        &writer,
        "create_task",
        json!({"projectId":source,"title":"Original task"}),
    )
    .await
    .unwrap();

    let principal = auth.service().verify(owner.token).await.unwrap();
    let groups = group_ids(&auth, &principal).await;
    let before = call(&app, &writer, "list_projects", json!({}))
        .await
        .unwrap();
    let positions = || {
        sqlx::query_as::<_, (Uuid, i64)>("SELECT id,seq FROM sealed_spaces ORDER BY id")
            .fetch_all(&pool)
    };
    let unchanged = positions().await.unwrap();
    refuse_shared_creation(&pool).await;
    let changes = [
        (
            "create_project",
            json!({"title":"Shared project","goalId":shared}),
        ),
        (
            "copy_project",
            json!({"title":"Shared copy","projectId":source,"goalId":shared,"includeTasks":true}),
        ),
    ];
    for (tool, arguments) in &changes {
        let reply = rpc(
            &app,
            Some(&writer),
            MCP,
            message("tools/call", json!({"name":tool,"arguments":arguments})),
            &[],
        )
        .await;
        assert_eq!(reply.body["error"]["code"], -32000, "{}", reply.body);
        assert_eq!(positions().await.unwrap(), unchanged);
        assert_eq!(group_ids(&auth, &principal).await, groups);
        assert_eq!(
            call(&app, &writer, "list_projects", json!({}))
                .await
                .unwrap(),
            before
        );
    }
    sqlx::query("DROP TRIGGER refuse_shared_creation ON sealed_spaces")
        .execute(&pool)
        .await
        .unwrap();
    for (tool, arguments) in changes {
        let project = call(&app, &writer, tool, arguments).await.unwrap();
        let id = project["id"].as_str().unwrap();
        let path = format!("/api/v1/projects/{id}");
        let visible = member.get(&path).await;
        assert_eq!(
            visible.status,
            axum::http::StatusCode::OK,
            "{}",
            visible.body
        );
        assert_eq!(data(&visible.body, "goalId"), shared);
        if tool == "copy_project" {
            let tasks = call(&app, &writer, "list_tasks", json!({"projectId":id}))
                .await
                .unwrap();
            assert_eq!(tasks["items"][0]["title"], "Original task");
        }
    }
    assert_eq!(
        member
            .get(&format!("/api/v1/projects/{}", source.as_str().unwrap()))
            .await
            .status,
        axum::http::StatusCode::NOT_FOUND
    );
    let copied = call(
        &app,
        &writer,
        "copy_project",
        json!({"title":"Private copy","projectId":source,"goalId":private,"includeTasks":true}),
    )
    .await
    .unwrap();
    assert_eq!(copied["goalId"], private);
    assert_ne!(&copied["id"], source);
    let copy = copied["id"].as_str().unwrap();
    let tasks = call(&app, &writer, "list_tasks", json!({"projectId":copy}))
        .await
        .unwrap();
    assert_eq!(tasks["items"][0]["title"], "Original task");
    assert_eq!(
        member.get(&format!("/api/v1/projects/{copy}")).await.status,
        axum::http::StatusCode::NOT_FOUND
    );
}

async fn refuse_shared_creation(pool: &DbPool) {
    sqlx::raw_sql(
        "CREATE FUNCTION refuse_shared_creation() RETURNS trigger LANGUAGE plpgsql AS $$
         BEGIN RAISE EXCEPTION 'fixture refused shared creation'; END $$;
         CREATE CONSTRAINT TRIGGER refuse_shared_creation AFTER INSERT ON sealed_spaces
         DEFERRABLE INITIALLY DEFERRED FOR EACH ROW WHEN (NEW.kind = 'project')
         EXECUTE FUNCTION refuse_shared_creation();",
    )
    .execute(pool)
    .await
    .unwrap();
}

async fn hosted_fixture(pool: &DbPool) -> (Router, RsAuth, Value, Value) {
    migrate::prepare(pool, true).await.unwrap();
    let setup = RandomTokens.issue().0;
    let auth = tokens(pool, setup.expose(), true).await;
    let app = app_with_storage(pool.clone(), &auth, None, config());
    let owner = register(&app, "root", Some(setup.expose())).await;
    let member = register(&app, "colleague", None).await;
    (app, auth, owner, member)
}

/// Keep below the task-copy limit while producing over 1,500 encrypted records.
async fn seed_large_copy(app: &Router, session: &Value, project: Uuid) {
    let wire = line(app, session, false);
    let (owner, _) = start(&wire, session).await;
    let account = owner.account();
    let services = owner.services();
    let parent = WorkParent::Project(project);
    owner
        .change(async || {
            let at = Timestamp::now();
            let label = services
                .labels
                .create(
                    account,
                    LabelScope::Project(project),
                    None,
                    at,
                    LabelFields {
                        name: "Reviewed".to_owned(),
                        ..LabelFields::default()
                    },
                )
                .await
                .expect("a project label");
            let original = services.projects.get(account, project).await.unwrap();
            let revision = original.record().revision();
            for index in 0..1_000 {
                let fields = WorkFields {
                    title: format!("Task {index}"),
                    ..WorkFields::default()
                };
                let edit = Edit {
                    owner: account,
                    actor: account,
                    id: project,
                    expected_revision: revision + index,
                    at,
                };
                let task = services
                    .work
                    .create(parent, edit, None, fields)
                    .await
                    .unwrap();
                if index < 500 {
                    services
                        .labels
                        .assign(
                            account,
                            WorkScope {
                                parent,
                                item_id: task.id(),
                            },
                            label.id(),
                            None,
                            at,
                        )
                        .await
                        .unwrap();
                }
            }
            ((), true)
        })
        .await
        .expect("one fixture upload");
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn hosted_large_copy_into_a_shared_goal_is_atomic(pool: DbPool) {
    let (app, auth, root, colleague) = hosted_fixture(&pool).await;
    let owner = Client {
        router: &app,
        token: data(&root, "token"),
    };
    let member = Client {
        router: &app,
        token: data(&colleague, "token"),
    };
    let goal = share_goal(&owner, &member, "colleague").await;
    let source = project(&owner, "Large source").await;
    seed_large_copy(&app, &root, source).await;
    let (writer, _) = connection(&owner, "Copy projects", true, false, None).await;
    let principal = auth.service().verify(owner.token).await.unwrap();
    let groups = group_ids(&auth, &principal).await;
    let positions = || {
        sqlx::query_as::<_, (Uuid, i64)>("SELECT id,seq FROM sealed_spaces ORDER BY id")
            .fetch_all(&pool)
    };
    let initial = positions().await.unwrap();
    let action_count = owner.get("/api/v1/mcp/actions").await.body["total"]
        .as_u64()
        .expect("action count");
    let arguments =
        json!({"projectId":source,"title":"Large copy","goalId":goal,"includeTasks":true});

    refuse_shared_creation(&pool).await;
    let reply = rpc(
        &app,
        Some(&writer),
        MCP,
        message(
            "tools/call",
            json!({"name":"copy_project","arguments":arguments}),
        ),
        &[],
    )
    .await;
    refused(reply);
    assert_eq!(positions().await.unwrap(), initial);
    assert_eq!(group_ids(&auth, &principal).await, groups);
    let failed_actions = owner.get("/api/v1/mcp/actions").await;
    assert_eq!(
        failed_actions.status,
        StatusCode::OK,
        "{}",
        failed_actions.body
    );
    assert_eq!(failed_actions.body["total"], action_count + 1);
    let attempted = &failed_actions.body["items"][0];
    assert_eq!(attempted["tool"], "copy_project");
    assert_eq!(attempted["outcome"], "started");
    assert_eq!(attempted["canUndo"], false);
    sqlx::query("DROP TRIGGER refuse_shared_creation ON sealed_spaces")
        .execute(&pool)
        .await
        .unwrap();

    let copied = call(&app, &writer, "copy_project", arguments)
        .await
        .unwrap();
    let id = copied["id"].as_str().unwrap();
    let path = format!("/api/v1/projects/{id}");
    assert_eq!(group_ids(&auth, &principal).await.len(), groups.len() + 1);
    let visible = member.get(&path).await;
    assert_eq!(visible.status, StatusCode::OK, "{}", visible.body);
    assert_eq!(visible.body["data"]["goalId"], goal);
    let tasks = member.get(&format!("{path}/tasks")).await;
    assert_eq!(tasks.status, StatusCode::OK, "{}", tasks.body);
    assert_eq!(tasks.body["total"], 1_000);
    // The ordinary changes route cannot accept this many records.
    let count: i64 =
        sqlx::query_scalar("SELECT count(*) FROM sealed_records WHERE space_id=$1 AND NOT removed")
            .bind(id.parse::<Uuid>().unwrap())
            .fetch_one(&pool)
            .await
            .unwrap();
    assert!(count >= 1_500, "only {count} records copied");
    assert_eq!(
        member
            .get(&format!("/api/v1/projects/{source}"))
            .await
            .status,
        StatusCode::NOT_FOUND
    );
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn a_confirmed_hosted_move_meets_an_owner_device_removal(pool: DbPool) {
    let (app, auth, root, colleague) = hosted_fixture(&pool).await;
    let owner = Client {
        router: &app,
        token: data(&root, "token"),
    };
    let member = Client {
        router: &app,
        token: data(&colleague, "token"),
    };
    let goal = share_goal(&owner, &member, "colleague").await;
    let source = project(&owner, "Keep private").await;
    let (writer, token_id) = connection(&owner, "Move projects", true, false, None).await;
    let principal = auth.service().verify(owner.token).await.unwrap();
    let groups = group_ids(&auth, &principal).await;
    let (device, _) = start(&line(&app, &root, false), &root).await;
    let args = json!({"projectId":source,"revision":1,"goalId":goal,"confirmSharing":true});

    let mut lock = pool.begin().await.unwrap();
    sqlx::query("SELECT token_id FROM mcp_connections WHERE token_id=$1 FOR UPDATE")
        .bind(token_id.parse::<Uuid>().unwrap())
        .fetch_one(&mut *lock)
        .await
        .unwrap();
    let move_project = rpc(
        &app,
        Some(&writer),
        MCP,
        message(
            "tools/call",
            json!({"name":"update_project","arguments":args}),
        ),
        &[],
    );
    tokio::pin!(move_project);
    tokio::select! {
        () = blocked(&mut lock) => {}
        _ = &mut move_project => panic!("the confirmed move finished before locking the grant"),
    }

    let colleague_id = crate::sharing::account(&colleague);
    let membership = format!("/api/v1/goals/{goal}/members/{colleague_id}");
    ask(&device, "DELETE", &membership, "", Value::Null).await;
    assert_eq!(
        member.get(&format!("/api/v1/goals/{goal}")).await.status,
        StatusCode::NOT_FOUND
    );
    lock.commit().await.unwrap();

    let failed = move_project.await;
    let error = failed.body["error"]["message"]
        .as_str()
        .expect("confirmed move refused");
    assert!(
        error.contains("Sharing changed at the same time"),
        "{error}"
    );
    refused(failed);
    assert_eq!(group_ids(&auth, &principal).await, groups);
    let unchanged = call(&app, &writer, "get_project", json!({"projectId":source}))
        .await
        .unwrap();
    assert_eq!(unchanged["goalId"], Value::Null);
    assert_eq!(unchanged["revision"], 1);

    // The same target now accepts a new decision, so the original job did not silently retry.
    let mut current = args;
    current.as_object_mut().unwrap().remove("confirmSharing");
    let moved = call(&app, &writer, "update_project", current)
        .await
        .unwrap();
    assert_eq!(moved["goalId"], goal);
    assert_eq!(
        member
            .get(&format!("/api/v1/projects/{source}"))
            .await
            .status,
        StatusCode::NOT_FOUND
    );
}
