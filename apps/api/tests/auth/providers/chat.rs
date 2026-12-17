use std::convert::Infallible;
use std::time::Duration;

use axum::body::{Body, Bytes};
use axum::http::StatusCode;
use axum::http::header::{AUTHORIZATION, CACHE_CONTROL, CONTENT_TYPE, ORIGIN};
use futures_util::stream;
use http_body_util::BodyExt;
use milestones_api::AppConfig;
use milestones_database::DbPool;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::time::timeout;
use tower::ServiceExt;

use crate::providers::{CHAT, LOCAL, MODEL, SECRET, configured};
use crate::resources::{Client, sessions_with_config};
use crate::{data, request, send, unauthorized};

const OK: &str = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream; charset=utf-8\r\nConnection: close\r\n\r\n";
const FIRST: &str = "data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"one\"}}]}\n\n";
const END: &str = "data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"two\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n";

fn consent(base: &str) -> Value {
    json!({"prompt":SECRET,"sendPrompt":true,"model":MODEL,"destination":base})
}

pub(super) async fn invalid(client: &Client<'_>) {
    let input = consent("https://example.com/v1");
    for (key, value) in [
        ("sendPrompt", json!(false)),
        ("destination", json!("https://example.com/v1/")),
        ("prompt", json!("  ")),
        ("prompt", json!("a\u{0}b")),
        ("prompt", json!("a".repeat(4097))),
        ("projectId", json!("private")),
        ("tools", json!([])),
        ("apiKey", json!(SECRET)),
    ] {
        let mut body = input.clone();
        body[key] = value;
        let reply = client.write("POST", CHAT, None, body).await;
        assert_eq!(reply.status, StatusCode::BAD_REQUEST);
        assert!(!reply.body.to_string().contains(SECRET));
    }
    let mut large = input.clone();
    large["prompt"] = json!("x".repeat(8192));
    assert_eq!(
        client.write("POST", CHAT, None, large).await.status,
        StatusCode::PAYLOAD_TOO_LARGE
    );
    let url = "/api/v1/ai/providers/anthropic/chat";
    assert_eq!(
        client.write("POST", url, None, input).await.status,
        StatusCode::BAD_REQUEST
    );
}

async fn turn(client: &Client<'_>, base: &str, listener: &TcpListener) -> (Body, TcpStream) {
    let req = request("POST", CHAT)
        .header(AUTHORIZATION, format!("Bearer {}", client.token))
        .header(CONTENT_TYPE, "application/json")
        .header(ORIGIN, "http://localhost:4000")
        .body(Body::from(consent(base).to_string()))
        .unwrap();
    let response = client.router.clone().oneshot(req).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()[CONTENT_TYPE], "text/event-stream");
    assert_eq!(response.headers()[CACHE_CONTROL], "private, no-store");
    let mut io = BufReader::new(listener.accept().await.unwrap().0);
    let mut headers = String::new();
    while !headers.ends_with("\r\n\r\n") {
        assert!(io.read_line(&mut headers).await.unwrap() > 0);
    }
    assert!(headers.starts_with("POST /v1/chat/completions HTTP/1.1\r\n"));
    assert!(!headers.to_lowercase().contains("authorization"));
    assert!(!headers.contains(client.token));
    let len: usize = headers
        .lines()
        .find_map(|line| line.strip_prefix("content-length: "))
        .unwrap()
        .parse()
        .unwrap();
    let mut bytes = vec![0; len];
    io.read_exact(&mut bytes).await.unwrap();
    assert_eq!(
        serde_json::from_slice::<Value>(&bytes).unwrap(),
        json!({"model":MODEL,"messages":[{"role":"user","content":SECRET}],"stream":true,"max_tokens":1024})
    );
    (response.into_body(), io.into_inner())
}

async fn first(body: &mut Body, io: &mut TcpStream) {
    io.write_all(format!("{OK}{FIRST}").as_bytes())
        .await
        .unwrap();
    let frame = body.frame().await.unwrap().unwrap().into_data().unwrap();
    assert_eq!(&frame[..], b"event: text\ndata: {\"text\":\"one\"}\n\n");
}

