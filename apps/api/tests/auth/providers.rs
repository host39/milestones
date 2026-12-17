#[path = "providers/chat.rs"]
mod chat;

use axum::Router;
use axum::body::Body;
use axum::http::StatusCode;
use axum::http::header::{AUTHORIZATION, CACHE_CONTROL};
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use milestones_api::AppConfig;
use milestones_database::DbPool;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;
use uuid::Uuid;

use crate::resources::{Client, sessions, sessions_with_config};
use crate::{config, data, request, send, unauthorized};

pub const SERVER_KEY: &str = "0123456789abcdeffedcba98765432100123456789abcdeffedcba9876543210";
pub const SECRET: &str = "disposable-test-provider-secret";
pub const MODEL: &str = "private-model-v1";
const CHAT: &str = "/api/v1/ai/providers/openai-compatible/chat";
const PROBE: &str = "/api/v1/ai/providers/openai-compatible/test";
const LIST: &str = "/api/v1/ai/providers";
const OPENAI: &str = "/api/v1/ai/providers/openai";
const LOCAL: &str = "/api/v1/ai/providers/openai-compatible";

pub fn configured() -> AppConfig {
    AppConfig {
        provider_key: Some(SERVER_KEY.parse().unwrap()),
        ..config()
    }
}

pub async fn anonymous(router: &Router, openapi: &Value) {
    let schemas = &openapi["components"]["schemas"];
    assert_eq!(
        schemas["PutProviderRequest"]["properties"]["apiKey"]["writeOnly"],
        true
    );
    assert!(schemas["ProviderDto"]["properties"].get("apiKey").is_none());
    for (method, path) in [
        ("get", LIST),
        ("put", OPENAI),
        ("delete", OPENAI),
        ("post", PROBE),
        ("post", CHAT),
    ] {
        let template = if path == CHAT {
            "/api/v1/ai/providers/{provider}/chat"
        } else if path == PROBE {
            "/api/v1/ai/providers/{provider}/test"
        } else if path == LIST {
            LIST
        } else {
            "/api/v1/ai/providers/{provider}"
        };
        assert_eq!(
            openapi["paths"][template][method]["security"],
            json!([{"bearerAuth":[]}])
        );
        let req = request(&method.to_uppercase(), path)
            .body(Body::empty())
            .unwrap();
        let reply = send(router, req).await;
        unauthorized(&reply);
        assert_eq!(reply.headers[CACHE_CONTROL], "private, no-store");
    }
}

fn settings() -> Value {
    json!({"model":MODEL, "apiKey":SECRET})
}

pub async fn denied_key(router: &Router, token: &str) {
    let client = Client { router, token };
    chat::invalid(&client).await;
    let denied = client.write("PUT", OPENAI, None, settings()).await;
    assert_eq!(denied.status, StatusCode::SERVICE_UNAVAILABLE);
    assert!(!denied.body.to_string().contains(SECRET));
}

pub async fn store(owner: &Client<'_>) {
    let reply = owner.write("PUT", OPENAI, None, settings()).await;
    assert_eq!(reply.status, StatusCode::OK);
    assert_eq!(reply.headers[CACHE_CONTROL], "private, no-store");
    assert_eq!(
        reply.body,
        json!({"data":{"provider":"openai","model":MODEL,"baseUrl":null,"hasApiKey":true}})
    );
}

