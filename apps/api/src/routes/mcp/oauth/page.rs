//! The consent page. It has no scripts and loads nothing.

use std::sync::LazyLock;

use axum::http::StatusCode;
use axum::http::header::{
    CONTENT_SECURITY_POLICY, HeaderValue, REFERRER_POLICY, X_CONTENT_TYPE_OPTIONS,
};
use axum::response::{Html, IntoResponse, Response};
use milestones_core::domains::mcp::McpSettings;
use rsauth::base64url::encode;
use sha2::{Digest, Sha256};
use url::Url;
use uuid::Uuid;

use crate::routes::mcp::oauth::client::{Client, loopback};
use crate::routes::mcp::oauth::{AuthorizeRequest, WRITE};

const STYLE: &str = ":root{color-scheme:light dark;font-family:system-ui,sans-serif}\
body{margin:0;display:flex;justify-content:center;padding:2rem 1rem}\
main{max-width:28rem;width:100%}\
h1{font-size:1.5rem}\
p,li{line-height:1.5;overflow-wrap:anywhere}\
label{display:flex;gap:.5rem;align-items:baseline;margin:1rem 0}\
button{width:100%;margin-top:.75rem;padding:.75rem;font-size:1rem}";

static POLICY: LazyLock<HeaderValue> = LazyLock::new(|| {
    // A CSP hash uses padded standard base64.
    let hash = encode(&Sha256::digest(STYLE))
        .replace('-', "+")
        .replace('_', "/");
    // Browsers apply form-action to the redirect after the form too, and that goes to the client.
    let policy = format!(
        "default-src 'none'; style-src 'sha256-{hash}='; frame-ancestors 'none'; base-uri 'none'"
    );
    HeaderValue::from_str(&policy).expect("base64 in a static policy")
});

pub(super) fn consent(
    request: &AuthorizeRequest,
    client: &Client,
    redirect: &Url,
    username: &str,
    account: Uuid,
    settings: &McpSettings,
    paused: &[String],
) -> Response {
    let hidden: String = request
        .fields()
        .into_iter()
        .filter_map(|(name, value)| Some((name, value?)))
        .map(|(name, value)| {
            let value = escape(value);
            format!("<input type=\"hidden\" name=\"{name}\" value=\"{value}\">")
        })
        .collect();
    let local = if loopback(redirect) {
        "an app on this device at "
    } else {
        ""
    };
    let destination = format!("{local}<strong>{}</strong>", escape(redirect.as_str()));
    let projects = match &settings.projects {
        None => "all your goals and projects".to_owned(),
        Some(projects) => format!("{} of your projects", projects.len()),
    };
    let deletion = if settings.allow_destructive {
        ", including deleting them"
    } else {
        ""
    };
    let first = if settings.enabled {
        String::new()
    } else if paused.is_empty() {
        "<li>This turns on AI access (MCP) for your account.</li>".to_owned()
    } else {
        format!(
            "<li>This resumes access for these paused connections: {}.</li>",
            escape(&paused.join(", "))
        )
    };
    let checked = if request.asks(WRITE) { " checked" } else { "" };
    let body = format!(
        "<h1>Connect to Milestones</h1>\
         <p>An app that calls itself <strong>{name}</strong> asks to use the account \
         <strong>{username}</strong>. The access goes to {destination}. Continue only if you \
         started this and know that destination.</p>\
         <ul><li>It can read {projects}, except those you keep out of the Assistant.</li>\
         {first}<li>It stays connected for up to 30 days. You can revoke its access token \
         earlier.</li></ul>\
         <form method=\"post\" action=\"/oauth/authorize\">{hidden}\
         <input type=\"hidden\" name=\"account\" value=\"{account}\">\
         <label><input type=\"checkbox\" name=\"write\" value=\"yes\"{checked}> Let it also \
         create and change items{deletion}</label>\
         <button name=\"decision\" value=\"allow\">Allow</button>\
         <button name=\"decision\" value=\"deny\">Cancel</button></form>",
        name = escape(&client.name),
        username = escape(username),
    );
    page(StatusCode::OK, &body)
}

pub(super) fn problem(status: StatusCode, message: &str, destination: Option<&str>) -> Response {
    let message = escape(message);
    let destination = destination.map_or_else(String::new, |value| {
        let text: String = value.chars().take(512).collect();
        format!(
            "<p>Requested destination <strong>{}</strong></p>",
            escape(&text)
        )
    });
    page(
        status,
        &format!(
            "<h1>Cannot Connect</h1><p role=\"alert\">{message}</p>{destination}\
             <p><a href=\"/\" target=\"_blank\" rel=\"noopener\">Open Milestones</a></p>"
        ),
    )
}

fn page(status: StatusCode, body: &str) -> Response {
    let html = format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\
         <title>Milestones | Connect</title><style>{STYLE}</style></head>\
         <body><main>{body}</main></body></html>"
    );
    (
        status,
        [
            (CONTENT_SECURITY_POLICY, POLICY.clone()),
            // The form needs its Origin header, which a stricter policy would blank.
            (REFERRER_POLICY, HeaderValue::from_static("same-origin")),
            (X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff")),
        ],
        Html(html),
    )
        .into_response()
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}
