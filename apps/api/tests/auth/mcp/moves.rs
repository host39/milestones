use axum::Router;
use axum::http::StatusCode;
use milestones_database::{DbPool, operations::migrate};
use rsauth::ports::{RandomTokens, TokenIssuer};
use serde_json::{Value, json};

use crate::mcp::{app_with_storage, call, connection, project, settings, tokens};
use crate::resources::Client;
use crate::sharing::join;
use crate::{config, data, register};

async fn accounts(pool: DbPool) -> (Router, Value, Value) {
    migrate::prepare(&pool, true).await.unwrap();
    let setup = RandomTokens.issue().0;
    let auth = tokens(&pool, setup.expose(), true).await;
    let app = app_with_storage(pool, &auth, None, config());
    let root = register(&app, "root", Some(setup.expose())).await;
    let member = register(&app, "gardener", None).await;
    (app, root, member)
}

fn client<'a>(router: &'a Router, session: &'a Value) -> Client<'a> {
    Client {
        router,
        token: data(session, "token"),
    }
}

pub(super) async fn share_goal(owner: &Client<'_>, member: &Client<'_>, name: &str) -> String {
    let goal = owner
        .write("POST", "/api/v1/goals", None, json!({"title":name}))
        .await;
    assert_eq!(goal.status, StatusCode::CREATED, "{}", goal.body);
    let id = data(&goal.body, "id");
    join(
        owner,
        member,
        &format!("/api/v1/goals/{id}"),
        name,
        "viewer",
    )
    .await;
    id.to_owned()
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn hosted_moves_keep_only_current_grants(pool: DbPool) {
    let (app, root, gardener) = accounts(pool).await;
    let builder = register(&app, "builder", None).await;
    let planner = register(&app, "planner", None).await;
    let owner = client(&app, &root);
    let first = client(&app, &gardener);
    let second = client(&app, &builder);
    let direct = client(&app, &planner);
    let source = share_goal(&owner, &first, "gardener").await;
    let destination = share_goal(&owner, &second, "builder").await;
    let (token, _) = connection(&owner, "Move projects", true, false, None).await;
    let created = call(
        &app,
        &token,
        "create_project",
        json!({"title":"Garden","goalId":source}),
    )
    .await
    .unwrap();
    let id = created["id"].as_str().unwrap();
    let path = format!("/api/v1/projects/{id}");
    join(&owner, &direct, &path, "planner", "viewer").await;
    let update = |args| call(&app, &token, "update_project", args);
    let mut placement = json!({"projectId":id,"revision":created["revision"],"goalId":destination});
    let refused = update(placement.clone()).await.unwrap_err();
    assert!(refused.contains("Confirm that this move"), "{refused}");
    assert_eq!(first.get(&path).await.body["data"]["title"], "Garden");
    assert_eq!(second.get(&path).await.status, StatusCode::NOT_FOUND);

    placement["confirmSharing"] = json!(true);
    let moved = update(placement).await.unwrap();
    assert_eq!(moved["goalId"], destination);
    let edited = update(json!({"projectId":id,"revision":moved["revision"],"title":"Courtyard"}))
        .await
        .unwrap();
    assert_eq!(first.get(&path).await.status, StatusCode::NOT_FOUND);
    for member in [&second, &direct] {
        assert_eq!(member.get(&path).await.body["data"]["title"], "Courtyard");
    }

    let detached = update(json!({"projectId":id,"revision":edited["revision"],"goalId":null}))
        .await
        .unwrap();
    assert_eq!(detached["goalId"], Value::Null);
    update(json!({"projectId":id,"revision":detached["revision"],"title":"Paths"}))
        .await
        .unwrap();
    for member in [&first, &second] {
        assert_eq!(member.get(&path).await.status, StatusCode::NOT_FOUND);
    }
    assert_eq!(direct.get(&path).await.body["data"]["title"], "Paths");
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn owner_undo_never_grants_access_silently(pool: DbPool) {
    let (app, root, gardener) = accounts(pool).await;
    let owner = client(&app, &root);
    let member = client(&app, &gardener);
    let goal = share_goal(&owner, &member, "gardener").await;
    let id = project(&owner, "Garden").await;
    let path = format!("/api/v1/projects/{id}");
    let (token, _) = connection(&owner, "Move projects", true, false, None).await;
    let update = |args| call(&app, &token, "update_project", args);
    let undo = async |change: &Value| {
        let id = change["changeId"].as_str().unwrap();
        let route = format!("/api/v1/mcp/actions/{id}/undo");
        owner.write("POST", &route, None, json!({})).await
    };

    let assign = |revision: &Value| {
        json!({
            "projectId":id,"revision":revision,"goalId":goal,"confirmSharing":true
        })
    };
    let moved = update(assign(&json!(1))).await.unwrap();
    assert_eq!(member.get(&path).await.status, StatusCode::OK);
    let undone = undo(&moved).await;
    assert_eq!(undone.status, StatusCode::OK, "{}", undone.body);
    assert_eq!(undone.body["data"], json!({"skipped":0}));
    assert_eq!(member.get(&path).await.status, StatusCode::NOT_FOUND);
    assert_eq!(undo(&moved).await.body["code"], "CANNOT_UNDO");

    let read = || call(&app, &token, "get_project", json!({"projectId":id}));
    let restored = read().await.unwrap();
    assert_eq!(restored["goalId"], Value::Null);
    let moved = update(assign(&restored["revision"])).await.unwrap();
    let detached = update(json!({"projectId":id,"revision":moved["revision"],"goalId":null}))
        .await
        .unwrap();
    let refused = undo(&detached).await;
    assert_eq!(refused.body["code"], "SHARING_CONFIRMATION_REQUIRED");
    assert_eq!(member.get(&path).await.status, StatusCode::NOT_FOUND);
    let current = read().await.unwrap();
    assert_eq!(current["revision"], detached["revision"]);
    assert_eq!(current["goalId"], Value::Null);
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn an_ai_app_deletes_a_shared_goal_and_detaches_its_projects(pool: DbPool) {
    let (app, root, gardener) = accounts(pool).await;
    let owner = client(&app, &root);
    let member = client(&app, &gardener);
    let goal = share_goal(&owner, &member, "gardener").await;
    let settings = settings(
        &owner,
        json!({
            "enabled": true, "allowDestructive": true, "projectIds": null,
        }),
    )
    .await;
    assert_eq!(settings.status, StatusCode::OK, "{}", settings.body);
    let (token, _) = connection(&owner, "Manage goals", true, true, None).await;
    let mut children = Vec::new();
    for title in ["Beds", "Paths"] {
        let created = call(
            &app,
            &token,
            "create_project",
            json!({"title":title,"goalId":goal}),
        )
        .await
        .unwrap();
        let id = created["id"].as_str().unwrap().to_owned();
        let visible = member.get(&format!("/api/v1/projects/{id}")).await;
        assert_eq!(visible.status, StatusCode::OK, "{}", visible.body);
        children.push((id, title));
    }
    let before = call(&app, &token, "get_goal", json!({"goalId":goal}))
        .await
        .unwrap();
    call(
        &app,
        &token,
        "delete_goal",
        json!({"goalId":goal,"revision":before["revision"]}),
    )
    .await
    .unwrap();

    let goal_path = format!("/api/v1/goals/{goal}");
    assert_eq!(member.get(&goal_path).await.status, StatusCode::NOT_FOUND);
    assert!(
        call(&app, &token, "get_goal", json!({"goalId":goal}))
            .await
            .is_err()
    );
    for (id, title) in children {
        let visible = member.get(&format!("/api/v1/projects/{id}")).await;
        assert_eq!(visible.status, StatusCode::NOT_FOUND);
        let kept = call(&app, &token, "get_project", json!({"projectId":id}))
            .await
            .unwrap();
        assert_eq!(kept["goalId"], Value::Null);
        assert_eq!(kept["title"], title);
    }
}
