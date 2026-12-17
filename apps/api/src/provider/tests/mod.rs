use super::*;

use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, duplex};

use crate::config::ProviderEndpoints;
use crate::helpers::testing::config;

fn fixture() -> AppConfig {
    AppConfig {
        provider_key: Some("0123456789abcdef".repeat(4).parse().unwrap()),
        provider_endpoints: "https://MODELS.example:443/v1/, http://127.0.0.1:9000/v1"
            .parse()
            .unwrap(),
        ..config()
    }
}

fn settings(base: Option<&str>) -> ProviderConnection {
    ProviderConnection {
        model: "small".into(),
        base_url: base.map(str::to_owned),
        sealed_key: None,
    }
}

#[test]
fn dns_cannot_substitute_a_private_target() {
    for addr in [
        "127.0.0.1",
        "::1",
        "::ffff:10.0.0.1",
        "192.168.1.1",
        "169.254.169.254",
        "100.64.0.1",
        "fc00::1",
        "fe80::1",
    ] {
        assert!(!transport::public_address(addr.parse().unwrap()));
    }
    for addr in ["8.8.8.8", "2606:4700:4700::1111"] {
        assert!(transport::public_address(addr.parse().unwrap()));
    }
}

#[test]
fn compatible_endpoints_require_exact_admin_approval() {
    for denied in [
        "http://localhost",
        "http://169.254.169.254",
        "http://8.8.8.8",
        "http://[::]",
        "https://user@host",
        "https://*.example",
        "https://host/?secret",
        "https://host/../models",
        "https://host/%2f",
        "https://good,https://bad#fragment",
    ] {
        assert!(denied.parse::<ProviderEndpoints>().is_err());
    }
    let config = fixture();
    let owner = Uuid::now_v7();
    let check = |base: &str| prepare(&config, owner, "openai-compatible", &settings(Some(base)));
    for denied in [
        "https://models.example.evil/v1",
        "https://models.example/v11",
        "https://models.example:8443/v1",
        "http://models.example/v1",
        "http://127.0.0.1:9001/v1",
        "http://127.0.0.1:9000/v1/../admin",
    ] {
        assert_eq!(check(denied).unwrap_err(), Failure::Denied);
    }
    let (url, req) = check("https://models.example/v1").unwrap();
    assert_eq!(url.as_str(), "https://models.example/v1/models");
    assert_eq!(req.uri().path(), "/v1/models");
    let base = "http://127.0.0.1:9000/v1";
    let mut local = settings(Some(base));
    local.sealed_key = Some(vec![1]);
    assert_eq!(
        prepare(&config, owner, "openai-compatible", &local).unwrap_err(),
        Failure::Denied
    );
    assert_eq!(
        prepare(&config, owner, "openai", &local).unwrap_err(),
        Failure::Denied
    );
}

// Drive the real HTTP codec over a local in-memory stream, never a public socket.
async fn mock(request: Request<Body>, response: &'static [u8]) -> (String, Result<Bytes, Failure>) {
    let (client, server) = duplex(4096);
    let serve = async {
        let mut io = BufReader::new(server);
        let mut headers = String::new();
        while !headers.ends_with("\r\n\r\n") {
            assert!(io.read_line(&mut headers).await.unwrap() > 0);
        }
        io.write_all(response).await.unwrap();
        io.shutdown().await.unwrap();
        headers
    };
    tokio::time::timeout(Duration::from_secs(2), async {
        tokio::join!(
            serve,
            transport::exchange(client, request, transport::buffer)
        )
    })
    .await
    .unwrap()
}

#[tokio::test]
async fn credentials_are_bound_to_settings_and_only_sent_to_the_selected_provider() {
    let config = fixture();
    let owner = Uuid::now_v7();
    for (provider, base, host) in [
        ("openai", None, "api.openai.com"),
        ("anthropic", None, "api.anthropic.com"),
        (
            "openai-compatible",
            Some("https://models.example/v1"),
            "models.example",
        ),
    ] {
        let mut saved = settings(base);
        saved.sealed_key = Some(
            config
                .provider_key
                .as_ref()
                .unwrap()
                .seal(owner, provider, "small", base, "test-secret")
                .unwrap(),
        );
        let (url, request) = prepare(&config, owner, provider, &saved).unwrap();
        assert_eq!(url.scheme(), "https");
        assert_eq!(url.host_str(), Some(host));
        assert!(!format!("{request:?}").contains("test-secret"));
        let (headers, result) = mock(
            request,
            b"HTTP/1.1 401 Unauthorized\r\nContent-Length: 11\r\n\r\ntest-secret",
        )
        .await;
        assert_eq!(result, Err(Failure::Key));
        assert!(headers.contains(&format!("host: {host}\r\n")));
        assert_eq!(headers.matches("test-secret").count(), 1);
        if provider == "anthropic" {
            assert!(headers.contains("x-api-key: test-secret\r\n"));
            assert!(headers.contains("anthropic-version: 2023-06-01\r\n"));
        } else {
            assert!(headers.contains("authorization: Bearer test-secret\r\n"));
        }
        assert_eq!(
            prepare(&config, Uuid::now_v7(), provider, &saved).unwrap_err(),
            Failure::Unseal
        );
        if provider == "openai" {
            assert_eq!(
                prepare(&config, owner, "anthropic", &saved).unwrap_err(),
                Failure::Unseal
            );
        }
        saved.model = "other".into();
        assert_eq!(
            prepare(&config, owner, provider, &saved).unwrap_err(),
            Failure::Unseal
        );
    }
}

#[tokio::test]
async fn rejects_redirects_and_oversized_or_invalid_catalogs() {
    for reply in [
        &b"HTTP/1.1 302 Found\r\nLocation: http://localhost/\r\nContent-Length: 0\r\n\r\n"[..],
        b"HTTP/1.1 200 OK\r\nContent-Length: 524289\r\n\r\n",
    ] {
        let (_, result) = mock(Request::new(Body::empty()), reply).await;
        assert_eq!(result, Err(Failure::Endpoint));
    }
    let verify_list = |body| verify("openai-compatible", "small", Bytes::from_static(body));
    assert_eq!(
        verify_list(br#"{"data":[{"id":"smaller"}]}"#),
        Err(Failure::Model)
    );
    assert_eq!(verify_list(b"upstream-secret"), Err(Failure::Endpoint));
    assert!(verify_list(br#"{"data":[{"id":"small"}]}"#).is_ok());
}
