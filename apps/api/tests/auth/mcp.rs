use axum::Router;
use axum::body::Body;
use axum::http::StatusCode;
use axum::http::header::{ACCEPT, AUTHORIZATION, CACHE_CONTROL, CONTENT_TYPE};
use http_body_util::{BodyExt, Full};
use hyper::body::Bytes;
use milestones_database::{DbPool, operations::migrate};
use rsauth::opaque::generate_setup;
use rsauth::ports::{RandomTokens, TokenIssuer};
use rsauth::{AuthConfig, EncryptionConfig, RsAuth, Signups};
use serde_json::{Value, json};
use tokio::net::TcpListener;
use uuid::Uuid;

use crate::resources::Client;
use crate::{Reply, app_with_storage, config, data, read, register, request, send, unauthorized};

const MCP: &str = "/mcp";
const VERSION: &str = "2025-11-25";
const ACCEPT_TYPES: &str = "application/json, text/event-stream";

async fn rpc(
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

fn message(method: &str, params: Value) -> Value {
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

async fn token(client: &Client<'_>, scope: &str) -> (String, String) {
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
    assert_eq!(tools.len(), 6);
    assert!(!tools.iter().any(|tool| tool["name"] == "get_goal"));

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
    assert_eq!(result["title"], "Allowlisted");
    server.abort();
    streaming.abort();
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn remote_mcp_requires_read_tokens_and_owned_allowlisted_projects(pool: DbPool) {
    let setup = RandomTokens.issue().0;
    let encryption_key = RandomTokens.issue().0;
    let auth_config = AuthConfig::builder()
        .setup_token(setup.expose())
        .opaque_setup(generate_setup())
        .encryption(EncryptionConfig::new(encryption_key.expose()).unwrap())
        .registration(Signups::Open)
        .access_tokens(true)
        .build()
        .unwrap();
    migrate::run(&pool).await.unwrap();
    let auth = RsAuth::builder()
        .pool(pool.clone())
        .config(auth_config)
        .build()
        .await
        .unwrap();
    let unconfigured = app_with_storage(pool.clone(), &auth, None, config());
    let root = register(&unconfigured, "root", Some(setup.expose())).await;
    let user = register(&unconfigured, "gardener", None).await;
    let session = data(&root, "token");
    let root = Client {
        router: &unconfigured,
        token: session,
    };
    let user = Client {
        router: &unconfigured,
        token: data(&user, "token"),
    };
    let allowlisted = project(&root, "Allowlisted").await;
    let outside = project(&root, "Outside allowlist").await;
    let foreign = project(&user, "Foreign project").await;
    let (read_token, token_id) = token(&root, "read").await;
    let (write_token, _) = token(&root, "write").await;

    assert_eq!(
        rpc(&unconfigured, Some(&read_token), MCP, hello(VERSION), &[])
            .await
            .status,
        StatusCode::NOT_FOUND
    );
    let mut configuration = config();
    configuration.mcp_projects = vec![allowlisted, foreign];
    configuration.web_origin = Some("https://browser.example.org".parse().unwrap());
    let app = app_with_storage(pool, &auth, None, configuration);
    unauthorized(&rpc(&app, None, MCP, hello(VERSION), &[]).await);
    unauthorized(&rpc(&app, Some(session), MCP, hello(VERSION), &[]).await);
    assert_eq!(
        rpc(&app, Some(&write_token), MCP, hello(VERSION), &[])
            .await
            .status,
        StatusCode::FORBIDDEN
    );
    unauthorized(&read(&app, "/api/auth/me", Some(&read_token)).await);
    let browser = [
        ("Origin", "https://browser.example.org"),
        ("X-Milestones-CSRF", "1"),
    ];
    assert_eq!(
        rpc(
            &app,
            Some(&read_token),
            "/web/mcp",
            hello(VERSION),
            &browser
        )
        .await
        .status,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        rpc(&app, Some(&read_token), MCP, hello(VERSION), &browser)
            .await
            .status,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        rpc(
            &app,
            Some(&read_token),
            MCP,
            hello(VERSION),
            &[("MCP-Protocol-Version", "2010-01-01")]
        )
        .await
        .status,
        StatusCode::BAD_REQUEST
    );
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

    tools_over_http(app.clone(), &read_token, allowlisted).await;
    for (name, args) in [
        ("get_project", json!({"projectId":outside})),
        ("get_project", json!({"projectId":foreign})),
        ("get_goal", json!({"goalId":allowlisted})),
        ("list_tasks", json!({"projectId":allowlisted, "limit":51})),
        ("delete_task", json!({"projectId":allowlisted})),
    ] {
        let reply = rpc(
            &app,
            Some(&read_token),
            MCP,
            message("tools/call", json!({"name":name, "arguments":args})),
            &[],
        )
        .await;
        assert_eq!(reply.status, StatusCode::OK);
        assert_eq!(reply.body["result"]["isError"], true, "{name}");
        let content = reply.body["result"]["content"][0]["text"].as_str().unwrap();
        assert!(!content.contains("Outside allowlist") && !content.contains("Foreign project"));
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
    unauthorized(&rpc(&app, Some(&read_token), MCP, hello(VERSION), &[]).await);
}
