use axum::Router;
use axum::http::StatusCode;
use axum::http::header::{ETAG, LOCATION};
use milestones_database::DbPool;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::projects::COLLECTION;
use crate::resources::{Client, FIRST, failure, sessions};
use crate::sealed::Device;
use crate::{Reply, data, read, register, unauthorized};

const GOALS: &str = "/api/v1/goals";
const INVITATIONS: &str = "/api/v1/invitations";
const SHARED: &str = "/api/v1/shared";
const MISSING: &str = "018d0000-0000-7000-8000-000000000001";

pub fn account(session: &Value) -> &str {
    session["data"]["user"]["id"].as_str().expect("account ID")
}

/// Invites `username` to a goal or project and accepts for them.
pub async fn join(owner: &Client<'_>, member: &Client<'_>, url: &str, username: &str, role: &str) {
    done(&invite(owner, url, username, role).await);
    let id = invitation(member).await;
    done(&accept(member, &id).await);
}

async fn invite(owner: &Client<'_>, url: &str, username: &str, role: &str) -> Reply {
    let body = json!({"account":username,"role":role});
    owner
        .write("POST", &format!("{url}/members"), None, body)
        .await
}

async fn invitation(member: &Client<'_>) -> String {
    let open = member.get(INVITATIONS).await.body;
    let id = open["items"][0]["id"].as_str().expect("open invitation");
    // The web app accepts only version 7 identifiers.
    assert_eq!(id.as_bytes()[14], b'7', "{id}");
    id.to_owned()
}

async fn accept(member: &Client<'_>, id: &str) -> Reply {
    let path = format!("{INVITATIONS}/{id}/accept");
    member.write("POST", &path, None, Value::Null).await
}

#[track_caller]
fn done(reply: &Reply) {
    assert_eq!(reply.status, StatusCode::NO_CONTENT, "{}", reply.body);
}

#[track_caller]
fn missing(reply: &Reply) {
    failure(reply, StatusCode::NOT_FOUND, "ENTITY_NOT_FOUND");
}

#[track_caller]
fn forbidden(reply: &Reply) {
    failure(reply, StatusCode::FORBIDDEN, "FORBIDDEN");
}

async fn create(
    client: &Client<'_>,
    path: &str,
    tag: Option<&str>,
    body: Value,
) -> (String, String) {
    let reply = client.write("POST", path, tag, body).await;
    assert_eq!(reply.status, StatusCode::CREATED, "{path} {}", reply.body);
    let url = reply.headers[LOCATION].to_str().expect("URL").to_owned();
    (data(&reply.body, "id").to_owned(), url)
}

async fn tag(client: &Client<'_>, path: &str) -> String {
    let reply = client.get(path).await;
    reply.headers[ETAG].to_str().expect("ETag").to_owned()
}

