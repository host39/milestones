#[path = "providers/chat.rs"]
pub mod chat;

use axum::Router;
use axum::body::Body;
use axum::http::StatusCode;
use milestones_api::AppConfig;
use milestones_database::Env;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::resources::Client;
use crate::{config, request, send, unauthorized};

pub const SECRET: &str = "disposable-test-provider-secret";
pub const MODEL: &str = "private-model-v1";
const CHAT: &str = "/api/v1/ai/chat";
const SETTINGS: &str = "/api/v1/ai/provider";

pub fn configured(base: Option<&str>) -> AppConfig {
    let contents = if let Some(base) = base {
        json!({"provider":"openai-compatible","model":MODEL,"endpoint":base})
    } else {
        json!({"provider":"openai","model":MODEL,"apiKey":SECRET})
    };
    let file = std::env::temp_dir().join(format!("milestones-ai-{}.json", Uuid::now_v7()));
    std::fs::write(&file, contents.to_string()).unwrap();
    let config = AppConfig::parse(&Env::from([
        ("ENVIRONMENT", "local"),
        ("DB_HOST", "127.0.0.1"),
        ("DB_PORT", "1"),
        ("DB_NAME", "test"),
        ("DB_USER", "postgres"),
        ("DB_PASSWORD", "test"),
        ("AI_PROVIDER_CONFIG_FILE", file.to_str().unwrap()),
    ]));
    std::fs::remove_file(file).unwrap();
    config.unwrap()
}

pub async fn anonymous(router: &Router, openapi: &Value) {
    let schemas = &openapi["components"]["schemas"];
    assert!(schemas["ProviderDto"]["properties"].get("apiKey").is_none());
    for (method, path) in [
        ("GET", SETTINGS),
        ("POST", CHAT),
        ("POST", "/api/v1/ai/context/chat"),
    ] {
        let verb = method.to_ascii_lowercase();
        assert_eq!(
            openapi["paths"][path][verb]["security"],
            json!([{"bearerAuth":[]}]),
            "missing server authentication for {method} {path}"
        );
        let req = request(method, path).body(Body::empty()).unwrap();
        unauthorized(&send(router, req).await);
    }

    // The device owns history and privacy. The old server-side context routes are gone.
    for (method, path) in [
        ("GET", "/api/v1/ai/history"),
        ("POST", "/api/v1/ai/history"),
        ("POST", "/api/v1/ai/history/clear"),
        ("GET", "/api/v1/ai/projects/{projectId}/privacy"),
        ("PUT", "/api/v1/ai/projects/{projectId}/privacy"),
        ("POST", "/api/v1/ai/projects/{projectId}/chat"),
        ("POST", "/api/v1/ai/goals/{goalId}/chat"),
        (
            "POST",
            "/api/v1/ai/projects/{projectId}/tasks/{taskId}/chat",
        ),
        (
            "POST",
            "/api/v1/ai/projects/{projectId}/tasks/{taskId}/subtasks/{subtaskId}/chat",
        ),
        (
            "POST",
            "/api/v1/ai/projects/{projectId}/views/{viewId}/chat",
        ),
    ] {
        assert!(
            openapi["paths"].get(path).is_none(),
            "server documents {path}"
        );
        let url = assistant_path(path);
        let req = request(method, &url).body(Body::empty()).unwrap();
        assert_eq!(
            send(router, req).await.status,
            StatusCode::NOT_FOUND,
            "{method} {path}"
        );
    }
    assert!(
        openapi["paths"]
            .get("/api/v1/ai/providers/{provider}")
            .is_none()
    );
}

pub async fn anonymous_device(router: &Router, openapi: &Value) {
    for (method, path) in [
        ("GET", "/api/v1/ai/history"),
        ("POST", "/api/v1/ai/history"),
        ("POST", "/api/v1/ai/history/clear"),
        ("GET", "/api/v1/ai/projects/{projectId}/privacy"),
        ("PUT", "/api/v1/ai/projects/{projectId}/privacy"),
    ] {
        let verb = method.to_ascii_lowercase();
        assert_eq!(
            openapi["paths"][path][verb]["security"],
            json!([{"bearerAuth":[]}]),
            "missing device authentication for {method} {path}"
        );
        let url = assistant_path(path);
        let req = request(method, &url).body(Body::empty()).unwrap();
        unauthorized(&send(router, req).await);
    }
}

fn assistant_path(template: &str) -> String {
    ["projectId", "goalId", "taskId", "subtaskId", "viewId"]
        .into_iter()
        .fold(template.to_owned(), |path, id| {
            path.replace(&format!("{{{id}}}"), &Uuid::now_v7().to_string())
        })
}

pub async fn disabled(router: &Router, token: &str) {
    let client = Client { router, token };
    let metadata = client.get(SETTINGS).await;
    assert_eq!(metadata.status, StatusCode::OK);
    assert_eq!(metadata.body, json!({"data":null}));
    let reply = client.write("POST", CHAT, None, json!({
        "model":MODEL,"destination":"https://api.openai.com/v1","sendPrompt":true,"prompt":SECRET
    })).await;
    assert_eq!(reply.status, StatusCode::NOT_FOUND);
    assert!(!reply.body.to_string().contains(SECRET));
    chat::invalid(&client).await;
}

#[test]
fn file_provider_is_opt_in() {
    assert!(config().provider.is_none());
    assert!(configured(None).provider.is_some());
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL database"]
async fn saved_assistant_replies_are_private_bounded_and_clearable(
    pool: milestones_database::DbPool,
) {
    let (router, member, admin) = crate::resources::sessions(pool).await;
    let owner = Client {
        router: &router,
        token: crate::data(&member, "token"),
    };
    let other = Client {
        router: &router,
        token: crate::data(&admin, "token"),
    };
    let history = "/api/v1/ai/history";
    let save = |index: u8| {
        json!({
            "id": format!("1277b13d-e260-48db-9d4f-{index:012x}"),
            "prompt": format!("Question {index}"),
            "reply": format!("Saved reply {index}")
        })
    };
    let too_large = json!({
        "id": "1277b13d-e260-48db-9d4f-999999999999",
        "prompt": "Question",
        "reply": "é".repeat(8001)
    });
    assert_eq!(
        owner.write("POST", history, None, too_large).await.status,
        StatusCode::BAD_REQUEST
    );
    for index in 0..21 {
        assert_eq!(
            owner.write("POST", history, None, save(index)).await.status,
            StatusCode::NO_CONTENT
        );
    }
    let mut repeated = save(20);
    repeated["reply"] = json!("A retry cannot change the saved reply");
    assert_eq!(
        owner.write("POST", history, None, repeated).await.status,
        StatusCode::NO_CONTENT
    );
    let mine = owner.get(history).await.body;
    let items = mine["data"].as_array().unwrap();
    assert_eq!(items.len(), 20);
    assert_eq!(items[0]["reply"], "Saved reply 20");
    assert_eq!(items[19]["reply"], "Saved reply 1");
    assert_eq!(other.get(history).await.body, json!({"data":[]}));
    assert_eq!(
        other.write("POST", history, None, save(20)).await.status,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        owner
            .write("POST", "/api/v1/ai/history/clear", None, json!({}))
            .await
            .status,
        StatusCode::NO_CONTENT
    );
    assert_eq!(owner.get(history).await.body, json!({"data":[]}));
    assert_eq!(
        other.get(history).await.body["data"][0]["reply"],
        "Saved reply 20"
    );
}
