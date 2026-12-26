use axum::Router;
use axum::body::Body;
use axum::http::header::{
    CACHE_CONTROL, CONTENT_SECURITY_POLICY, CONTENT_TYPE, COOKIE, LOCATION, ORIGIN,
    WWW_AUTHENTICATE,
};
use axum::http::{HeaderMap, StatusCode};
use http_body_util::BodyExt;
use milestones_database::{DbPool, operations::migrate};
use rsauth::ports::{RandomTokens, TokenIssuer};
use serde_json::{Value, json};
use tower::ServiceExt;
use url::Url;
use url::form_urlencoded::Serializer;

use crate::encrypted::{line, start};
use crate::mcp::{MCP, message, rpc, tokens};
use crate::{app_with_storage, config, data, post, read, register, request, send};

const SITE: &str = "https://plans.example.org";
const CALLBACK: &str = "https://client.example/callback?from=milestones";
const VERIFIER: &str = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
const CHALLENGE: &str = "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM";

type Fields<'a> = Vec<(&'a str, &'a str)>;

struct Page {
    status: StatusCode,
    headers: HeaderMap,
    text: String,
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn reconnecting_oauth_and_the_local_connector_does_not_restore_revoked_tokens(pool: DbPool) {
    migrate::prepare(&pool, true).await.unwrap();
    let setup = RandomTokens.issue().0;
    let auth = tokens(&pool, setup.expose(), true).await;
    let mut configuration = config();
    configuration.web_origin = Some(SITE.parse().unwrap());
    let app = app_with_storage(pool, &auth, None, configuration);
    let root = register(&app, "root", Some(setup.expose())).await;
    start(&line(&app, &root, false), &root).await;
    let session = data(&root, "token");
    let account = root["data"]["user"]["id"].as_str().unwrap();
    let cookie = format!("__Host-milestones={session}");
    let owner = crate::resources::Client {
        router: &app,
        token: session,
    };
    let approve = async |name: &str| {
        let client = post(
            &app,
            "/oauth/register",
            json!({"client_name":name, "redirect_uris":[CALLBACK]}),
            StatusCode::CREATED,
        )
        .await;
        let id = client["client_id"].as_str().unwrap();
        let fields = vec![
            ("client_id", id),
            ("redirect_uri", CALLBACK),
            ("response_type", "code"),
            ("code_challenge", CHALLENGE),
            ("code_challenge_method", "S256"),
            ("account", account),
        ];
        let consent = ask(&app, &cookie, &fields).await;
        assert_eq!(consent.status, StatusCode::OK);
        let accepted = decide(&app, &cookie, SITE, &with(&fields, "decision", "allow")).await;
        let code = accepted.answer("code").unwrap();
        let (status, received) = exchange(
            &app,
            &vec![
                ("grant_type", "authorization_code"),
                ("code", &code),
                ("client_id", id),
                ("redirect_uri", CALLBACK),
                ("code_verifier", VERIFIER),
            ],
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        (
            received["access_token"].as_str().unwrap().to_owned(),
            consent.text,
        )
    };

    let (old, _) = approve("Old planner").await;
    let paused_settings = owner
        .write(
            "PUT",
            "/api/v1/mcp/settings",
            None,
            json!({"enabled":false, "allowDestructive":false, "projectIds":null}),
        )
        .await;
    assert_eq!(
        paused_settings.status,
        StatusCode::OK,
        "{}",
        paused_settings.body
    );
    let (paused, consent) = approve("Second planner").await;
    assert!(consent.contains("Old planner (MCP)"));
    let revoked = owner
        .write("DELETE", "/api/v1/mcp/connections", None, Value::Null)
        .await;
    assert_eq!(revoked.status, StatusCode::NO_CONTENT);
    let (new, consent) = approve("New planner").await;
    assert!(!consent.contains("Old planner (MCP)"));
    let local = owner.write(
        "POST",
        "/api/v1/mcp/connections",
        None,
        json!({"name":"Local AI apps (MCP)", "write":true, "allowDestructive":false, "projectIds":null}),
    ).await;
    assert_eq!(local.status, StatusCode::CREATED);

    for (token, status) in [
        (old.as_str(), StatusCode::UNAUTHORIZED),
        (paused.as_str(), StatusCode::UNAUTHORIZED),
        (new.as_str(), StatusCode::OK),
        (data(&local.body, "token"), StatusCode::OK),
    ] {
        let reply = rpc(
            &app,
            Some(token),
            MCP,
            message("tools/list", json!({})),
            &[],
        )
        .await;
        assert_eq!(reply.status, status, "{}", reply.body);
        if status == StatusCode::OK {
            assert!(reply.body["result"]["tools"].is_array(), "{}", reply.body);
        }
    }
}

impl Page {
    /// A value that the redirect hands to the client.
    fn answer(&self, name: &str) -> Option<String> {
        assert_eq!(self.status, StatusCode::SEE_OTHER, "{}", self.text);
        let location = self.headers[LOCATION].to_str().unwrap();
        assert!(location.starts_with(CALLBACK), "{location}");
        let url = Url::parse(location).unwrap();
        url.query_pairs()
            .find_map(|(key, value)| (key == name).then(|| value.into_owned()))
    }
}

fn encoded(fields: &[(&str, &str)]) -> String {
    Serializer::new(String::new()).extend_pairs(fields).finish()
}

fn with<'a>(fields: &Fields<'a>, name: &'a str, value: &'a str) -> Fields<'a> {
    let mut fields = fields.clone();
    fields.retain(|(key, _)| *key != name);
    fields.push((name, value));
    fields
}

