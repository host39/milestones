use super::*;

use axum::body::to_bytes;

use crate::helpers::testing::config;

fn consent(base: &str) -> ProviderChatRequest {
    ProviderChatRequest {
        model: "small".into(),
        destination: base.into(),
        send_prompt: true,
        prompt: "private prompt".into(),
    }
}

#[tokio::test]
async fn official_turn_binds_key_to_owner_and_does_not_add_context() {
    let owner = Uuid::now_v7();
    let mut config = config();
    config.provider_key = Some("0123456789abcdef".repeat(4).parse().unwrap());
    let input = consent("https://api.openai.com/v1");
    let saved = ProviderConnection {
        model: input.model.clone(),
        base_url: None,
        sealed_key: Some(
            config
                .provider_key
                .as_ref()
                .unwrap()
                .seal(owner, "openai", &input.model, None, "test-key")
                .unwrap(),
        ),
    };
    assert!(prepare(&config, Uuid::now_v7(), "openai", &saved, &input).is_err());
    let turn = prepare(&config, owner, "openai", &saved, &input).unwrap();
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

#[test]
fn plaintext_chat_requires_explicit_approval_loopback_and_no_credentials() {
    let owner = Uuid::now_v7();
    let mut config = config();
    config.provider_endpoints = "http://127.0.0.1:8000/v1,http://10.0.0.1:8000/v1"
        .parse()
        .unwrap();
    for (base, approved) in [
        ("http://127.0.0.1:8000/v1", true),
        ("http://127.0.0.1:8001/v1", false),
        ("http://10.0.0.1:8000/v1", false),
    ] {
        let input = consent(base);
        let mut saved = ProviderConnection {
            model: input.model.clone(),
            base_url: Some(base.into()),
            sealed_key: None,
        };
        let check = |saved: &ProviderConnection| {
            prepare(&config, owner, "openai-compatible", saved, &input).is_ok()
        };
        assert_eq!(check(&saved), approved);
        saved.sealed_key = Some(vec![1; 42]);
        assert!(!check(&saved));
    }
}