async fn encrypted(pool: &DbPool, owner: Uuid) -> Vec<u8> {
    let stored: Vec<u8> = sqlx::query_scalar(
        "SELECT sealed_key FROM ai_providers WHERE owner_id=$1 AND provider='openai'",
    )
    .bind(owner)
    .fetch_one(pool)
    .await
    .unwrap();
    assert_eq!(stored[0], 1);
    assert!(!stored.windows(SECRET.len()).any(|w| w == SECRET.as_bytes()));
    let cipher = XChaCha20Poly1305::new_from_slice(&hex::decode(SERVER_KEY).unwrap()).unwrap();
    let nonce = XNonce::try_from(&stored[1..25]).unwrap();
    let decrypt = |actor, provider| {
        let aad = format!("milestones.ai.v1\0{actor}\0{provider}\0{MODEL}\0");
        cipher.decrypt(
            &nonce,
            Payload {
                msg: &stored[25..],
                aad: aad.as_bytes(),
            },
        )
    };
    assert_eq!(decrypt(owner, "openai").unwrap(), SECRET.as_bytes());
    assert!(decrypt(Uuid::now_v7(), "openai").is_err());
    assert!(decrypt(owner, "anthropic").is_err());
    stored
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn providers_are_private_and_replace_credentials_atomically(pool: DbPool) {
    let (router, user, admin) = sessions_with_config(pool.clone(), None, configured()).await;
    let owner = Client {
        router: &router,
        token: data(&user, "token"),
    };
    let other = Client {
        router: &router,
        token: data(&admin, "token"),
    };
    let id = Uuid::parse_str(user["data"]["user"]["id"].as_str().unwrap()).unwrap();
    store(&owner).await;
    let first = encrypted(&pool, id).await;
    store(&owner).await;
    assert_ne!(first, encrypted(&pool, id).await);
    let before = owner.get(LIST).await.body;
    assert_eq!(
        before,
        json!({"items":[{"provider":"openai","model":MODEL,"baseUrl":null,"hasApiKey":true}],"total":1})
    );
    assert_eq!(other.get(LIST).await.body, json!({"items":[],"total":0}));
    store(&other).await;
    let second = other
        .write("PUT", "/api/v1/ai/providers/anthropic", None, settings())
        .await;
    assert_eq!(second.body["data"]["provider"], "anthropic");
    assert_eq!(other.get(LIST).await.body["total"], 2);
    assert_eq!(
        other
            .write("DELETE", OPENAI, None, Value::Null)
            .await
            .status,
        StatusCode::NO_CONTENT
    );
    for invalid in [
        json!({"model":MODEL}),
        json!({"model":MODEL,"apiKey":SECRET,"ownerId":id.to_string()}),
        json!({"model":MODEL,"apiKey":SECRET,"baseUrl":"https://example.invalid"}),
        json!({"model":MODEL,"apiKey":format!("{SECRET}\n")}),
        json!({"model":"bad name","apiKey":SECRET}),
    ] {
        let reply = owner.write("PUT", OPENAI, None, invalid).await;
        assert_eq!(reply.status, StatusCode::BAD_REQUEST);
        assert!(!reply.body.to_string().contains(SECRET));
    }
    assert_eq!(owner.get(LIST).await.body, before);
    assert_eq!(
        owner
            .get("/api/v1/ai/providers?apiKey=invalid")
            .await
            .status,
        StatusCode::BAD_REQUEST
    );
    let cleared = owner
        .write(
            "PUT",
            OPENAI,
            None,
            json!({"model":"updated","apiKey":null}),
        )
        .await;
    assert_eq!(cleared.body["data"]["hasApiKey"], false);
    assert_eq!(cleared.body["data"]["model"], "updated");
    let removed: bool =
        sqlx::query_scalar("SELECT sealed_key IS NULL FROM ai_providers WHERE owner_id=$1")
            .bind(id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert!(removed);
    assert_eq!(
        owner
            .write("DELETE", OPENAI, None, Value::Null)
            .await
            .status,
        StatusCode::NO_CONTENT
    );
    assert_eq!(owner.get(LIST).await.body["total"], 0);
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn without_server_key_only_explicit_keyless_settings_are_accepted(pool: DbPool) {
    let (router, user, _) = sessions(pool).await;
    let owner = Client {
        router: &router,
        token: data(&user, "token"),
    };
    denied_key(&router, owner.token).await;
    assert_eq!(owner.get(LIST).await.body["total"], 0);
    let value =
        json!({"model":" org/model:7b ", "baseUrl":"http://LOCALHOST:8000/v1/","apiKey":null});
    let local = owner.write("PUT", LOCAL, None, value).await;
    assert_eq!(
        local.body,
        json!({"data":{"model":"org/model:7b","baseUrl":"http://localhost:8000/v1","provider":"openai-compatible","hasApiKey":false}})
    );
    for url in [
        "https://name:password@localhost",
        "http://localhost?key=abc",
        "file:///server",
        "http://localhost/#fragment",
        "missing-scheme",
    ] {
        let value = json!({"model":MODEL,"baseUrl":url,"apiKey":null});
        assert_eq!(
            owner.write("PUT", LOCAL, None, value).await.status,
            StatusCode::BAD_REQUEST
        );
    }
}

async fn probe(client: &Client<'_>) -> crate::Reply {
    let req = request("POST", PROBE)
        .header(AUTHORIZATION, format!("Bearer {}", client.token))
        .body(Body::empty())
        .unwrap();
    send(client.router, req).await
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn probe_only_reads_the_callers_saved_allowlisted_model(pool: DbPool) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let host = listener.local_addr().unwrap();
    let base = format!("http://{host}/v1");
    let config = AppConfig {
        provider_endpoints: base.parse().unwrap(),
        ..configured()
    };
    let (router, user, admin) = sessions_with_config(pool, None, config).await;
    let owner = Client {
        router: &router,
        token: data(&user, "token"),
    };
    let other = Client {
        router: &router,
        token: data(&admin, "token"),
    };
    let save = |url: &str, key: Option<&str>| json!({"model":MODEL, "apiKey":key, "baseUrl":url});
    owner
        .write("PUT", LOCAL, None, save(&format!("{base}/other"), None))
        .await;
    assert_eq!(probe(&owner).await.status, StatusCode::FORBIDDEN);
    owner
        .write("PUT", LOCAL, None, save(&base, Some(SECRET)))
        .await;
    assert_eq!(probe(&owner).await.status, StatusCode::FORBIDDEN);
    owner.write("PUT", LOCAL, None, save(&base, None)).await;
    assert_eq!(probe(&other).await.status, StatusCode::NOT_FOUND);
    assert_eq!(
        owner.write("POST", PROBE, None, settings()).await.status,
        StatusCode::BAD_REQUEST
    );

    let serve = async {
        for (status, body) in [
            ("200 OK", json!({"data":[{"id":MODEL}]})),
            ("401 Unauthorized", json!({"message": SECRET})),
        ] {
            let (stream, _) = listener.accept().await.unwrap();
            let mut io = BufReader::new(stream);
            let mut headers = String::new();
            while !headers.ends_with("\r\n\r\n") {
                assert!(io.read_line(&mut headers).await.unwrap() > 0);
            }
            assert!(headers.starts_with("GET /v1/models HTTP/1.1\r\n"));
            assert!(headers.contains(&format!("host: {host}\r\n")));
            assert!(!headers.contains(SECRET));
            assert!(!headers.to_lowercase().contains("authorization"));
            let reply = format!(
                "HTTP/1.1 {status}\r\nContent-Length: {}\r\n\r\n{body}",
                body.to_string().len()
            );
            io.write_all(reply.as_bytes()).await.unwrap();
        }
    };
    let check = async {
        let ok = probe(&owner).await;
        assert_eq!(ok.status, StatusCode::NO_CONTENT);
        assert_eq!(ok.headers[CACHE_CONTROL], "private, no-store");
        let bad = probe(&owner).await;
        assert_eq!(bad.status, StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(bad.body["code"], "PROVIDER_KEY_REJECTED");
        assert!(!bad.body.to_string().contains(SECRET));
    };
    tokio::time::timeout(std::time::Duration::from_secs(12), async {
        tokio::join!(serve, check);
    })
    .await
    .unwrap();
}