async fn page(
    app: &Router,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    body: String,
) -> Page {
    let mut request =
        request(method, path).header(CONTENT_TYPE, "application/x-www-form-urlencoded");
    for (name, value) in headers {
        request = request.header(*name, *value);
    }
    let request = request.body(Body::from(body)).unwrap();
    let (parts, body) = app.clone().oneshot(request).await.unwrap().into_parts();
    let bytes = body.collect().await.unwrap().to_bytes();
    Page {
        status: parts.status,
        headers: parts.headers,
        text: String::from_utf8(bytes.to_vec()).unwrap(),
    }
}

async fn ask(app: &Router, cookie: &str, fields: &Fields<'_>) -> Page {
    let path = format!("/oauth/authorize?{}", encoded(fields));
    let headers = [(COOKIE.as_str(), cookie)];
    page(app, "GET", &path, &headers, String::new()).await
}

async fn decide(app: &Router, cookie: &str, origin: &str, fields: &Fields<'_>) -> Page {
    let headers = [(COOKIE.as_str(), cookie), (ORIGIN.as_str(), origin)];
    page(app, "POST", "/oauth/authorize", &headers, encoded(fields)).await
}

async fn exchange(app: &Router, fields: &Fields<'_>) -> (StatusCode, Value) {
    let reply = page(app, "POST", "/oauth/token", &[], encoded(fields)).await;
    assert_eq!(reply.headers[CACHE_CONTROL], "private, no-store");
    (reply.status, serde_json::from_str(&reply.text).unwrap())
}

