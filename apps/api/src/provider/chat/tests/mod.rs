use super::*;

use axum::body::to_bytes;
use serde_json::Value;

fn consent(base: &str) -> ProviderChatRequest {
    ProviderChatRequest {
        model: "small".into(),
        destination: base.into(),
        send_prompt: true,
        prompt: "private prompt".into(),
    }
}

#[tokio::test]
async fn official_turn_uses_sensitive_key_and_does_not_add_context() {
    let input = consent("https://api.openai.com/v1");
    let mut key = HeaderValue::from_static("Bearer test-key");
    key.set_sensitive(true);
    let settings = ProviderSettings {
        provider: "openai",
        model: input.model.clone(),
        destination: input.destination.clone(),
        authorization: Some(key),
    };
    validate_selection(&settings, &input).unwrap();
    let turn = prepare(&settings, &input, None).unwrap();
    assert_eq!(
        turn.url.as_str(),
        "https://api.openai.com/v1/chat/completions"
    );
    let key = &turn.request.headers()[header::AUTHORIZATION];
    assert!(key.is_sensitive());
    assert_eq!(key, "Bearer test-key");
    let body = to_bytes(turn.request.into_body(), 8192).await.unwrap();
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&body).unwrap(),
        json!({"model":"small","messages":[{"role":"user","content":"private prompt"}],
             "stream":true,"max_completion_tokens":1024})
    );
}

#[tokio::test]
async fn anthropic_turn_uses_messages_and_places_project_instructions_at_the_top_level() {
    let input = consent("https://api.anthropic.com/v1");
    let mut key = HeaderValue::from_static("test-key");
    key.set_sensitive(true);
    let settings = ProviderSettings {
        provider: "anthropic",
        model: input.model.clone(),
        destination: input.destination.clone(),
        authorization: Some(key),
    };
    for project in [None, Some(json!({"title":"Launch"}))] {
        let context = project.clone().map(|data| ProviderContextDto {
            kind: ProviderContextKind::Project,
            data,
        });
        let turn = prepare(&settings, &input, context).unwrap();
        assert_eq!(turn.url.as_str(), "https://api.anthropic.com/v1/messages");
        let headers = turn.request.headers();
        assert!(headers.get(header::AUTHORIZATION).is_none());
        assert!(headers["x-api-key"].is_sensitive());
        assert_eq!(headers["x-api-key"], "test-key");
        assert_eq!(headers["anthropic-version"], "2023-06-01");
        let body = to_bytes(turn.request.into_body(), 8192).await.unwrap();
        let body: Value = serde_json::from_slice(&body).unwrap();
        let mut expected = json!({"model":"small","messages":[{"role":"user","content":"private prompt"}],"stream":true,"max_tokens":1024});
        if let Some(project) = project {
            expected["system"] = json!(PROJECT_INSTRUCTIONS);
            expected["messages"][0]["content"] =
                json!(json!({"question":"private prompt","projectData":project}).to_string());
        }
        assert_eq!(body, expected);
    }
}
