//! Exercise the same calls over HTTP and through the local program's JSON-RPC bridge.

use jiff::{Timestamp, ToSpan, tz::Offset};
use milestones_tools::CallError;

use super::*;

enum Endpoint<'a> {
    Hosted(&'a Http),
    Local(&'a mut Bridge),
}

async fn connection(world: &World, name: &str, project: Option<&str>) -> Http {
    let ids = project.map(|id| [id]);
    let body = json!({
        "name":name, "write":true, "allowDestructive":false, "projectIds":ids, "expiresInDays":1
    });
    let issued = send(&world.http(), "POST", "/api/v1/mcp/connections", body).await;
    let token = issued["data"]["token"].as_str().expect("connection token");
    Http::new(&world.url, Some(token)).expect("server")
}

impl Endpoint<'_> {
    async fn request(&mut self, method: &str, params: Value) -> Value {
        match self {
            Self::Local(bridge) => request(bridge, method, params).await,
            Self::Hosted(http) => {
                let message = json!({"jsonrpc":"2.0", "id":7, "method":method, "params":params});
                let answer = send(http, "POST", "/mcp", message).await;
                assert_eq!(answer["id"], 7);
                answer
            }
        }
    }

    async fn tool(&mut self, name: &str, arguments: Value) -> Result<Value, String> {
        let params = json!({"name":name, "arguments":arguments});
        tool_result(&self.request("tools/call", params).await)
    }

    async fn overviews(&mut self, overdue: &[&str], blocked: &[&str]) {
        let answer = self.request("resources/list", json!({})).await;
        let entries = answer["result"]["resources"].as_array().expect("resources");
        for (name, titles) in [
            ("this-week", &["Follow-up"][..]),
            ("overdue", overdue),
            ("blocked", blocked),
        ] {
            let uri = format!("milestones://{name}");
            assert!(entries.iter().any(|entry| entry["uri"] == uri), "{uri}");
            let answer = self.request("resources/read", json!({"uri":uri})).await;
            let resource = &answer["result"]["contents"][0];
            assert_eq!(resource["uri"], uri, "{answer}");
            assert_eq!(resource["mimeType"], "application/json");
            let text = resource["text"].as_str().expect("JSON text");
            let page: Value = serde_json::from_str(text).expect("task page");
            let found: Vec<_> = page["items"]
                .as_array()
                .expect("tasks")
                .iter()
                .map(|task| task["title"].as_str().expect("title"))
                .collect();
            assert_eq!(found, titles, "{uri}");
            assert!(page["nextOffset"].is_null());
        }
    }
}

async fn link_projects(rpc: &mut Endpoint<'_>, project: &Value, blocker: &Value) {
    // Stay away from midnight boundaries while the two connector runs are in flight.
    let upcoming = Offset::UTC
        .to_datetime(Timestamp::now())
        .date()
        .saturating_add(2.days());
    let task = rpc
        .tool(
            "create_task",
            json!({
                "projectId":project["id"], "title":"Follow-up", "end":upcoming.to_string()
            }),
        )
        .await
        .expect("due this week");
    rpc.tool(
        "add_dependency",
        json!({
            "blocker":{"taskId":blocker["id"]}, "blocked":{"taskId":task["id"]}
        }),
    )
    .await
    .expect("cross-project dependency");
}

// MCP lists iterations but only the planning API creates them.
async fn append(device: &Engine<Http>, path: String, revision: i64, body: Value) -> Value {
    let reply = device
        .request(Call {
            method: "POST".to_owned(),
            path,
            headers: vec![("if-match".to_owned(), format!("\"{revision}\""))],
            payload: Payload::Json(body.to_string()),
        })
        .await;
    assert!(
        reply.is_success(),
        "{}",
        String::from_utf8_lossy(&reply.body)
    );
    let body: Value = serde_json::from_slice(&reply.body).expect("JSON");
    body["data"].clone()
}

async fn iteration_args(device: &Engine<Http>, project: &Value) -> Value {
    device.sync().await.expect("sync the new project");
    let id = project["id"].as_str().expect("project");
    let path = format!("/api/v1/projects/{id}/fields");
    let field = append(
        device,
        path.clone(),
        project["revision"].as_i64().expect("MCP project revision"),
        json!({
            "title":"Sprint", "type":"iteration"
        }),
    )
    .await;
    let field_id = field["id"].as_str().expect("field");
    append(
        device,
        format!("{path}/{field_id}/iterations"),
        field["revision"]
            .as_str()
            .expect("field revision")
            .parse()
            .expect("numeric revision"),
        json!({
            "firstDate":"2030-01-07", "durationDays":5, "count":2, "breakDays":2
        }),
    )
    .await;
    json!({"projectId":id, "fieldId":field_id, "limit":1})
}