/// Reproduce an installation where the former deletion path kept the grant.
pub async fn stale_member(pool: &DbPool, project: &str, member: &Value) {
    let rows = sqlx::query(
        "INSERT INTO members (owner_id, record_id, kind, account_id, role, invited_as, accepted_at)
         SELECT owner_id, id, kind, $2, 'editor', 'root', now() FROM records
         WHERE id = $1 AND deleted_at IS NOT NULL",
    )
    .bind(Uuid::parse_str(project.rsplit('/').next().unwrap()).unwrap())
    .bind(Uuid::parse_str(account(member)).unwrap())
    .execute(pool)
    .await
    .expect("legacy grant");
    assert_eq!(rows.rows_affected(), 1);
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn deleting_shared_records_ends_access_and_allows_encryption(pool: DbPool) {
    let (router, user, root) = sessions(pool.clone()).await;
    register(&router, "observer", None).await;
    let owner = Device::new(&router, &user).await;
    let member = Device::new(&router, &root).await;
    let (writer, reader) = (&owner.client, &member.client);
    let goal_id = crate::projects::goal(writer).await;
    let goal = format!("{GOALS}/{goal_id}");
    let direct = crate::projects::create(writer, &goal_id).await;
    let inherited = crate::projects::create(writer, &goal_id).await;
    join(writer, reader, &goal, "root", "viewer").await;
    join(writer, reader, &direct, "root", "editor").await;
    assert_eq!(reader.get(&inherited).await.status, StatusCode::OK);
    for path in [&goal, &direct] {
        done(&invite(writer, path, "observer", "viewer").await);
        let revision = tag(writer, path).await;
        done(
            &writer
                .write("DELETE", path, Some(&revision), Value::Null)
                .await,
        );
        missing(&reader.get(path).await);
        let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM members WHERE record_id=$1")
            .bind(Uuid::parse_str(path.rsplit('/').next().unwrap()).unwrap())
            .fetch_one(&pool)
            .await
            .expect("sharing removed");
        assert_eq!(count, 0);
        if path == &goal {
            missing(&reader.get(&inherited).await);
            assert_eq!(reader.get(&direct).await.status, StatusCode::OK);
        }
    }

    stale_member(&pool, &direct, &root).await;
    let before = reader.get("/api/v1/changes").await.body;
    crate::tasks::project(writer).await;
    assert_eq!(reader.get("/api/v1/changes").await.body, before);
    member.turn_on().await;
    owner.turn_on().await;
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn an_owner_cannot_try_out_many_accounts(pool: DbPool) {
    let (router, user, _) = sessions(pool).await;
    let owner = Client {
        router: &router,
        token: data(&user, "token"),
    };
    let (_, project) = create(&owner, COLLECTION, None, json!({"title":"Launch"})).await;
    for _ in 0..20 {
        let reply = invite(&owner, &project, "nobody", "viewer").await;
        assert_eq!(reply.status, StatusCode::UNPROCESSABLE_ENTITY);
    }
    failure(
        &invite(&owner, &project, "root", "viewer").await,
        StatusCode::TOO_MANY_REQUESTS,
        "INVITE_RATE_LIMITED",
    );
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn accepting_an_invitation_waits_for_the_recipients_conversion(pool: DbPool) {
    let (router, user, root) = sessions(pool.clone()).await;
    let owner = Client {
        router: &router,
        token: data(&user, "token"),
    };
    let member = Client {
        router: &router,
        token: data(&root, "token"),
    };
    let (_, project) = create(&owner, COLLECTION, None, json!({"title":"Launch"})).await;
    done(&invite(&owner, &project, "root", "viewer").await);
    let pending = invitation(&member).await;
    // Prepare the vault for conversion while the invitation is still pending.
    Device::new(&router, &root).await;
    let account = Uuid::parse_str(account(&root)).unwrap();
    let mut conversion = pool.begin().await.unwrap();
    let lock = i32::from_be_bytes(*b"mown");
    sqlx::query("SELECT pg_advisory_xact_lock($1, hashtext($2::uuid::text))")
        .bind(lock)
        .bind(account)
        .execute(&mut *conversion)
        .await
        .unwrap();
    let acceptance = async {
        missing(&accept(&member, &pending).await);
    };
    let commit = async {
        loop {
            let waiting: bool = sqlx::query_scalar(
                "SELECT EXISTS(SELECT FROM pg_locks WHERE locktype = 'advisory'
                 AND database = (SELECT oid FROM pg_database WHERE datname = current_database())
                 AND classid::integer = $1 AND objid::integer = hashtext($2::uuid::text)
                 AND NOT granted)",
            )
            .bind(lock)
            .bind(account)
            .fetch_one(&mut *conversion)
            .await
            .unwrap();
            if waiting {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        // Reproduce the final part of conversion while the recipient lock is held.
        sqlx::query("DELETE FROM members WHERE account_id = $1 AND accepted_at IS NULL")
            .bind(account)
            .execute(&mut *conversion)
            .await
            .unwrap();
        sqlx::query("INSERT INTO sealed_accounts (owner_id) VALUES ($1)")
            .bind(account)
            .execute(&mut *conversion)
            .await
            .unwrap();
        conversion.commit().await.unwrap();
    };
    tokio::time::timeout(std::time::Duration::from_secs(8), async {
        tokio::join!(acceptance, commit);
    })
    .await
    .expect("acceptance waits for the recipient lock");
    let memberships: i64 = sqlx::query_scalar("SELECT count(*) FROM members WHERE account_id=$1")
        .bind(account)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(memberships, 0);
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn an_invitation_gives_access_once_accepted_and_until_removed(pool: DbPool) {
    let (router, user, root) = sessions(pool).await;
    let other = register(&router, "observer", None).await;
    let client = |session| Client {
        router: &router,
        token: data(session, "token"),
    };
    let (owner, member, outsider) = (client(&user), client(&root), client(&other));
    let (id, project) = create(&owner, COLLECTION, None, json!({"title":"Launch"})).await;
    let members = format!("{project}/members");
    for path in [members.as_str(), INVITATIONS, SHARED] {
        unauthorized(&read(&router, path, None).await);
    }

    // Only the owner invites, and nobody else learns that the project exists.
    missing(&invite(&outsider, &project, "root", "viewer").await);
    missing(&outsider.get(&members).await);
    failure(
        &invite(&owner, &project, "nobody", "viewer").await,
        StatusCode::UNPROCESSABLE_ENTITY,
        "ACCOUNT_NOT_FOUND",
    );
    for (name, role) in [("gardener", "viewer"), ("root", "owner"), ("root", "admin")] {
        let reply = invite(&owner, &project, name, role).await;
        assert_eq!(reply.status, StatusCode::BAD_REQUEST, "{name} {role}");
    }
    done(&invite(&owner, &project, "root", "viewer").await);
    failure(
        &invite(&owner, &project, "root", "editor").await,
        StatusCode::UNPROCESSABLE_ENTITY,
        "ALREADY_MEMBER",
    );

    // An open invitation shows its title and owner, and opens nothing.
    let open = member.get(INVITATIONS).await.body;
    let invited = json!({
        "id": open["items"][0]["id"], "kind": "project", "title": "Launch",
        "owner": user["data"]["user"]["displayName"], "role": "viewer",
        "ownerUsername": user["data"]["user"]["username"],
    });
    assert_eq!(open, json!({"items":[invited],"total":1}));
    missing(&member.get(&project).await);
    missing(&member.get(&members).await);
    let nothing = json!({"goals":[],"projects":[],"unavailable":[]});
    assert_eq!(member.get(SHARED).await.body["data"], nothing);
    let listed = owner.get(&members).await.body;
    assert_eq!(listed["total"], 2);
    assert_eq!(listed["items"][0]["role"], "owner");
    assert_eq!(listed["items"][0]["you"], true);
    assert_eq!(listed["items"][1]["name"], "root");
    assert_eq!(listed["items"][1]["joined"], false);
    assert_eq!(listed["items"][1]["username"], Value::Null);

    // Someone else's invitation cannot be accepted or declined.
    let invitation = invitation(&member).await;
    missing(&accept(&outsider, &invitation).await);
    let decline = format!("{INVITATIONS}/{invitation}");
    missing(&outsider.write("DELETE", &decline, None, Value::Null).await);
    done(&member.write("DELETE", &decline, None, Value::Null).await);
    missing(&accept(&member, &invitation).await);

    let before = member.get("/api/v1/changes").await.body;
    join(&owner, &member, &project, "root", "viewer").await;
    assert_ne!(member.get("/api/v1/changes").await.body, before);
    let shared = member.get(SHARED).await.body;
    assert_eq!(shared["data"]["projects"][0]["project"]["id"], id.as_str());
    assert_eq!(shared["data"]["projects"][0]["role"], "viewer");
    assert_eq!(outsider.get(SHARED).await.body["data"], nothing);
    // The owner's own lists stay the owner's.
    assert_eq!(member.get(COLLECTION).await.body["total"], 0);

    // A member sees who joined, not who is invited, and manages only their own membership.
    done(&invite(&owner, &project, "observer", "viewer").await);
    assert_eq!(owner.get(&members).await.body["total"], 3);
    assert_eq!(member.get(&members).await.body["total"], 2);
    let of = |session| format!("{members}/{}", account(session));
    let role = json!({"role":"editor"});
    forbidden(&invite(&member, &project, "observer", "viewer").await);
    forbidden(&member.write("PATCH", &of(&root), None, role.clone()).await);
    forbidden(&member.write("DELETE", &of(&other), None, Value::Null).await);
    failure(
        &owner.write("DELETE", &of(&user), None, Value::Null).await,
        StatusCode::UNPROCESSABLE_ENTITY,
        "OWNER_STAYS",
    );

    // The owner's changes reach the member's cursor.
    let before = member.get("/api/v1/changes").await.body;
    done(&owner.write("PATCH", &of(&root), None, role).await);
    assert_ne!(member.get("/api/v1/changes").await.body, before);
    let shared = member.get(SHARED).await.body;
    assert_eq!(shared["data"]["projects"][0]["role"], "editor");

    // Leaving, and being removed.
    done(&member.write("DELETE", &of(&root), None, Value::Null).await);
    missing(&member.get(&project).await);
    join(&owner, &member, &project, "root", "viewer").await;
    done(&owner.write("DELETE", &of(&root), None, Value::Null).await);
    missing(&member.get(&project).await);
    missing(&owner.write("DELETE", &of(&root), None, Value::Null).await);
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn a_goal_shares_all_its_projects_with_the_higher_role(pool: DbPool) {
    let (router, user, root) = sessions(pool).await;
    let client = |session| Client {
        router: &router,
        token: data(session, "token"),
    };
    let (owner, member) = (client(&user), client(&root));
    let (goal_id, goal) = create(&owner, GOALS, None, json!({"title":"Garden"})).await;
    let (_, inside) = create(
        &owner,
        COLLECTION,
        None,
        json!({"title":"Beds","goalId":goal_id}),
    )
    .await;
    let (_, outside) = create(&owner, COLLECTION, None, json!({"title":"Private"})).await;
    join(&owner, &member, &goal, "root", "viewer").await;
    assert_eq!(member.get(&goal).await.status, StatusCode::OK);
    assert_eq!(member.get(&inside).await.status, StatusCode::OK);
    missing(&member.get(&outside).await);

    // A later project comes along, and leaves with its goal.
    let (_, later) = create(
        &owner,
        COLLECTION,
        None,
        json!({"title":"Paths","goalId":goal_id}),
    )
    .await;
    assert_eq!(member.get(&later).await.status, StatusCode::OK);
    let shared = member.get(SHARED).await.body;
    assert_eq!(shared["data"]["goals"].as_array().map(Vec::len), Some(1));
    assert_eq!(shared["data"]["projects"].as_array().map(Vec::len), Some(2));
    let detached = owner
        .write("PATCH", &later, Some(FIRST), json!({"goalId":null}))
        .await;
    assert_eq!(detached.status, StatusCode::OK);
    missing(&member.get(&later).await);

    // A project's own invitation raises the role, and never lowers it.
    let people = member.get(&format!("{inside}/members")).await.body;
    assert_eq!(people["items"][1]["inherited"], true);
    let tasks = format!("{inside}/tasks");
    let task = json!({"title":"Dig"});
    forbidden(
        &member
            .write("POST", &tasks, Some(FIRST), task.clone())
            .await,
    );
    join(&owner, &member, &inside, "root", "editor").await;
    create(&member, &tasks, Some(FIRST), task).await;
    let people = member.get(&format!("{inside}/members")).await.body;
    assert_eq!(people["total"], 2);
    assert_eq!(people["items"][1]["role"], "editor");
    assert_eq!(people["items"][1]["inherited"], false);

    // An archived project stays reachable, a deleted goal does not.
    let archived = owner
        .write(
            "PATCH",
            &inside,
            Some(&tag(&owner, &inside).await),
            json!({"archived":true}),
        )
        .await;
    assert_eq!(archived.status, StatusCode::OK);
    assert_eq!(member.get(&inside).await.status, StatusCode::OK);
    let removed = owner
        .write(
            "DELETE",
            &goal,
            Some(&tag(&owner, &goal).await),
            Value::Null,
        )
        .await;
    done(&removed);
    missing(&member.get(&goal).await);
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn an_inherited_editor_changes_tasks_without_revising_the_goal(pool: DbPool) {
    let (router, user, root) = sessions(pool).await;
    let client = |session| Client {
        router: &router,
        token: data(session, "token"),
    };
    let (owner, editor) = (client(&user), client(&root));
    let (goal_id, goal) = create(&owner, GOALS, None, json!({"title":"Garden"})).await;
    let (_, project) = create(
        &owner,
        COLLECTION,
        None,
        json!({"title":"Beds","goalId":goal_id}),
    )
    .await;
    join(&owner, &editor, &goal, "root", "editor").await;
    let people = editor.get(&format!("{project}/members")).await.body;
    assert_eq!(people["items"][1]["inherited"], true);
    let original = owner.get(&goal).await;

    let tasks = format!("{project}/tasks");
    let (_, task) = create(&editor, &tasks, Some(FIRST), json!({"title":"Dig"})).await;
    let changes = json!({"title":"Plant","status":"done"});
    let edited = editor.write("PATCH", &task, Some(FIRST), changes).await;
    assert_eq!(edited.status, StatusCode::OK, "{}", edited.body);
    assert_eq!(data(&owner.get(&task).await.body, "title"), "Plant");
    let current = tag(&editor, &task).await;
    done(
        &editor
            .write("DELETE", &task, Some(&current), Value::Null)
            .await,
    );
    missing(&owner.get(&task).await);
    assert_eq!(owner.get(&goal).await.body, original.body);

    let renamed = owner
        .write("PATCH", &goal, Some(FIRST), json!({"title":"Orchard"}))
        .await;
    assert_eq!(renamed.status, StatusCode::OK, "{}", renamed.body);
    assert_eq!(data(&editor.get(&goal).await.body, "title"), "Orchard");
}

/// Routes a shared goal or project keeps to its owner, by the end of the path.
fn owner_only(path: &str) -> bool {
    path.starts_with("/api/v1/ai/")
        || ["/impact", "/links", "/links/unlink"]
            .iter()
            .any(|end| path.ends_with(end))
}

fn fill(template: &str, ids: &[(&str, &str)]) -> String {
    let mut path = template.to_owned();
    for (name, id) in ids {
        path = path.replace(&format!("{{{name}}}"), id);
    }
    path.replace("{direction}", "later")
}

/// Every documented route under a goal or project, so a new one cannot miss its check.
async fn routes(router: &Router) -> Vec<(String, String)> {
    let openapi = read(router, "/doc", None).await.body;
    let paths = openapi["paths"].as_object().expect("paths");
    paths
        .iter()
        .filter(|(path, _)| path.contains("{projectId}") || path.contains("{goalId}"))
        // The server's assistant and files are closed to an encrypted account.
        .filter(|(path, _)| {
            let is_closed = path.starts_with("/api/v1/ai/") || path.contains("/attachments");
            !crate::device::is_selected() || !is_closed
        })
        .flat_map(|(path, methods)| {
            let methods = methods.as_object().expect("methods").keys();
            methods.map(move |method| (method.to_uppercase(), path.clone()))
        })
        .collect()
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn every_route_of_a_project_checks_the_role(pool: DbPool) {
    let (router, user, root) = sessions(pool).await;
    let other = register(&router, "observer", None).await;
    let client = |session| Client {
        router: &router,
        token: data(session, "token"),
    };
    let (owner, viewer, outsider) = (client(&user), client(&root), client(&other));
    let (goal_id, goal) = create(&owner, GOALS, None, json!({"title":"Garden"})).await;
    let (project_id, project) = create(
        &owner,
        COLLECTION,
        None,
        json!({"title":"Beds","goalId":goal_id}),
    )
    .await;
    let current = tag(&owner, &project).await;
    let field = json!({"title":"Cost","type":"number"});
    let (field_id, _) = create(&owner, &format!("{project}/fields"), Some(&current), field).await;
    let current = tag(&owner, &project).await;
    let title = json!({"title":"Dig"});
    let (task_id, task) = create(
        &owner,
        &format!("{project}/tasks"),
        Some(&current),
        title.clone(),
    )
    .await;
    let (subtask_id, _) = create(&owner, &format!("{task}/subtasks"), Some(FIRST), title).await;
    let views = owner.get(&format!("{project}/views")).await.body;
    let view_id = views["items"][0]["id"].as_str().expect("first view");
    join(&owner, &viewer, &goal, "root", "viewer").await;

    let ids = [
        ("projectId", project_id.as_str()),
        ("goalId", &goal_id),
        ("taskId", &task_id),
        ("subtaskId", &subtask_id),
        ("viewId", view_id),
        ("fieldId", &field_id),
        ("accountId", account(&other)),
        ("iterationId", MISSING),
        ("assignmentId", MISSING),
        ("attachmentId", MISSING),
        ("updateId", MISSING),
        ("commentId", MISSING),
    ];
    let cursor = owner.get("/api/v1/changes").await.body;
    let routes = routes(&router).await;
    assert!(routes.len() > 60, "found {}", routes.len());
    for (method, template) in &routes {
        let path = fill(template, &ids);
        assert!(!path.contains('{'), "unknown parameter in {path}");
        if method == "GET" {
            let expected = owner.get(&path).await;
            let seen = viewer.get(&path).await;
            if owner_only(template) {
                assert_ne!(seen.status, StatusCode::OK, "{path}");
            } else {
                assert_eq!(seen.status, expected.status, "{path}");
                if expected.status == StatusCode::OK && !template.ends_with("/members") {
                    assert_eq!(seen.body, expected.body, "{path}");
                }
            }
            let hidden = outsider.get(&path).await;
            assert_eq!(hidden.status, StatusCode::NOT_FOUND, "{path}");
            continue;
        }
        for client in [&viewer, &outsider] {
            let revision = tag(&owner, &project).await;
            let headers = [("X-Field-Revision", "1")];
            let reply = client
                .write_with(method, &path, Some(&revision), &headers, json!({}))
                .await;
            assert!(reply.status.is_client_error(), "{method} {path}");
        }
    }
    assert_eq!(owner.get("/api/v1/changes").await.body, cursor);

    // The permalink of a task follows the same rule.
    let link = format!("/api/v1/tasks/{subtask_id}");
    assert_eq!(viewer.get(&link).await.status, StatusCode::OK);
    missing(&outsider.get(&link).await);
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn editors_can_reorder_tasks_and_move_cards_but_cannot_change_the_view(pool: DbPool) {
    let (router, user, root) = sessions(pool).await;
    let client = |session| Client {
        router: &router,
        token: data(session, "token"),
    };
    let (owner, editor) = (client(&user), client(&root));
    let (_, project) = create(&owner, COLLECTION, None, json!({"title":"Beds"})).await;
    let tasks = format!("{project}/tasks");
    let (first, _) = create(
        &owner,
        &tasks,
        Some(FIRST),
        json!({"title":"Dig","order":10}),
    )
    .await;
    let current = tag(&owner, &project).await;
    let (second, task) = create(
        &owner,
        &tasks,
        Some(&current),
        json!({"title":"Water","order":20}),
    )
    .await;
    join(&owner, &editor, &project, "root", "editor").await;
    let views = editor.get(&format!("{project}/views")).await.body;
    let view = |layout: &str| {
        let row = views["items"]
            .as_array()
            .expect("views")
            .iter()
            .find(|row| row["layout"] == layout)
            .expect("default view");
        format!("{project}/views/{}", row["id"].as_str().expect("view ID"))
    };
    let table = view("table");
    let board = view("board");
    let reorder = format!("{table}/tasks/{second}/move");
    let before = json!({"taskRevision":"1","previousId":null,"nextId":first});
    let moved = editor
        .write("POST", &reorder, Some(FIRST), before.clone())
        .await;
    assert_eq!(moved.status, StatusCode::OK, "{}", moved.body);
    let page = owner.get(&format!("{table}/tasks")).await.body;
    assert_eq!(page["items"][0]["id"], second.as_str());

    let across = format!("{board}/tasks/{second}/move");
    let done_card = json!({"taskRevision":"1","previousId":null,"nextId":null,"status":"done"});
    let moved = editor
        .write("POST", &across, Some(FIRST), done_card.clone())
        .await;
    assert_eq!(moved.status, StatusCode::OK, "{}", moved.body);
    assert_eq!(data(&owner.get(&task).await.body, "status"), "done");
    let current = tag(&owner, &board).await;
    failure(
        &editor
            .write("POST", &across, Some(&current), done_card)
            .await,
        StatusCode::PRECONDITION_FAILED,
        "STALE_REVISION",
    );
    missing(
        &editor
            .write("PATCH", &board, Some(&current), json!({"title":"Mine"}))
            .await,
    );

    let member = format!("{project}/members/{}", account(&root));
    done(
        &owner
            .write("PATCH", &member, None, json!({"role":"viewer"}))
            .await,
    );
    forbidden(&editor.write("POST", &reorder, Some(FIRST), before).await);
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn an_editor_changes_tasks_but_not_the_project(pool: DbPool) {
    let (router, user, root) = sessions(pool).await;
    let client = |session| Client {
        router: &router,
        token: data(session, "token"),
    };
    let (owner, editor) = (client(&user), client(&root));
    let (project_id, project) = create(&owner, COLLECTION, None, json!({"title":"Beds"})).await;
    join(&owner, &editor, &project, "root", "editor").await;
    let title = json!({"title":"Dig"});
    let (id, task) = create(
        &editor,
        &format!("{project}/tasks"),
        Some(FIRST),
        title.clone(),
    )
    .await;
    let (_, subtask) = create(&editor, &format!("{task}/subtasks"), Some(FIRST), title).await;

    // The change is the editor's, in the owner's project.
    let status = json!({"status":"done"});
    let patched = editor
        .write("PATCH", &subtask, Some(FIRST), status.clone())
        .await;
    assert_eq!(patched.status, StatusCode::OK);
    let batch = json!({"items":[{"id":id,"revision":"3"}],"priority":"high"});
    let batched = editor
        .write("PATCH", &format!("{project}/tasks"), None, batch)
        .await;
    assert_eq!(batched.status, StatusCode::OK, "{}", batched.body);
    let done_task = editor.write("PATCH", &task, Some("\"4\""), status).await;
    assert_eq!(done_task.status, StatusCode::OK);
    assert_eq!(owner.get(&task).await.body, done_task.body);
    for path in [&project, &task, &subtask] {
        let events = owner.get(&format!("{path}/activity")).await.body;
        let last = events["items"].as_array().and_then(|items| items.last());
        assert_eq!(
            last.expect("event")["actorUserId"],
            account(&root),
            "{path}"
        );
    }

    // The project itself, its set-up and its people stay the owner's.
    let current = tag(&owner, &project).await;
    let current = Some(current.as_str());
    missing(
        &editor
            .write("PATCH", &project, current, json!({"title":"Mine"}))
            .await,
    );
    missing(&editor.write("DELETE", &project, current, Value::Null).await);
    let field = json!({"title":"Cost","type":"number"});
    missing(
        &editor
            .write("POST", &format!("{project}/fields"), current, field)
            .await,
    );
    let view = json!({"title":"Mine","layout":"table"});
    missing(
        &editor
            .write("POST", &format!("{project}/views"), current, view)
            .await,
    );
    forbidden(&invite(&editor, &project, "gardener", "viewer").await);
    let own = json!({"title":"Beds","goalId":MISSING});
    let created = editor.write("POST", COLLECTION, None, own).await;
    assert!(created.status.is_client_error());

    let deleted = editor
        .write("DELETE", &task, Some("\"5\""), Value::Null)
        .await;
    done(&deleted);
    missing(&owner.get(&task).await);

    // An editor turned viewer can only look.
    let member = format!("{project}/members/{}", account(&root));
    done(
        &owner
            .write("PATCH", &member, None, json!({"role":"viewer"}))
            .await,
    );
    let tasks = format!("/api/v1/projects/{project_id}/tasks");
    assert_eq!(editor.get(&tasks).await.status, StatusCode::OK);
    forbidden(
        &editor
            .write("POST", &tasks, current, json!({"title":"No"}))
            .await,
    );
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn shared_work_appears_in_the_member_s_planning(pool: DbPool) {
    let (router, user, root) = sessions(pool).await;
    let client = |session| Client {
        router: &router,
        token: data(session, "token"),
    };
    let (owner, member) = (client(&user), client(&root));
    let (goal_id, goal) = create(&owner, GOALS, None, json!({"title":"Garden"})).await;
    let project = json!({"title":"Beds","goalId":goal_id});
    let (project_id, project) = create(&owner, COLLECTION, None, project).await;
    let tasks = format!("{project}/tasks");
    let (task_id, _) = create(&owner, &tasks, Some(FIRST), json!({"title":"Dig"})).await;
    let paths = [
        "/api/v1/planning/open-tasks".to_owned(),
        "/api/v1/planning/progress".to_owned(),
        format!("/api/v1/planning/tasks?projectIds={project_id}"),
        format!("/api/v1/planning/tasks?goalIds={goal_id}"),
    ];
    for path in &paths {
        assert_eq!(member.get(path).await.body["total"], 0, "{path}");
    }
    join(&owner, &member, &goal, "root", "viewer").await;
    for path in &paths {
        let seen = member.get(path).await.body;
        assert_eq!(seen, owner.get(path).await.body, "{path}");
        let id = if path.ends_with("progress") {
            &project_id
        } else {
            &task_id
        };
        assert_eq!(seen["items"][0]["id"], id.as_str(), "{path}");
        assert_eq!(seen["total"], 1, "{path}");
    }
    done(
        &owner
            .write(
                "DELETE",
                &format!("{goal}/members/{}", account(&root)),
                None,
                Value::Null,
            )
            .await,
    );
    for path in &paths {
        assert_eq!(member.get(path).await.body["total"], 0, "{path}");
    }
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn owners_manage_each_grant_and_members_see_effective_roles(pool: DbPool) {
    let (router, user, root) = sessions(pool).await;
    let other = register(&router, "observer", None).await;
    let client = |session| Client {
        router: &router,
        token: data(session, "token"),
    };
    let (owner, editor, viewer) = (client(&user), client(&root), client(&other));
    let (id, goal) = create(&owner, GOALS, None, json!({"title":"Garden"})).await;
    let (_, project) = create(
        &owner,
        COLLECTION,
        None,
        json!({"title":"Beds","goalId":id}),
    )
    .await;
    let members = format!("{project}/members");
    join(&owner, &editor, &goal, "root", "editor").await;
    join(&owner, &editor, &project, "root", "viewer").await;
    join(&owner, &viewer, &project, "observer", "viewer").await;
    join(&owner, &viewer, &goal, "observer", "viewer").await;

    let grants = owner.get(&members).await.body;
    assert_eq!(grants["total"], 5);
    for (account, inherited, role) in [
        (account(&root), true, "editor"),
        (account(&root), false, "viewer"),
        (account(&other), true, "viewer"),
        (account(&other), false, "viewer"),
    ] {
        assert!(
            grants["items"]
                .as_array()
                .expect("members")
                .iter()
                .any(|entry| entry["id"] == account
                    && entry["inherited"] == inherited
                    && entry["role"] == role),
            "{grants}"
        );
    }
    for member in [&editor, &viewer] {
        let people = member.get(&members).await.body;
        assert_eq!(people["total"], 3);
        assert!(
            people["items"]
                .as_array()
                .expect("members")
                .iter()
                .any(|entry| entry["id"] == account(&root) && entry["role"] == "editor")
        );
    }
    let from_goal = format!("{goal}/members/{}", account(&root));
    done(&owner.write("DELETE", &from_goal, None, Value::Null).await);
    missing(&editor.get(&goal).await);
    assert_eq!(
        editor.get(SHARED).await.body["data"]["projects"][0]["role"],
        "viewer"
    );
    let direct = format!("{members}/{}", account(&other));
    done(&owner.write("DELETE", &direct, None, Value::Null).await);
    assert_eq!(viewer.get(&goal).await.status, StatusCode::OK);
    assert_eq!(viewer.get(&project).await.status, StatusCode::OK);
    let remaining = format!("{members}/{}", account(&root));
    done(&owner.write("DELETE", &remaining, None, Value::Null).await);
    missing(&editor.get(&project).await);
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn private_goals_are_absent_from_project_filters_and_saved_views(pool: DbPool) {
    let (router, user, root) = sessions(pool).await;
    let other = register(&router, "observer", None).await;
    let client = |session| Client {
        router: &router,
        token: data(session, "token"),
    };
    let (owner, editor, viewer) = (client(&user), client(&root), client(&other));
    let (id, goal) = create(&owner, GOALS, None, json!({"title":"Garden"})).await;
    let (_, project) = create(
        &owner,
        COLLECTION,
        None,
        json!({"title":"Beds","goalId":id}),
    )
    .await;
    let tasks = format!("{project}/tasks");
    create(&owner, &tasks, Some(FIRST), json!({"title":"Plant"})).await;
    let views = owner.get(&format!("{project}/views")).await.body;
    let view_id = views["items"][0]["id"].as_str().expect("first view");
    let view = format!("{project}/views/{view_id}");
    let saved = owner
        .write(
            "PATCH",
            &view,
            Some(&tag(&owner, &view).await),
            json!({"filter":"goal:Garden"}),
        )
        .await;
    assert_eq!(saved.status, StatusCode::OK, "{}", saved.body);
    let listing = format!("{view}/tasks");
    for (member, name, role) in [(&editor, "root", "editor"), (&viewer, "observer", "viewer")] {
        join(&owner, member, &project, name, role).await;
        missing(&member.get(&goal).await);
        assert_eq!(member.get(&listing).await.body["total"], 0);
        for (filter, visible) in [
            ("goal:Garden", 0),
            ("goal:Other", 0),
            ("has:goal", 0),
            ("no:goal", 1),
            ("-goal:Garden", 1),
        ] {
            for path in [&tasks, &listing] {
                let page = member.get(&format!("{path}?filter={filter}")).await;
                assert_eq!(
                    page.body["total"], visible,
                    "{role} {path} {filter}: {}",
                    page.body
                );
            }
        }
        join(&owner, member, &goal, name, role).await;
        assert_eq!(member.get(&listing).await.body["total"], 1);
    }
    assert_eq!(owner.get(&listing).await.body["total"], 1);
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn viewers_only_list_labels_used_in_the_project(pool: DbPool) {
    let (router, user, root) = sessions(pool).await;
    let other = register(&router, "observer", None).await;
    let client = |session| Client {
        router: &router,
        token: data(session, "token"),
    };
    let (owner, editor, viewer) = (client(&user), client(&root), client(&other));
    let (id, project) = create(&owner, COLLECTION, None, json!({"title":"Beds"})).await;
    let (_, task) = create(
        &owner,
        &format!("{project}/tasks"),
        Some(FIRST),
        json!({"title":"Plant"}),
    )
    .await;
    crate::labels::create(&owner, None).await;
    let used = crate::labels::create(&owner, Some(&id)).await;
    let (_, link) = create(
        &owner,
        &format!("{task}/label-assignments"),
        None,
        json!({"labelId":used["id"]}),
    )
    .await;
    join(&owner, &editor, &project, "root", "editor").await;
    join(&owner, &viewer, &project, "observer", "viewer").await;
    let labels = format!("{project}/available-labels?limit=1");
    assert_eq!(owner.get(&labels).await.body["total"], 2);
    let editor_total = if crate::device::is_selected() { 1 } else { 2 };
    assert_eq!(editor.get(&labels).await.body["total"], editor_total);
    assert_eq!(
        viewer.get(&labels).await.body,
        json!({"total":1,"items":[used]})
    );
    assert_eq!(
        viewer.get(&format!("{labels}&offset=1")).await.body,
        json!({"total":1,"items":[]})
    );
    done(&owner.write("DELETE", &link, Some(FIRST), Value::Null).await);
    assert_eq!(
        viewer.get(&labels).await.body,
        json!({"total":0,"items":[]})
    );
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn collaborators_see_owner_activity_in_the_cursor_without_private_content(pool: DbPool) {
    let (router, user, root) = sessions(pool).await;
    let other = register(&router, "observer", None).await;
    let client = |session| Client {
        router: &router,
        token: data(session, "token"),
    };
    let (owner, editor, viewer) = (client(&user), client(&root), client(&other));
    let (_, project) = create(&owner, COLLECTION, None, json!({"title":"Shared"})).await;
    join(&owner, &editor, &project, "root", "editor").await;
    join(&owner, &viewer, &project, "observer", "viewer").await;
    let mut before = Vec::new();
    for account in [&owner, &editor, &viewer] {
        before.push((account, crate::changes::cursor(account).await));
    }
    let (_, private) = create(&owner, GOALS, None, json!({"title":"Private"})).await;
    for (account, earlier) in before {
        assert_ne!(crate::changes::cursor(account).await, earlier);
    }
    missing(&editor.get(&private).await);
    missing(&viewer.get(&private).await);
}