async fn streaming(owner: &Client<'_>, base: &str, listener: &TcpListener) {
    let (mut body, mut io) = turn(owner, base, listener).await;
    first(&mut body, &mut io).await;
    // No second frame or EOF until the first event has arrived.
    io.write_all(END.as_bytes()).await.unwrap();
    let tail = body.collect().await.unwrap().to_bytes();
    assert_eq!(
        &tail[..],
        b"event: text\ndata: {\"text\":\"two\"}\n\nevent: done\ndata: {}\n\n"
    );
    // More cancellations than there are provider slots. Verify each socket
    // closes without waiting for a first frame, another frame or the deadline.
    for index in 0..9 {
        let (mut body, mut io) = turn(owner, base, listener).await;
        if index % 2 == 0 {
            first(&mut body, &mut io).await;
        }
        drop(body);
        assert_eq!(io.read(&mut [0]).await.unwrap(), 0);
    }
}

async fn failures(owner: &Client<'_>, base: &str, listener: &TcpListener) {
    for reply in [
        format!("{OK}data: {SECRET}\n\n"),
        format!("{OK}{FIRST}"),
        format!(
            "HTTP/1.1 307 Temporary Redirect\r\nLocation: {base}/other\r\nContent-Length: 0\r\n\r\n"
        ),
    ] {
        let (body, mut io) = turn(owner, base, listener).await;
        io.write_all(reply.as_bytes()).await.unwrap();
        io.shutdown().await.unwrap();
        let bytes = body.collect().await.unwrap().to_bytes();
        let result = std::str::from_utf8(&bytes).unwrap();
        assert!(result.ends_with("event: error\ndata: {\"code\":\"PROVIDER_STREAM_FAILED\"}\n\n"));
        assert!(!result.contains(SECRET));
        assert!(!result.contains("event: done"));
    }
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn isolated_prompt_streams_and_cancels_without_replay(pool: DbPool) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}/v1", listener.local_addr().unwrap());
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
    let save = |key: Option<&str>| json!({"model":MODEL,"apiKey":key,"baseUrl":base});
    assert_eq!(
        owner
            .write("PUT", LOCAL, None, save(Some(SECRET)))
            .await
            .status,
        StatusCode::OK
    );
    assert_eq!(
        owner.write("POST", CHAT, None, consent(&base)).await.status,
        StatusCode::FORBIDDEN
    );
    assert_eq!(
        owner.write("PUT", LOCAL, None, save(None)).await.status,
        StatusCode::OK
    );
    assert_eq!(
        other.write("POST", CHAT, None, consent(&base)).await.status,
        StatusCode::NOT_FOUND
    );
    for (field, value) in [
        ("destination", format!("{base}/other")),
        ("model", "old".into()),
    ] {
        let mut input = consent(&base);
        input[field] = json!(value);
        assert_eq!(
            owner.write("POST", CHAT, None, input).await.status,
            StatusCode::CONFLICT
        );
    }
    timeout(Duration::from_secs(10), async {
        streaming(&owner, &base, &listener).await;
        failures(&owner, &base, &listener).await;
    })
    .await
    .unwrap();
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn logout_during_prompt_upload_prevents_provider_connection(pool: DbPool) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}/v1", listener.local_addr().unwrap());
    let config = AppConfig {
        provider_endpoints: base.parse().unwrap(),
        ..configured()
    };
    let (router, user, _) = sessions_with_config(pool, None, config).await;
    let owner = Client {
        router: &router,
        token: data(&user, "token"),
    };
    let save = json!({"model":MODEL,"apiKey":null,"baseUrl":base});
    assert_eq!(
        owner.write("PUT", LOCAL, None, save).await.status,
        StatusCode::OK
    );

    // The authenticated handler must poll the body before it can see consent.
    // Hold the only chunk until the real logout request has committed.
    let auth = format!("Bearer {}", owner.token);
    let logout = request("POST", "/api/auth/logout")
        .header(AUTHORIZATION, auth.as_str())
        .body(Body::empty())
        .unwrap();
    let app = router.clone();
    let body = Body::from_stream(stream::once(async move {
        assert_eq!(send(&app, logout).await.status, StatusCode::NO_CONTENT);
        Ok::<_, Infallible>(Bytes::from(consent(&base).to_string()))
    }));
    let chat = request("POST", CHAT)
        .header(AUTHORIZATION, auth)
        .header(CONTENT_TYPE, "application/json")
        .header(ORIGIN, "http://localhost:4000")
        .body(body)
        .unwrap();
    tokio::select! {
        biased;
        _ = listener.accept() => panic!("revoked prompt reached provider"),
        reply = timeout(Duration::from_secs(5), send(&router, chat)) => unauthorized(&reply.unwrap()),
    }
    unauthorized(&owner.get("/api/v1/ai/providers").await);
}
