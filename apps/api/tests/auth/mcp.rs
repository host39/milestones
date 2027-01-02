#[path = "mcp/authorization.rs"]
mod authorization;
#[path = "mcp/moves.rs"]
mod moves;
#[path = "mcp/undo.rs"]
mod undo;

use std::io::Cursor;

use axum::Router;
use axum::body::Body;
use axum::http::StatusCode;
use axum::http::header::{ACCEPT, AUTHORIZATION, CACHE_CONTROL, CONTENT_TYPE, WWW_AUTHENTICATE};
use http_body_util::{BodyExt, Full};
use hyper::body::Bytes;
use milestones_core::BoxError;
use milestones_database::repositories::PgMcpRepository;
use milestones_database::{DbPool, operations::migrate};
use rsauth::opaque::generate_setup;
use rsauth::ports::{RandomTokens, TokenIssuer};
use rsauth::{AuthConfig, EncryptionConfig, GroupId, Principal, RsAuth, Signups, Since};
use serde_json::{Value, json};
use tokio::net::TcpListener;
use uuid::Uuid;

use crate::backups::preview_after;
use crate::encrypted::{line, me, start};
use crate::resources::Client;
use crate::sealed::storage;
use crate::{Reply, config, data, read, register, request, send, unauthorized};
use milestones_client::{BackupChoice, Engine};

async fn group_ids(auth: &RsAuth, principal: &Principal) -> Vec<GroupId> {
    let page = auth
        .sharing()
        .page(principal, Since::default())
        .await
        .unwrap();
    assert!(!page.more);
    let mut ids: Vec<_> = page.groups.into_iter().map(|group| group.id).collect();
    ids.sort_unstable_by_key(GroupId::as_uuid);
    ids
}

pub(crate) fn app_with_storage(
    pool: DbPool,
    auth: &RsAuth,
    storage: Option<(std::sync::Arc<milestones_api::LocalAttachments>, u64)>,
    config: milestones_api::AppConfig,
) -> Router {
    let app = crate::app_with_storage(pool.clone(), auth, storage, config);
    crate::device::over(pool, auth, app)
}

pub(crate) const MCP: &str = "/mcp";
const VERSION: &str = "2025-11-25";
const ACCEPT_TYPES: &str = "application/json, text/event-stream";

pub(crate) async fn rpc(
    app: &Router,
    token: Option<&str>,
    path: &str,
    message: Value,
    headers: &[(&str, &str)],
) -> Reply {
    let mut request = request("POST", path)
        .header(ACCEPT, ACCEPT_TYPES)
        .header(CONTENT_TYPE, "application/json");
    if let Some(token) = token {
        request = request.header(AUTHORIZATION, format!("Bearer {token}"));
    }
    for (name, value) in headers {
        request = request.header(*name, *value);
    }
    send(app, request.body(Body::from(message.to_string())).unwrap()).await
}

pub(crate) fn message(method: &str, params: Value) -> Value {
    json!({"jsonrpc":"2.0", "id":"streamable-http-test", "method":method, "params":params})
}

fn hello(version: &str) -> Value {
    message(
        "initialize",
        json!({
            "protocolVersion": version, "capabilities": {}, "clientInfo": {"name": "Milestones tests", "version": "1"}
        }),
    )
}

async fn personal_token(client: &Client<'_>, scope: &str) -> (String, String) {
    let issued = client
        .write(
            "POST",
            "/api/auth/tokens",
            None,
            json!({
                "name":"MCP test", "scopes":[scope], "expiresInDays":1
            }),
        )
        .await;
    assert_eq!(issued.status, StatusCode::CREATED);
    let id = issued.body["data"]["accessToken"]["id"].as_str().unwrap();
    (data(&issued.body, "token").to_string(), id.to_string())
}

pub(crate) async fn connection(
    client: &Client<'_>,
    name: &str,
    write: bool,
    destructive: bool,
    projects: Option<Vec<Uuid>>,
) -> (String, String) {
    let issued = client
        .write(
            "POST",
            "/api/v1/mcp/connections",
            None,
            json!({
                "name": name, "write": write, "allowDestructive": destructive,
                "projectIds": projects, "expiresInDays": 1
            }),
        )
        .await;
    assert_eq!(issued.status, StatusCode::CREATED, "{}", issued.body);
    let id = issued.body["data"]["accessToken"]["id"].as_str().unwrap();
    (data(&issued.body, "token").to_string(), id.to_string())
}

fn sign_in_needed(reply: &Reply) {
    assert_eq!(reply.status, StatusCode::UNAUTHORIZED);
    assert_eq!(reply.body["code"], "UNAUTHORIZED");
    let challenge = reply.headers[WWW_AUTHENTICATE].to_str().unwrap();
    assert!(challenge.starts_with("Bearer resource_metadata="));
}

async fn project(client: &Client<'_>, title: &str) -> Uuid {
    let created = client
        .write("POST", "/api/v1/projects", None, json!({"title":title}))
        .await;
    assert_eq!(created.status, StatusCode::CREATED, "{}", created.body);
    data(&created.body, "id").parse().unwrap()
}

