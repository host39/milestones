use super::*;

use axum::body::to_bytes;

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