async fn check_tools(world: &World, device: &Engine<Http>, mut rpc: Endpoint<'_>) {
    let allowed = rpc
        .tool("create_project", json!({"title":"Other"}))
        .await
        .expect("allowed");
    let project = rpc
        .tool("create_project", json!({"title":"Launch"}))
        .await
        .expect("project");
    let iterations = iteration_args(device, &project).await;
    let page = rpc
        .tool("list_iterations", iterations.clone())
        .await
        .expect("iterations");
    assert_eq!(page["items"][0]["start"], "2030-01-07");
    assert_eq!(page["items"][0]["end"], "2030-01-11");
    assert_eq!(page["nextOffset"], 1);

    let task = rpc
        .tool(
            "create_task",
            json!({"projectId":project["id"],"title":"Ship","end":"2000-01-01"}),
        )
        .await
        .expect("task");
    link_projects(&mut rpc, &allowed, &task).await;
    rpc.overviews(&["Ship"], &["Follow-up"]).await;
    let mut link = json!({
        "taskId":task["id"],"revision":task["revision"],"app":"taskies",
        "server":"https://tasks.example.com","id":Uuid::now_v7(),
    });
    let linked = rpc.tool("link_task", link.clone()).await.expect("linked");
    link["revision"] = linked["revision"].clone();

    let goal = rpc
        .tool("create_goal", json!({"title":"Release"}))
        .await
        .expect("goal");
    let mut edit = json!({"goalId":goal["id"], "revision":goal["revision"], "title":"Publish"});
    let updated = rpc
        .tool("update_goal", edit.clone())
        .await
        .expect("updated");
    assert_eq!(updated["title"], "Publish");
    assert_eq!(updated["revision"], 2);
    edit["title"] = json!("Overwritten");
    assert_eq!(
        rpc.tool("update_goal", edit.clone()).await.unwrap_err(),
        "The record has changed. Reload it before editing."
    );
    edit["revision"] = updated["revision"].clone();

    check_single_project_grant(world, &mut rpc, &allowed, iterations, edit, &link).await;
    check_unlink_with_full_access(&mut rpc, &project, &task, link).await;
}

async fn check_single_project_grant(
    world: &World,
    rpc: &mut Endpoint<'_>,
    allowed: &Value,
    iterations: Value,
    edit: Value,
    link: &Value,
) {
    // A hosted grant belongs to the token. Changing the account defaults leaves it intact.
    let allowed = allowed["id"].as_str().expect("other project");
    let selected;
    let mut scoped = match rpc {
        Endpoint::Hosted(_) => {
            selected = connection(world, "Selected", Some(allowed)).await;
            Endpoint::Hosted(&selected)
        }
        Endpoint::Local(bridge) => {
            let line = format!("access --write --project {allowed}");
            world.run(&line, &[]).await.expect("select one project");
            Endpoint::Local(bridge)
        }
    };
    let visible = scoped
        .tool("list_projects", json!({}))
        .await
        .expect("scope");
    assert_eq!(visible["items"].as_array().map(Vec::len), Some(1));
    assert_eq!(visible["items"][0]["id"], allowed);
    // The follow-up stays visible, but its hidden predecessor must not be inferred.
    scoped.overviews(&[], &[]).await;
    for (name, args, expected) in [
        ("list_iterations", iterations, CallError::OutOfReach),
        ("update_goal", edit, CallError::EveryProject),
        ("unlink_task", link.clone(), CallError::OutOfReach),
    ] {
        assert_eq!(
            scoped.tool(name, args).await.unwrap_err(),
            expected.to_string(),
            "{name}"
        );
    }
    if matches!(rpc, Endpoint::Local(_)) {
        world
            .run("access --write", &[])
            .await
            .expect("all projects");
    }
}

async fn check_unlink_with_full_access(
    rpc: &mut Endpoint<'_>,
    project: &Value,
    task: &Value,
    link: Value,
) {
    let goals = rpc.tool("list_goals", json!({})).await.expect("goals");
    assert_eq!(goals["items"][0]["title"], "Publish");
    let query = json!({"projectId":project["id"]});
    let before = rpc
        .tool("list_taskies_links", query.clone())
        .await
        .expect("still linked");
    assert_eq!(before["items"][0]["id"], link["id"]);
    let unlinked = rpc.tool("unlink_task", link).await.expect("unlinked");
    assert_eq!(unlinked["id"], task["id"]);
    let after = rpc.tool("list_taskies_links", query).await.expect("links");
    assert_eq!(after["items"], json!([]));
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn hosted_iterations_goals_and_links(pool: DbPool) {
    let world = World::new(pool).await;
    let device = world.device().await;
    let body = json!({"enabled":true, "allowDestructive":false, "projectIds":null});
    send(&world.http(), "PUT", "/api/v1/mcp/settings", body).await;
    let http = connection(&world, "All", None).await;
    check_tools(&world, &device, Endpoint::Hosted(&http)).await;
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn local_iterations_goals_and_links(pool: DbPool) {
    let world = World::new(pool).await;
    let device = world.private_device().await;
    world
        .login("--write", &[PASSWORD, PASSPHRASE])
        .await
        .expect("sign in");
    check_tools(&world, &device, Endpoint::Local(&mut world.bridge())).await;
}