async fn tools_over_http(app: Router, token: &str, project: Uuid) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let socket = tokio::net::TcpStream::connect(address).await.unwrap();
    let (mut client, connection) =
        hyper::client::conn::http1::handshake(hyper_util::rt::TokioIo::new(socket))
            .await
            .unwrap();
    let streaming = tokio::spawn(connection);

    let exchange = |payload: Value| {
        hyper::Request::post(MCP)
            .header("Host", address.to_string())
            .header(AUTHORIZATION, format!("Bearer {token}"))
            .header(CONTENT_TYPE, "application/json")
            .header(ACCEPT, ACCEPT_TYPES)
            .header("MCP-Protocol-Version", VERSION)
            .body(Full::new(Bytes::from(payload.to_string())))
            .unwrap()
    };
    let response = client.send_request(exchange(hello(VERSION))).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()[CONTENT_TYPE], "application/json");
    assert_eq!(response.headers()[CACHE_CONTROL], "private, no-store");
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    let initialized: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(initialized["id"], "streamable-http-test");
    assert_eq!(initialized["result"]["protocolVersion"], VERSION);
    assert!(initialized["result"]["capabilities"]["tools"].is_object());

    let notification = json!({"jsonrpc":"2.0", "method":"notifications/initialized"});
    let response = client.send_request(exchange(notification)).await.unwrap();
    assert_eq!(response.status(), StatusCode::ACCEPTED);
    assert!(
        response
            .into_body()
            .collect()
            .await
            .unwrap()
            .to_bytes()
            .is_empty()
    );
    let response = client
        .send_request(exchange(message("tools/list", json!({}))))
        .await
        .unwrap();
    let listed: Value =
        serde_json::from_slice(&response.into_body().collect().await.unwrap().to_bytes()).unwrap();
    let tools = listed["result"]["tools"].as_array().unwrap();
    assert!(!tools.is_empty());
    assert!(
        tools
            .iter()
            .all(|tool| tool["annotations"]["readOnlyHint"] == true)
    );

    let call = message(
        "tools/call",
        json!({"name":"get_project", "arguments":{"projectId":project}}),
    );
    let response = client.send_request(exchange(call)).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let answer: Value =
        serde_json::from_slice(&response.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert_eq!(answer["result"]["isError"], false);
    let result: Value =
        serde_json::from_str(answer["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(result["title"], "Selected");
    server.abort();
    streaming.abort();
}

pub(crate) async fn settings(client: &Client<'_>, input: Value) -> Reply {
    client
        .write("PUT", "/api/v1/mcp/settings", None, input)
        .await
}

/// The parsed result of a tool call, or its error text.
pub(crate) async fn call(
    app: &Router,
    token: &str,
    name: &str,
    arguments: Value,
) -> Result<Value, String> {
    let message = message("tools/call", json!({"name":name, "arguments":arguments}));
    let reply = rpc(app, Some(token), MCP, message, &[]).await;
    assert_eq!(reply.status, StatusCode::OK);
    let result = &reply.body["result"];
    let text = result["content"][0]["text"].as_str().unwrap();
    if result["isError"] == true {
        Err(text.to_owned())
    } else {
        Ok(serde_json::from_str(text).unwrap())
    }
}

pub(crate) async fn tokens(pool: &DbPool, setup: &str, enabled: bool) -> RsAuth {
    let encryption_key = RandomTokens.issue().0;
    let config = AuthConfig::builder()
        .encryption(
            rsauth::EncryptionConfig::new(rsauth::testing::Fakes::ENCRYPTION_KEY)
                .expect("test encryption key"),
        )
        .public_url(crate::SERVER)
        .setup_token(setup)
        .opaque_setup(generate_setup())
        .encryption(EncryptionConfig::new(encryption_key.expose()).unwrap())
        .registration(Signups::Open)
        .access_tokens(enabled)
        .build()
        .unwrap();
    RsAuth::builder()
        .pool(pool.clone())
        .config(config)
        .build()
        .await
        .unwrap()
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn remote_mcp_requires_read_tokens_and_selected_projects(pool: DbPool) {
    migrate::prepare(&pool, true).await.unwrap();
    let setup = RandomTokens.issue().0;
    let disabled = tokens(&pool, setup.expose(), false).await;
    let without_tokens = app_with_storage(pool.clone(), &disabled, None, config());
    let hello_reply = rpc(&without_tokens, None, MCP, hello(VERSION), &[]).await;
    assert_eq!(hello_reply.status, StatusCode::NOT_FOUND);

    let auth = tokens(&pool, setup.expose(), true).await;
    let mut configuration = config();
    configuration.web_origin = Some("https://browser.example.org".parse().unwrap());
    let app = app_with_storage(pool, &auth, None, configuration);
    let root = register(&app, "root", Some(setup.expose())).await;
    let user = register(&app, "gardener", None).await;
    let session = data(&root, "token");
    let root = Client {
        router: &app,
        token: session,
    };
    let user = Client {
        router: &app,
        token: data(&user, "token"),
    };
    let selected = project(&root, "Selected").await;
    let outside = project(&root, "Outside selection").await;
    let foreign = project(&user, "Foreign project").await;
    let (read_token, token_id) =
        connection(&root, "Project reader", false, false, Some(vec![selected])).await;
    let (write_token, _) = personal_token(&root, "write").await;
    settings(
        &root,
        json!({"enabled":false, "allowDestructive":false, "projectIds":null}),
    )
    .await;

    let list = message("tools/list", json!({}));
    let off = rpc(&app, Some(&read_token), MCP, list, &[]).await;
    assert_eq!(off.status, StatusCode::OK);
    assert_eq!(off.body["error"]["code"], -32001);
    let choice = |ids: Value| json!({"enabled":true, "allowDestructive":false, "projectIds":ids});
    for ids in [
        json!([selected, foreign]),
        json!([selected, selected]),
        json!([]),
        json!(["x"]),
    ] {
        let refused = settings(&root, choice(ids)).await;
        assert_eq!(refused.status, StatusCode::BAD_REQUEST);
    }
    assert_eq!(
        settings(&root, choice(json!([selected]))).await.status,
        StatusCode::OK
    );

    sign_in_needed(&rpc(&app, None, MCP, hello(VERSION), &[]).await);
    sign_in_needed(&rpc(&app, Some(session), MCP, hello(VERSION), &[]).await);
    assert_eq!(
        rpc(&app, Some(&write_token), MCP, hello(VERSION), &[])
            .await
            .status,
        StatusCode::FORBIDDEN
    );
    for path in [
        "/api/auth/me",
        "/api/v1/mcp/settings",
        "/api/v1/mcp/actions",
    ] {
        unauthorized(&read(&app, path, Some(&read_token)).await);
    }
    let browser = [
        ("Origin", "https://browser.example.org"),
        ("X-Milestones-CSRF", "1"),
    ];
    for (path, headers, status) in [
        ("/web/mcp", &browser[..], StatusCode::NOT_FOUND),
        (MCP, &browser[..], StatusCode::FORBIDDEN),
        (
            MCP,
            &[("MCP-Protocol-Version", "2010-01-01")][..],
            StatusCode::BAD_REQUEST,
        ),
    ] {
        let reply = rpc(&app, Some(&read_token), path, hello(VERSION), headers).await;
        assert_eq!(reply.status, status);
    }
    assert_eq!(
        read(&app, MCP, Some(&read_token)).await.status,
        StatusCode::METHOD_NOT_ALLOWED
    );
    assert_eq!(
        rpc(&app, Some(&read_token), MCP, hello("2025-03-26"), &[])
            .await
            .body["result"]["protocolVersion"],
        "2025-03-26"
    );

    tools_over_http(app.clone(), &read_token, selected).await;
    for (name, args) in [
        ("get_project", json!({"projectId":outside})),
        ("get_project", json!({"projectId":foreign})),
        ("list_tasks", json!({"projectId":selected, "limit":51})),
        ("create_task", json!({"projectId":selected, "title":"No"})),
    ] {
        let error = call(&app, &read_token, name, args).await.unwrap_err();
        assert!(!error.contains("Outside selection") && !error.contains("Foreign project"));
    }
    let revoke = root
        .write(
            "DELETE",
            &format!("/api/auth/tokens/{token_id}"),
            None,
            Value::Null,
        )
        .await;
    assert_eq!(revoke.status, StatusCode::NO_CONTENT);
    sign_in_needed(&rpc(&app, Some(&read_token), MCP, hello(VERSION), &[]).await);
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn a_hosted_connection_creates_private_goal_and_project_spaces(pool: DbPool) {
    migrate::prepare(&pool, true).await.unwrap();
    let setup = RandomTokens.issue().0;
    let auth = tokens(&pool, setup.expose(), true).await;
    let app = app_with_storage(pool.clone(), &auth, None, config());
    let owner = register(&app, "root", Some(setup.expose())).await;
    let client = Client {
        router: &app,
        token: data(&owner, "token"),
    };
    assert_eq!(
        settings(
            &client,
            json!({"enabled":true, "allowDestructive":false, "projectIds":null})
        )
        .await
        .status,
        StatusCode::OK
    );
    let (token, _) = connection(&client, "Planner", true, false, None).await;
    let goal = call(&app, &token, "create_goal", json!({"title":"Launch"}))
        .await
        .expect("hosted goal");
    let project = call(
        &app,
        &token,
        "create_project",
        json!({"title":"Plan", "goalId":goal["id"]}),
    )
    .await
    .expect("hosted child project");
    for (record, kind, parent) in [(&goal, "goal", None), (&project, "project", Some(&goal))] {
        let id: Uuid = serde_json::from_value(record["id"].clone()).expect("record ID");
        let parent: Option<Uuid> =
            parent.map(|row| serde_json::from_value(row["id"].clone()).expect("parent ID"));
        let (goal_id, group_parent, epoch, current): (Option<Uuid>, Option<Uuid>, i64, bool) =
            sqlx::query_as(
                "SELECT s.goal_id, g.parent_id, g.epoch, r.kid=g.kid
                 FROM sealed_spaces s JOIN auth.sharing_groups g ON g.id=s.id
                 JOIN sealed_records r ON r.space_id=s.id AND r.id=s.id
                 WHERE s.id=$1 AND r.kind=$2 AND NOT r.removed",
            )
            .bind(id)
            .bind(kind)
            .fetch_one(&pool)
            .await
            .expect("stored group and record");
        assert_eq!(
            (goal_id, group_parent, epoch, current),
            (parent, parent, 0, true)
        );
    }
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn mcp_changes_follow_connection_limits_and_are_recorded(pool: DbPool) {
    migrate::prepare(&pool, true).await.unwrap();
    let setup = RandomTokens.issue().0;
    let auth = tokens(&pool, setup.expose(), true).await;
    let app = app_with_storage(pool.clone(), &auth, None, config());
    let root = register(&app, "root", Some(setup.expose())).await;
    let user = register(&app, "gardener", None).await;
    let session = data(&root, "token");
    let root = Client {
        router: &app,
        token: session,
    };
    let defaults = read(&app, "/api/v1/mcp/settings", Some(session)).await;
    assert_eq!(
        defaults.body["data"],
        json!({"enabled":false, "allowDestructive":false, "projectIds":null})
    );
    let access = |destructive: bool| json!({"enabled":true, "allowDestructive":destructive, "projectIds":null});
    let missing = settings(&root, json!({"enabled":true, "allowDestructive":false})).await;
    assert_eq!(missing.status, StatusCode::BAD_REQUEST);
    assert_eq!(
        settings(&root, access(false)).await.body["data"],
        access(false)
    );
    let (limited, limited_id) = connection(&root, "Planner", true, false, None).await;

    let project = call(&app, &limited, "create_project", json!({"title":"Launch"}))
        .await
        .unwrap();
    let id = &project["id"];
    let edit = json!({"projectId":id, "revision":project["revision"]});
    assert_eq!(
        call(&app, &limited, "delete_project", edit.clone())
            .await
            .unwrap_err(),
        "Unknown tool."
    );
    settings(&root, access(true)).await;
    let (token, token_id) = connection(&root, "Administrator", true, true, None).await;
    let token = token.as_str();
    assert_eq!(
        call(&app, &limited, "delete_project", edit.clone())
            .await
            .unwrap_err(),
        "Unknown tool."
    );
    let stale = json!({"projectId":id, "revision":99});
    call(&app, token, "delete_project", stale)
        .await
        .unwrap_err();
    call(&app, token, "delete_project", edit).await.unwrap();

    let log = read(&app, "/api/v1/mcp/actions?limit=10", Some(session)).await;
    assert_eq!(log.body["total"], 3);
    let entries: Vec<_> = log.body["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| {
            let expected_token = if entry["tool"] == "create_project" {
                &limited_id
            } else {
                &token_id
            };
            assert_eq!(entry["tokenId"], expected_token.as_str());
            assert_eq!(&entry["recordId"], id);
            (
                entry["tool"].as_str().unwrap(),
                entry["outcome"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        entries,
        [
            ("delete_project", "succeeded"),
            ("delete_project", "failed"),
            ("create_project", "succeeded")
        ]
    );
    let other = read(&app, "/api/v1/mcp/actions", Some(data(&user, "token"))).await;
    assert_eq!(other.body["total"], 0);

    // Projects kept out of the Assistant stay out of MCP.
    let private = self::project(&root, "Private").await;
    root.write(
        "PUT",
        &format!("/api/v1/ai/projects/{private}/privacy"),
        None,
        json!({"excluded":true}),
    )
    .await;
    call(&app, token, "get_project", json!({"projectId":private}))
        .await
        .unwrap_err();

    for (method, params, key) in [
        ("prompts/list", json!({}), "prompts"),
        ("resources/list", json!({}), "resources"),
        ("resources/templates/list", json!({}), "resourceTemplates"),
        (
            "resources/read",
            json!({"uri":"milestones://projects"}),
            "contents",
        ),
        (
            "prompts/get",
            json!({"name":"weekly_status_report"}),
            "messages",
        ),
    ] {
        let reply = rpc(&app, Some(token), MCP, message(method, params), &[]).await;
        assert!(reply.body["result"][key].is_array(), "{method}");
    }
    let unknown = message("resources/read", json!({"uri":"milestones://secrets"}));
    let unknown = rpc(&app, Some(token), MCP, unknown, &[]).await;
    assert_eq!(unknown.body["error"]["code"], -32002);

    let logs = PgMcpRepository::new(
        pool.clone(),
        rsauth::sealer(
            &rsauth::EncryptionConfig::new(rsauth::testing::Fakes::ENCRYPTION_KEY)
                .expect("test key"),
            "milestones",
        ),
    );
    assert_eq!(logs.purge(1).await.unwrap(), 0);
    sqlx::query("UPDATE mcp_actions SET occurred_at = occurred_at - interval '2 days'")
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(logs.purge(1).await.unwrap(), 3);

    let mut limited = None;
    for _ in 0..130 {
        let reply = rpc(&app, Some(token), MCP, message("ping", json!({})), &[]).await;
        if reply.status == StatusCode::TOO_MANY_REQUESTS {
            limited = Some(reply);
            break;
        }
    }
    assert!(
        limited
            .expect("rate limit")
            .headers
            .contains_key("retry-after")
    );
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn paused_connections_keep_their_limits_and_disconnected_tokens_stay_revoked(pool: DbPool) {
    migrate::prepare(&pool, true).await.unwrap();
    let setup = RandomTokens.issue().0;
    let auth = tokens(&pool, setup.expose(), true).await;
    let mut configuration = config();
    configuration.web_origin = Some("https://browser.example.org".parse().unwrap());
    let app = app_with_storage(pool, &auth, None, configuration);
    let signed = register(&app, "root", Some(setup.expose())).await;
    let root = Client {
        router: &app,
        token: data(&signed, "token"),
    };
    let holiday = project(&root, "Holiday").await;
    let diary = project(&root, "Private diary").await;
    let (unrelated, unrelated_id) = personal_token(&root, "read").await;
    let browser_issue = request("POST", "/web/api/v1/mcp/connections")
        .header("Cookie", format!("__Host-milestones={}", root.token))
        .header("Origin", "https://browser.example.org")
        .header("Sec-Fetch-Site", "same-origin")
        .header("X-Milestones-CSRF", "1")
        .header(CONTENT_TYPE, "application/json")
        .body(Body::from(
            json!({"name":"Browser", "write":false, "allowDestructive":false, "projectIds":null})
                .to_string(),
        ))
        .unwrap();
    assert_eq!(
        send(&app, browser_issue).await.status,
        StatusCode::NOT_FOUND
    );
    let (first, first_id) =
        connection(&root, "Holiday planner", true, false, Some(vec![holiday])).await;
    let defaults = |enabled| json!({"enabled":enabled, "allowDestructive":true, "projectIds":null});
    assert_eq!(
        settings(&root, defaults(false)).await.status,
        StatusCode::OK
    );
    let listed = read(&app, "/api/v1/mcp/connections", Some(root.token)).await;
    assert_eq!(listed.body["total"], 1);
    assert_eq!(listed.body["items"][0]["id"], first_id);
    let (second, _) = connection(&root, "Local AI apps", true, true, Some(vec![diary])).await;
    for token in [&first, &second] {
        let paused = rpc(
            &app,
            Some(token),
            MCP,
            message("tools/list", json!({})),
            &[],
        )
        .await;
        assert_eq!(paused.body["error"]["code"], -32001);
    }

    assert_eq!(settings(&root, defaults(true)).await.status, StatusCode::OK);
    assert!(
        call(&app, &first, "get_project", json!({"projectId":holiday}))
            .await
            .is_ok()
    );
    assert!(
        call(&app, &first, "get_project", json!({"projectId":diary}))
            .await
            .is_err()
    );
    assert!(
        call(&app, &second, "get_project", json!({"projectId":diary}))
            .await
            .is_ok()
    );
    let tools = rpc(
        &app,
        Some(&first),
        MCP,
        message("tools/list", json!({})),
        &[],
    )
    .await;
    assert!(
        !tools.body["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .any(|tool| tool["name"] == "delete_project")
    );

    let unrelated_disconnect = root
        .write(
            "DELETE",
            &format!("/api/v1/mcp/connections/{unrelated_id}"),
            None,
            Value::Null,
        )
        .await;
    assert_eq!(unrelated_disconnect.status, StatusCode::NOT_FOUND);
    let revoked = root
        .write("DELETE", "/api/v1/mcp/connections", None, Value::Null)
        .await;
    assert_eq!(revoked.status, StatusCode::NO_CONTENT);
    let (new, _) = connection(&root, "New planner", false, false, None).await;
    let remaining = read(&app, "/api/auth/tokens", Some(root.token)).await;
    assert_eq!(remaining.body["total"], 2);
    assert!(
        remaining.body["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|token| token["id"] == unrelated_id)
    );
    for token in [&first, &second, &unrelated] {
        sign_in_needed(&rpc(&app, Some(token), MCP, hello(VERSION), &[]).await);
    }
    let active = rpc(&app, Some(&new), MCP, hello(VERSION), &[]).await;
    assert_eq!(active.body["result"]["protocolVersion"], VERSION);
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn a_change_is_undone_once_by_its_client_or_by_the_account(
    pool: DbPool,
) -> Result<(), BoxError> {
    migrate::prepare(&pool, true).await.unwrap();
    let setup = RandomTokens.issue().0;
    let auth = tokens(&pool, setup.expose(), true).await;
    let (folder, files) = storage(&pool).await;
    let app = app_with_storage(
        pool.clone(),
        &auth,
        Some((files.clone(), 1 << 21)),
        config(),
    );
    let root = register(&app, "root", Some(setup.expose())).await;
    let wire = line(&app, &root, false);
    let (device, _) = start(&wire, &root).await;
    let user = register(&app, "gardener", None).await;
    let stranger = Client {
        router: &app,
        token: data(&user, "token"),
    };
    let root = Client {
        router: &app,
        token: data(&root, "token"),
    };
    let on =
        |enabled: bool| json!({"enabled":enabled, "allowDestructive":false, "projectIds":null});
    settings(&root, on(true)).await;
    let mut clients = Vec::new();
    for name in ["Planner", "Other"] {
        let (token, _) = connection(&root, name, true, false, None).await;
        clients.push(token);
    }
    let project = project(&root, "Launch").await;
    let rename = async |title: &str| {
        let current = call(
            &app,
            &clients[0],
            "get_project",
            json!({"projectId":project}),
        )
        .await
        .unwrap();
        let edit = json!({"projectId":project, "revision":current["revision"], "title":title});
        let changed = call(&app, &clients[0], "update_project", edit).await;
        changed.unwrap()["changeId"].as_str().unwrap().to_owned()
    };
    let title = async || {
        let project = read(
            &app,
            &format!("/api/v1/projects/{project}"),
            Some(root.token),
        )
        .await;
        project.body["data"]["title"].clone()
    };

    let task = json!({"projectId":project, "title":"Notes"});
    let task = call(&app, &clients[0], "create_task", task).await.unwrap();
    assert_eq!(
        preview_after(&device, "creating a task over MCP")
            .await
            .tasks,
        1
    );
    let text = "a\n".repeat(512 * 1024);
    let file = json!({"taskId":task["id"], "fileName":"notes.txt", "text":text});
    let file = call(&app, &clients[0], "add_attachment", file)
        .await
        .unwrap();
    assert_eq!(
        preview_after(&device, "uploading an attachment over MCP")
            .await
            .attachments,
        1
    );
    let wanted = json!({"name":"read_attachment", "arguments":{"taskId":task["id"], "attachmentId":file["id"]}});
    let found = rpc(
        &app,
        Some(&clients[0]),
        MCP,
        message("tools/call", wanted),
        &[],
    )
    .await;
    assert_eq!(found.body["result"]["content"][1]["text"], text);

    let first = json!({"changeId": rename("First").await});
    preview_after(&device, "renaming a project over MCP").await;
    let refused = "This change cannot be undone, or it already was.";
    let foreign = call(&app, &clients[1], "undo_change", first.clone()).await;
    assert_eq!(foreign.unwrap_err(), refused);
    call(&app, &clients[0], "undo_change", first.clone())
        .await
        .unwrap();
    assert_eq!(title().await, "Launch");
    preview_after(&device, "undoing a project rename over MCP").await;
    let again = call(&app, &clients[0], "undo_change", first).await;
    assert_eq!(again.unwrap_err(), refused);

    let second = rename("Second").await;
    settings(&root, on(false)).await;
    let path = format!("/api/v1/mcp/actions/{second}/undo");
    let foreign = stranger.write("POST", &path, None, json!({})).await;
    assert_eq!(foreign.status, StatusCode::UNPROCESSABLE_ENTITY);
    let undone = root.write("POST", &path, None, json!({})).await;
    assert_eq!(undone.status, StatusCode::OK, "{}", undone.body);
    assert_eq!(undone.body["data"], json!({"skipped":0}));
    assert_eq!(title().await, "Launch");
    let again = root.write("POST", &path, None, json!({})).await;
    assert_eq!(again.body["code"], "CANNOT_UNDO");

    device.sync().await?;
    let choice = BackupChoice {
        projects: None,
        include_attachments: true,
    };
    let archive = device.back_up(&choice, None).await?;
    let preview = device.preview_backup(archive.clone(), None).await?;
    assert_eq!(
        (preview.projects, preview.tasks, preview.attachments),
        (1, 1, 1)
    );
    let (_, plan) =
        milestones_backup::merge::plan(Cursor::new(archive), device.account(), |_, _| Ok(None))
            .expect("published MCP changes should pass restore validation");
    assert_eq!(plan.data().projects[0].fields().title, "Launch");
    assert_eq!(plan.data().work[0].1.fields().title, "Notes");
    assert_eq!(plan.data().attachments[0].1.byte_size(), text.len() as u64);

    // A change that failed to undo can be tried again.
    settings(&root, on(true)).await;
    let third = rename("Third").await;
    rename("Fourth").await;
    let path = format!("/api/v1/mcp/actions/{third}/undo");
    for _ in 0..2 {
        let stale = root.write("POST", &path, None, json!({})).await;
        assert_eq!(stale.status, StatusCode::PRECONDITION_FAILED);
    }
    let log = read(&app, "/api/v1/mcp/actions?limit=50", Some(root.token)).await;
    let entry = |id: &str| {
        let items = log.body["items"].as_array().unwrap();
        items.iter().find(|entry| entry["id"] == id).unwrap()
    };
    assert_eq!(entry(&second)["canUndo"], false);
    assert!(entry(&second)["undoneAt"].is_string());
    assert_eq!(entry(&third)["canUndo"], true);
    tokio::fs::remove_dir_all(folder).await?;
    Ok(())
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn private_accounts_refuse_hosted_changes_and_undo(pool: DbPool) -> Result<(), BoxError> {
    migrate::prepare(&pool, true).await?;
    let setup = RandomTokens.issue().0;
    let auth = tokens(&pool, setup.expose(), true).await;
    let app = crate::app(pool.clone(), &auth);
    let account = register(&app, "root", Some(setup.expose())).await;
    let client = Client {
        router: &app,
        token: data(&account, "token"),
    };
    let engine = Engine::connect(line(&app, &account, false), me(&account), None, None).await?;
    let (token, _) = connection(&client, "Before closing the vault", true, false, None).await;
    assert_eq!(
        settings(
            &client,
            json!({"enabled":true, "allowDestructive":false, "projectIds":null})
        )
        .await
        .status,
        StatusCode::OK
    );
    let created = call(
        &app,
        &token,
        "create_project",
        json!({"title":"Before closing"}),
    )
    .await
    .expect("hosted edit");
    let (keys, slots) = crate::device::new_vault();
    engine.only_my_devices(keys, slots).await?;

    let tried = rpc(
        &app,
        Some(&token),
        MCP,
        message(
            "tools/call",
            json!({
                "name":"create_project", "arguments":{"title":"Server must not open"}
            }),
        ),
        &[],
    )
    .await;
    assert!(tried.body.get("error").is_some(), "{}", tried.body);
    let undo = client
        .write(
            "POST",
            &format!(
                "/api/v1/mcp/actions/{}/undo",
                created["changeId"].as_str().unwrap()
            ),
            None,
            json!({}),
        )
        .await;
    assert_eq!(undo.body["code"], "VAULT_CLOSED");
    let actions: i64 = sqlx::query_scalar("SELECT count(*) FROM mcp_actions")
        .fetch_one(&pool)
        .await?;
    assert_eq!(actions, 1);
    Ok(())
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn connected_tools_cannot_export_backups_or_change_device_selection(
    pool: DbPool,
) -> Result<(), BoxError> {
    migrate::prepare(&pool, true).await?;
    let setup = RandomTokens.issue().0;
    let auth = tokens(&pool, setup.expose(), true).await;
    let app = app_with_storage(pool, &auth, None, config());
    let account = register(&app, "root", Some(setup.expose())).await;
    let owner = Client {
        router: &app,
        token: data(&account, "token"),
    };
    let selected = project(&owner, "Selected").await;
    project(&owner, "Private").await;
    let (token, _) = connection(&owner, "Scoped reader", true, false, Some(vec![selected])).await;
    assert_eq!(
        settings(
            &owner,
            json!({
                "enabled":true, "allowDestructive":false, "projectIds":[selected]
            })
        )
        .await
        .status,
        StatusCode::OK
    );
    for name in ["get_backup", "create_backup"] {
        let reply = rpc(
            &app,
            Some(&token),
            MCP,
            message(
                "tools/call",
                json!({
                    "name":name, "arguments":{}
                }),
            ),
            &[],
        )
        .await;
        assert!(
            reply.body.get("error").is_some() || reply.body["result"]["isError"] == true,
            "{}",
            reply.body
        );
    }
    let retired = owner
        .write("POST", "/api/v1/backups", None, json!({}))
        .await;
    assert_eq!(retired.status, StatusCode::NOT_FOUND);
    let wire = line(&app, &account, false);
    let (device, _) = start(&wire, &account).await;
    for (projects, count) in [
        (Some(std::collections::BTreeSet::from([selected])), 1),
        (None, 2),
    ] {
        let choice = BackupChoice {
            projects,
            include_attachments: false,
        };
        let archive = device.back_up(&choice, None).await?;
        assert_eq!(device.preview_backup(archive, None).await?.projects, count);
    }
    Ok(())
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn sharing_a_private_project_or_task_requires_a_confirmed_move(pool: DbPool) {
    migrate::prepare(&pool, true).await.unwrap();
    let setup = RandomTokens.issue().0;
    let auth = tokens(&pool, setup.expose(), true).await;
    let app = app_with_storage(pool.clone(), &auth, None, config());
    let root = register(&app, "root", Some(setup.expose())).await;
    let collaborator = register(&app, "collaborator", None).await;
    let owner = Client {
        router: &app,
        token: data(&root, "token"),
    };
    let member = Client {
        router: &app,
        token: data(&collaborator, "token"),
    };

    let goal = owner
        .write(
            "POST",
            "/api/v1/goals",
            None,
            json!({"title":"Shared goal"}),
        )
        .await;
    assert_eq!(goal.status, StatusCode::CREATED);
    let goal = data(&goal.body, "id");
    let destination = owner
        .write(
            "POST",
            "/api/v1/projects",
            None,
            json!({"title":"Destination", "goalId":goal}),
        )
        .await;
    assert_eq!(destination.status, StatusCode::CREATED);
    let target = data(&destination.body, "id");
    let goal_path = format!("/api/v1/goals/{goal}");
    crate::sharing::join(&owner, &member, &goal_path, "collaborator", "editor").await;

    let private = project(&owner, "Private project").await;
    let source = project(&owner, "Private task source").await;
    let private_path = format!("/api/v1/projects/{private}");
    assert_eq!(
        settings(
            &owner,
            json!({
                "enabled": true, "allowDestructive": false, "projectIds": null
            })
        )
        .await
        .status,
        StatusCode::OK
    );
    let (token, _) = connection(&owner, "Move tasks", true, false, None).await;
    let task = call(
        &app,
        &token,
        "create_task",
        json!({"projectId":source,"title":"Private task"}),
    )
    .await
    .unwrap();
    let task_id = task["id"].as_str().unwrap();
    let source_path = format!("/api/v1/projects/{source}");
    let from = format!("{source_path}/tasks/{task_id}");
    let to = format!("/api/v1/projects/{target}/tasks/{task_id}");

    for (tool, arguments) in [
        ("get_goal", json!({"goalId":goal})),
        ("get_project", json!({"projectId":target})),
    ] {
        let info = call(&app, &token, tool, arguments).await.unwrap();
        assert_eq!(info["sharedWith"][0]["role"], "editor");
        assert_eq!(
            info["sharedWith"][0]["name"],
            collaborator["data"]["user"]["displayName"]
        );
    }
    let move_project = json!({"projectId":private,"revision":1,"goalId":goal});
    let move_task = json!({"taskId":task_id,"revision":task["revision"],"projectId":target});
    for (tool, arguments) in [("update_project", &move_project), ("move_task", &move_task)] {
        let refused = call(&app, &token, tool, arguments.clone())
            .await
            .unwrap_err();
        assert!(refused.contains("Confirm that this move"), "{refused}");
    }
    let refused = owner
        .write(
            "PATCH",
            &private_path,
            Some(crate::resources::FIRST),
            json!({"goalId":goal}),
        )
        .await;
    assert_eq!(refused.body["code"], "SHARING_CONFIRMATION_REQUIRED");
    let refused = owner
        .write(
            "POST",
            &format!("{from}/move"),
            Some(crate::resources::FIRST),
            json!({"projectId":target}),
        )
        .await;
    assert_eq!(refused.body["code"], "SHARING_CONFIRMATION_REQUIRED");
    assert_eq!(
        member.get(&private_path).await.status,
        StatusCode::NOT_FOUND
    );
    for path in [&source_path, &from, &to] {
        assert_eq!(member.get(path).await.status, StatusCode::NOT_FOUND);
    }
    let unchanged = owner.get(&private_path).await;
    assert_eq!(unchanged.status, StatusCode::OK);
    assert_eq!(unchanged.body["data"]["goalId"], Value::Null);
    assert_eq!(owner.get(&from).await.status, StatusCode::OK);

    let mut move_project = move_project;
    move_project["confirmSharing"] = json!(true);
    // Fail at COMMIT, after both stores have written their changes.
    let principal = auth.service().verify(owner.token).await.unwrap();
    let groups = group_ids(&auth, &principal).await;
    let recipient = auth.service().verify(member.token).await.unwrap();
    let shared_groups = group_ids(&auth, &recipient).await;
    sqlx::raw_sql(
        "CREATE FUNCTION refuse_publication() RETURNS trigger LANGUAGE plpgsql AS $$
         BEGIN RAISE EXCEPTION 'fixture refused publication'; END $$;
         CREATE CONSTRAINT TRIGGER refuse_publication AFTER UPDATE ON sealed_spaces
         DEFERRABLE INITIALLY DEFERRED FOR EACH ROW
         WHEN (NEW.kind = 'project' AND OLD.goal_id IS DISTINCT FROM NEW.goal_id)
         EXECUTE FUNCTION refuse_publication();",
    )
    .execute(&pool)
    .await
    .unwrap();
    let failed = rpc(
        &app,
        Some(&token),
        MCP,
        message(
            "tools/call",
            json!({"name":"update_project", "arguments":move_project}),
        ),
        &[],
    )
    .await;
    assert_eq!(failed.body["error"]["code"], -32000, "{}", failed.body);
    assert_eq!(
        member.get(&private_path).await.status,
        StatusCode::NOT_FOUND
    );
    assert_eq!(group_ids(&auth, &principal).await, groups);
    assert_eq!(group_ids(&auth, &recipient).await, shared_groups);
    let unchanged = call(&app, &token, "get_project", json!({"projectId":private}))
        .await
        .unwrap();
    assert_eq!(unchanged["goalId"], Value::Null);
    assert_eq!(unchanged["revision"], 1);
    sqlx::query("DROP TRIGGER refuse_publication ON sealed_spaces")
        .execute(&pool)
        .await
        .unwrap();
    // Pause after the provider writes and before the application writes.
    let mut lock = pool.begin().await.unwrap();
    sqlx::query("SELECT owner_id FROM sealed_accounts WHERE owner_id=$1 FOR UPDATE")
        .bind(principal.user_id.as_uuid())
        .fetch_one(&mut *lock)
        .await
        .unwrap();
    let moved = call(&app, &token, "update_project", move_project);
    tokio::pin!(moved);
    tokio::select! {
        () = authorization::blocked(&mut lock) => {}
        _ = &mut moved => panic!("move finished before locking the application account"),
    }
    assert_eq!(group_ids(&auth, &principal).await, groups);
    assert_eq!(group_ids(&auth, &recipient).await, shared_groups);
    lock.commit().await.unwrap();
    let moved = moved.await.unwrap();
    assert_eq!(moved["goalId"], goal);
    assert_eq!(group_ids(&auth, &principal).await, groups);
    assert!(group_ids(&auth, &recipient).await.contains(&private.into()));
    // No sync by the owner between the hosted move and the recipient opening it.
    let shared = member.get(&private_path).await;
    assert_eq!(shared.status, StatusCode::OK);
    assert_eq!(data(&shared.body, "title"), "Private project");
    assert_eq!(member.get(&source_path).await.status, StatusCode::NOT_FOUND);
    assert_eq!(member.get(&to).await.status, StatusCode::NOT_FOUND);
    let mut move_task = move_task;
    move_task["confirmSharing"] = json!(true);
    let moved = call(&app, &token, "move_task", move_task).await.unwrap();
    assert_eq!(moved["projectId"], target);
    let visible = member.get(&to).await;
    assert_eq!(visible.status, StatusCode::OK);
    assert_eq!(data(&visible.body, "id"), task_id);
    assert_eq!(data(&visible.body, "projectId"), target);
    assert_eq!(member.get(&source_path).await.status, StatusCode::NOT_FOUND);
    assert_eq!(member.get(&from).await.status, StatusCode::NOT_FOUND);
    assert_eq!(owner.get(&source_path).await.status, StatusCode::OK);
    assert_eq!(owner.get(&from).await.status, StatusCode::NOT_FOUND);
    assert_eq!(owner.get(&to).await.status, StatusCode::OK);

    let comment = member
        .write(
            "POST",
            &format!("{to}/comments"),
            None,
            json!({"body":"Ready for review"}),
        )
        .await;
    assert_eq!(comment.status, StatusCode::CREATED);
    let comments = call(&app, &token, "list_comments", json!({"taskId":task_id}))
        .await
        .unwrap();
    assert_eq!(comments["items"][0]["authorIsOwner"], false);
    assert_eq!(
        comments["items"][0]["authorName"],
        collaborator["data"]["user"]["displayName"]
    );
    let edited = call(
        &app,
        &token,
        "update_task",
        json!({
            "taskId":task_id,"revision":moved["revision"],"title":"Ready"
        }),
    )
    .await
    .unwrap();
    assert_eq!(edited["title"], "Ready");
}
