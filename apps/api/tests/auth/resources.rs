use axum::Router;
use axum::body::Body;
use axum::http::StatusCode;
use axum::http::header::{AUTHORIZATION, CACHE_CONTROL, CONTENT_TYPE, IF_MATCH, ORIGIN};
use milestones_api::LocalAttachments;
use milestones_database::{DbPool, operations::migrate};
use milestones_middleware::REQUEST_ID_HEADER;
use rsauth::opaque::generate_setup;
use rsauth::ports::{RandomTokens, TokenIssuer};
use rsauth::{AuthConfig, EncryptionConfig, RsAuth, Signups};
use serde_json::{Value, json};
use std::sync::Arc;

use crate::{Reply, app_with_storage, read, register, request, send, unauthorized};

pub const FIRST: &str = "\"1\"";

pub async fn guarded(
    router: &Router,
    openapi: &Value,
    collection: &str,
    item: &str,
    item_template: &str,
) {
    let (collection_template, _) = item_template.rsplit_once('/').expect("item route");
    for (path, template, methods) in [
        (collection, collection_template, &["get", "post"][..]),
        (item, item_template, &["get", "patch", "delete"][..]),
    ] {
        guarded_methods(router, openapi, path, template, methods).await;
    }
}

pub async fn guarded_methods(
    router: &Router,
    openapi: &Value,
    path: &str,
    template: &str,
    methods: &[&str],
) {
    for method in methods {
        assert_eq!(
            openapi["paths"][template][method]["security"],
            json!([{"bearerAuth":[]}]),
            "{method} {template}"
        );
        let req = request(&method.to_uppercase(), path)
            .body(Body::empty())
            .expect("request");
        let reply = send(router, req).await;
        unauthorized(&reply);
        assert_eq!(reply.headers[CACHE_CONTROL], "private, no-store");
    }
}

pub struct Client<'a> {
    pub router: &'a Router,
    pub token: &'a str,
}

impl Client<'_> {
    /// Return only after the authenticated handler has polled the request
    /// body. Dropping the returned task set simulates a disconnected sender.
    pub async fn headers_only(
        &self,
        builder: axum::http::request::Builder,
    ) -> tokio::task::JoinSet<()> {
        let (entered, waiting) = tokio::sync::oneshot::channel();
        let body = Body::from_stream(futures_util::stream::once(async move {
            entered.send(()).unwrap();
            std::future::pending::<Result<Vec<u8>, std::io::Error>>().await
        }));
        let req = builder
            .header(AUTHORIZATION, format!("Bearer {}", self.token))
            .header(ORIGIN, "http://localhost:4000")
            .body(body)
            .unwrap();
        let router = self.router.clone();
        let mut tasks = tokio::task::JoinSet::new();
        tasks.spawn(async move {
            let reply = send(&router, req).await;
            panic!("stalled request unexpectedly returned {}", reply.status);
        });
        tokio::time::timeout(std::time::Duration::from_secs(3), waiting)
            .await
            .unwrap()
            .unwrap();
        tasks
    }

    pub async fn get(&self, path: &str) -> Reply {
        read(self.router, path, Some(self.token)).await
    }

    pub async fn write(&self, method: &str, path: &str, tag: Option<&str>, body: Value) -> Reply {
        self.write_with(method, path, tag, &[], body).await
    }

    pub async fn write_value(
        &self,
        method: &str,
        path: &str,
        task_tag: &str,
        field_revision: &str,
        body: Value,
    ) -> Reply {
        self.write_with(
            method,
            path,
            Some(task_tag),
            &[("X-Field-Revision", field_revision)],
            body,
        )
        .await
    }

    pub async fn write_with(
        &self,
        method: &str,
        path: &str,
        tag: Option<&str>,
        headers: &[(&str, &str)],
        body: Value,
    ) -> Reply {
        let mut req = request(method, path)
            .header(AUTHORIZATION, format!("Bearer {}", self.token))
            .header(ORIGIN, "http://localhost:4000");
        if let Some(tag) = tag {
            req = req.header(IF_MATCH, tag);
        }
        for &(name, value) in headers {
            req = req.header(name, value);
        }
        let body = if method == "DELETE" && body.is_null() {
            Body::empty()
        } else {
            req = req.header(CONTENT_TYPE, "application/json");
            Body::from(body.to_string())
        };
        send(self.router, req.body(body).expect("request")).await
    }
}

