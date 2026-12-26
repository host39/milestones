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
        ("get", SETTINGS),
        ("post", CHAT),
        ("post", "/api/v1/ai/context/chat"),
        ("get", "/api/v1/ai/history"),
        ("post", "/api/v1/ai/history"),
        ("post", "/api/v1/ai/history/clear"),
    ] {
        assert_eq!(
            openapi["paths"][path][method]["security"],
            json!([{"bearerAuth":[]}])
        );
        let req = request(&method.to_uppercase(), path)
            .body(Body::empty())
            .unwrap();
        unauthorized(&send(router, req).await);
    }
    for (resource, param) in [("projects", "projectId"), ("goals", "goalId")] {
        let template = format!("/api/v1/ai/{resource}/{{{param}}}/chat");
        let chat = &openapi["paths"][template]["post"];
        assert_eq!(chat["security"], json!([{"bearerAuth":[]}]));
        let path = format!("/api/v1/ai/{resource}/{}/chat", Uuid::now_v7());
        unauthorized(&send(router, request("POST", &path).body(Body::empty()).unwrap()).await);
    }
    let task_path = "/api/v1/ai/projects/{projectId}/tasks/{taskId}";
    let task_url = format!(
        "/api/v1/ai/projects/{}/tasks/{}",
        Uuid::now_v7(),
        Uuid::now_v7()
    );
    let view_path = "/api/v1/ai/projects/{projectId}/views/{viewId}";
    let view_url = format!(
        "/api/v1/ai/projects/{}/views/{}",
        Uuid::now_v7(),
        Uuid::now_v7()
    );
    let subtask_path = format!("{task_path}/subtasks/{{subtaskId}}");
    let subtask_url = format!("{task_url}/subtasks/{}", Uuid::now_v7());
    for (path, url) in [
        (task_path, task_url.as_str()),
        (view_path, view_url.as_str()),
        (subtask_path.as_str(), subtask_url.as_str()),
    ] {
        let chat = &openapi["paths"][format!("{path}/chat")]["post"];
        assert_eq!(chat["security"], json!([{"bearerAuth":[]}]));
        let request = request("POST", &format!("{url}/chat"));
        unauthorized(&send(router, request.body(Body::empty()).unwrap()).await);
    }
    let template = "/api/v1/ai/projects/{projectId}/privacy";
    let privacy = format!("/api/v1/ai/projects/{}/privacy", Uuid::now_v7());
    for (method, docs) in [("GET", "get"), ("PUT", "put")] {
        assert_eq!(
            openapi["paths"][template][docs]["security"],
            json!([{"bearerAuth":[]}])
        );
        unauthorized(
            &send(
                router,
                request(method, &privacy).body(Body::empty()).unwrap(),
            )
            .await,
        );
    }
    assert!(
        openapi["paths"]
            .get("/api/v1/ai/providers/{provider}")
            .is_none()
    );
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
    use crate::resources::raw_sessions_with_config;

    let (router, member, admin) = raw_sessions_with_config(pool, None, configured(None)).await;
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