async fn token_count(app: &Router, session: &str) -> usize {
    let listed = read(app, "/api/auth/tokens", Some(session)).await;
    listed.body["items"].as_array().expect("tokens").len()
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn clients_connect_with_oauth(pool: DbPool) {
    migrate::prepare(&pool, true).await.unwrap();
    let setup = RandomTokens.issue().0;
    let auth = tokens(&pool, setup.expose(), true).await;
    let closed = app_with_storage(pool.clone(), &auth, None, config());
    let missing = page(&closed, "GET", "/oauth/authorize", &[], String::new()).await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND);

    let mut configuration = config();
    configuration.web_origin = Some(SITE.parse().unwrap());
    let app = app_with_storage(pool, &auth, None, configuration);
    let root = register(&app, "root", Some(setup.expose())).await;
    start(&line(&app, &root, false), &root).await;
    let session = data(&root, "token");
    let account = root["data"]["user"]["id"].as_str().unwrap();
    let cookie = format!("__Host-milestones={session}");

    // A client finds everything from the refusal of its first request.
    let list = || message("tools/list", json!({}));
    let refused = rpc(&app, None, MCP, list(), &[]).await;
    assert_eq!(refused.status, StatusCode::UNAUTHORIZED);
    let metadata = "/.well-known/oauth-protected-resource/mcp";
    let challenge = refused.headers[WWW_AUTHENTICATE].to_str().unwrap();
    assert!(challenge.contains(&format!("resource_metadata=\"{SITE}{metadata}\"")));
    let resource = read(&app, metadata, None).await;
    assert_eq!(resource.body["resource"], format!("{SITE}/mcp"));
    assert_eq!(resource.body["authorization_servers"], json!([SITE]));
    let server = read(&app, "/.well-known/oauth-authorization-server", None).await;
    assert_eq!(server.body["issuer"], SITE);
    assert_eq!(
        server.body["code_challenge_methods_supported"],
        json!(["S256"])
    );

    let registration = json!({"client_name":"<b>Planner</b>", "redirect_uris":[CALLBACK]});
    let client = post(&app, "/oauth/register", registration, StatusCode::CREATED).await;
    let client_id = client["client_id"].as_str().unwrap();
    let resource = format!("{SITE}/mcp");
    let asked: Fields = vec![
        ("client_id", client_id),
        ("redirect_uri", CALLBACK),
        ("response_type", "code"),
        ("code_challenge", CHALLENGE),
        ("code_challenge_method", "S256"),
        ("state", "a&b"),
        ("scope", "read write"),
        ("resource", &resource),
    ];

    let anonymous = ask(&app, "other=1", &asked).await;
    assert_eq!(anonymous.status, StatusCode::UNAUTHORIZED);
    assert!(anonymous.text.contains("Sign in to Milestones"));
    let consent = ask(&app, &cookie, &asked).await;
    assert_eq!(consent.status, StatusCode::OK);
    let policy = consent.headers[CONTENT_SECURITY_POLICY].to_str().unwrap();
    assert!(policy.contains("default-src 'none'") && policy.contains("frame-ancestors 'none'"));
    for text in ["&lt;b&gt;Planner", "client.example", "turns on AI access"] {
        assert!(consent.text.contains(text), "{text}");
    }
    assert!(!consent.text.contains("<b>"));
    let account_input = format!("name=\"account\" value=\"{account}\"");
    assert!(consent.text.contains(&account_input));

    // Unsupported or malformed requests always stay on Milestones.
    for (name, value) in [
        ("client_id", "mmc1.unknown"),
        ("redirect_uri", "https://other.example/callback"),
    ] {
        let stopped = ask(&app, &cookie, &with(&asked, name, value)).await;
        assert_eq!(stopped.status, StatusCode::BAD_REQUEST);
        assert!(!stopped.headers.contains_key(LOCATION));
    }
    let form = with(&asked, "account", account);
    let allowed = with(&with(&form, "decision", "allow"), "write", "yes");
    for (name, value) in [
        ("response_type", "token"),
        ("code_challenge_method", "plain"),
        (
            "code_challenge",
            "___________________________________________",
        ),
        ("resource", "https://other.example/mcp"),
    ] {
        let render = ask(&app, "other=1", &with(&asked, name, value)).await;
        let submit = decide(&app, &cookie, SITE, &with(&allowed, name, value)).await;
        for stopped in [render, submit] {
            assert_eq!(stopped.status, StatusCode::BAD_REQUEST);
            assert!(!stopped.headers.contains_key(LOCATION));
            assert!(stopped.text.contains(CALLBACK));
            assert!(!stopped.text.contains(&format!("href=\"{CALLBACK}\"")));
        }
    }

    let forged = decide(&app, &cookie, "https://client.example", &allowed).await;
    assert_eq!(forged.status, StatusCode::FORBIDDEN);
    let denied = decide(&app, &cookie, SITE, &with(&allowed, "decision", "deny")).await;
    assert_eq!(denied.answer("error").as_deref(), Some("access_denied"));
    let signed_out = decide(&app, "other=1", SITE, &allowed).await;
    assert_eq!(signed_out.status, StatusCode::UNAUTHORIZED);
    let other = register(&app, "another", None).await;
    start(&line(&app, &other, false), &other).await;
    let other_session = data(&other, "token");
    let other_cookie = format!("__Host-milestones={other_session}");
    let switched = decide(&app, &other_cookie, SITE, &allowed).await;
    assert_eq!(switched.status, StatusCode::PRECONDITION_FAILED);
    assert!(!switched.headers.contains_key(LOCATION));
    assert!(switched.text.contains("The signed-in account changed"));
    assert_eq!(token_count(&app, other_session).await, 0);
    let other_settings = read(&app, "/api/v1/mcp/settings", Some(other_session)).await;
    assert_eq!(other_settings.body["data"]["enabled"], false);
    assert_eq!(token_count(&app, session).await, 0);
    let settings = read(&app, "/api/v1/mcp/settings", Some(session)).await;
    assert_eq!(settings.body["data"]["enabled"], false);

    // A wrong exchange uses the code up and revokes the token behind it.
    let approved = decide(&app, &cookie, SITE, &allowed).await;
    let code = approved.answer("code").unwrap();
    let redeem: Fields = vec![
        ("grant_type", "authorization_code"),
        ("code", &code),
        ("client_id", client_id),
        ("redirect_uri", CALLBACK),
        ("code_verifier", VERIFIER),
    ];
    assert_eq!(token_count(&app, session).await, 1);
    let wrong = "x".repeat(43);
    for attempt in [with(&redeem, "code_verifier", &wrong), redeem.clone()] {
        let (status, body) = exchange(&app, &attempt).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(body["error"], "invalid_grant");
    }
    assert_eq!(token_count(&app, session).await, 0);

    // The person decides on write access, whatever the client asked for.
    let read_only = with(&form, "decision", "allow");
    for (form, scope, writes) in [(&allowed, "read write", true), (&read_only, "read", false)] {
        let approved = decide(&app, &cookie, SITE, form).await;
        assert_eq!(approved.answer("state").as_deref(), Some("a&b"));
        assert_eq!(approved.answer("iss").as_deref(), Some(SITE));
        let code = approved.answer("code").unwrap();
        let (status, body) = exchange(&app, &with(&redeem, "code", &code)).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["scope"], scope);
        assert_eq!(body["expires_in"], 30 * 24 * 60 * 60);
        let access = body["access_token"].as_str().unwrap();
        let listed = rpc(&app, Some(access), MCP, list(), &[]).await;
        assert_eq!(listed.status, StatusCode::OK, "{}", listed.body);
        let tools = listed.body["result"]["tools"]
            .as_array()
            .unwrap_or_else(|| panic!("expected tools, got {}", listed.body));
        assert_eq!(
            tools.iter().any(|tool| tool["name"] == "create_task"),
            writes
        );
    }
    let listed = read(&app, "/api/auth/tokens", Some(session)).await;
    assert!(listed.body.to_string().contains("(MCP)"));

    // The browser lists and revokes connections, and never receives a new secret.
    let connections = async || {
        let request = request("GET", "/web/api/auth/tokens")
            .header("sec-fetch-site", "same-origin")
            .header(COOKIE, &cookie);
        send(&app, request.body(Body::empty()).unwrap()).await
    };
    let listed = connections().await;
    assert_eq!(listed.status, StatusCode::OK);
    let items = listed.body["items"].as_array().unwrap();
    assert_eq!(items.len(), 2);
    let change = async |method: &str, path: &str| {
        let request = request(method, path)
            .header("sec-fetch-site", "same-origin")
            .header(ORIGIN, SITE)
            .header("x-milestones-csrf", "1")
            .header(COOKIE, &cookie);
        send(&app, request.body(Body::empty()).unwrap())
            .await
            .status
    };
    let id = items[0]["id"].as_str().unwrap();
    let path = format!("/web/api/auth/tokens/{id}");
    assert_eq!(change("DELETE", &path).await, StatusCode::NO_CONTENT);
    assert_eq!(connections().await.body["total"], 1);
    assert_eq!(
        change("POST", "/web/api/auth/tokens").await,
        StatusCode::NOT_FOUND
    );
}