#[track_caller]
pub fn failure(reply: &Reply, status: StatusCode, code: &str) {
    assert_eq!(reply.status, status);
    assert_eq!(reply.body["code"], code);
    assert_eq!(
        reply.body["requestId"],
        reply.headers[REQUEST_ID_HEADER]
            .to_str()
            .expect("request ID")
    );
}

pub async fn hidden(client: &Client<'_>, path: &str) {
    for reply in [
        client.get(path).await,
        client
            .write("PATCH", path, Some(FIRST), json!({"description":"Updated"}))
            .await,
        client.write("DELETE", path, Some(FIRST), Value::Null).await,
    ] {
        failure(&reply, StatusCode::NOT_FOUND, "ENTITY_NOT_FOUND");
    }
}

pub async fn sessions(pool: DbPool) -> (Router, Value, Value) {
    sessions_with_storage(pool, None).await
}

pub async fn sessions_with_storage(
    pool: DbPool,
    files: Option<(Arc<LocalAttachments>, u64)>,
) -> (Router, Value, Value) {
    let (router, user, root, _) = sessions_for(pool, files, crate::config(), Fixture::Device).await;
    (router, user, root)
}

pub async fn raw_sessions(pool: DbPool) -> (Router, Value, Value) {
    raw_sessions_with_storage(pool, None).await
}

pub async fn raw_sessions_with_storage(
    pool: DbPool,
    files: Option<(Arc<LocalAttachments>, u64)>,
) -> (Router, Value, Value) {
    raw_sessions_with_config(pool, files, crate::config()).await
}

pub async fn raw_sessions_with_config(
    pool: DbPool,
    files: Option<(Arc<LocalAttachments>, u64)>,
    app_config: milestones_api::AppConfig,
) -> (Router, Value, Value) {
    let (router, user, root, _) = sessions_for(pool, files, app_config, Fixture::Server).await;
    (router, user, root)
}

pub async fn raw_sessions_with_auth(pool: DbPool) -> (Router, Value, Value, RsAuth) {
    sessions_for(pool, None, crate::config(), Fixture::Server).await
}

enum Fixture {
    Device,
    Server,
}

async fn sessions_for(
    pool: DbPool,
    files: Option<(Arc<LocalAttachments>, u64)>,
    app_config: milestones_api::AppConfig,
    fixture: Fixture,
) -> (Router, Value, Value, RsAuth) {
    let setup = RandomTokens.issue().0;
    let config = AuthConfig::builder()
        .public_url(crate::SERVER)
        .setup_token(setup.expose())
        .opaque_setup(generate_setup())
        .encryption(
            EncryptionConfig::new(rsauth::testing::Fakes::ENCRYPTION_KEY).expect("fixture key"),
        )
        .registration(Signups::Open)
        .build()
        .expect("provider configuration");
    migrate::prepare(&pool, true)
        .await
        .expect("migrate database");
    let auth = RsAuth::builder()
        .pool(pool.clone())
        .config(config)
        .build()
        .await
        .expect("provider");
    let app = app_with_storage(pool.clone(), &auth, files, app_config);
    let router = match fixture {
        Fixture::Device => crate::device::over(pool, &auth, app),
        Fixture::Server => app,
    };
    let root = register(&router, "root", Some(setup.expose())).await;
    let user = register(&router, "gardener", None).await;
    (router, user, root, auth)
}
