//! Use the native Taskies protocol and read its results back on an ordinary device.

use axum::Router;
use axum::body::Body;
use axum::http::StatusCode;
use milestones_database::DbPool;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::encrypted::{ask, create, line, start};
use crate::resources::raw_sessions_with_config;
use crate::sealed::Device;
use crate::{Reply, config, data, request, send};

const SERVER: &str = "https://tasks.example/base";
const REMOTE: &str = " Afternoon/日?1 ";

async fn sync(router: &Router, session: &Value, body: &Value) -> Reply {
    let request = request("POST", "/api/v1/sync")
        .header("x-taskies-link", "1")
        .header("content-type", "application/json")
        .header(
            "authorization",
            format!("Bearer {}", data(session, "token")),
        )
        .body(Body::from(body.to_string()))
        .unwrap();
    send(router, request).await
}

async fn accepted(router: &Router, session: &Value, body: &Value) -> Value {
    let reply = sync(router, session, body).await;
    assert_eq!(reply.status, StatusCode::OK, "{}", reply.body);
    assert_eq!(reply.body["rejected"], json!([]));
    reply.body
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn taskies_edits_use_the_owner_vault_and_exact_sequences(pool: DbPool) {
    let config = milestones_api::AppConfig {
        taskies_links_enabled: true,
        taskies_reference_writes_enabled: true,
        taskies_task_creates_enabled: true,
        taskies_task_deletions_enabled: true,
        ..config()
    };
    let (router, session, private) = raw_sessions_with_config(pool.clone(), None, config).await;
    let (device, _) = start(&line(&router, &session, false), &session).await;
    let project = create(&device, "/api/v1/projects", json!({"title":"School"})).await;
    let paired = json!({"pairedCreate":{
        "projectId":project,"title":"Read at the library","taskiesServer":SERVER,
        "taskiesOwner":Uuid::now_v7(),"taskiesId":REMOTE,"createdAt":1_700_000_000_000_i64
    }});
    Device::new(&router, &private).await;
    for body in [&paired, &json!({})] {
        let reply = sync(&router, &private, body).await;
        assert_eq!(
            reply.status,
            StatusCode::UNPROCESSABLE_ENTITY,
            "{}",
            reply.body
        );
        assert_eq!(reply.body["code"], "TASKIES_LINK_UNAVAILABLE");
    }

    let created = accepted(&router, &session, &paired).await;
    let replay = accepted(&router, &session, &paired).await;
    assert_eq!(replay, created);
    let task = created["accepted"][0]["id"].as_str().expect("paired id");
    let pull = json!({"taskId":task});
    let page = accepted(&router, &session, &pull).await;
    let row = &page["pull"][0];
    assert_eq!(row["seq"], created["accepted"][0]["seq"]);
    assert_eq!(
        row["data"]["links"],
        json!([{"app":"taskies","server":SERVER,"id":REMOTE}])
    );
    let mut next = row["data"].clone();
    next["title"] = json!("Study at the library");
    let edit = json!({"taskId":task,"push":[{
        "kind":"tasks","id":task,"data":next,"base":row["seq"],"updatedAt":1,
        "titleFor":{"server":SERVER,"id":REMOTE}
    }]});
    let updated = accepted(&router, &session, &edit).await;
    let seq = &updated["accepted"][0]["seq"];
    assert_ne!(seq, &row["seq"]);
    let conflict = sync(&router, &session, &edit).await;
    assert_eq!(conflict.body["rejected"][0]["reason"], "conflict");
    assert_eq!(&conflict.body["rejected"][0]["current"]["seq"], seq);
    device.sync().await.expect("read the hosted edit");
    let path = format!("/api/v1/projects/{project}/tasks/{task}");
    let opened = ask(&device, "GET", &path, "", Value::Null).await;
    assert_eq!(opened["data"]["title"], "Study at the library");
    let clear:bool = sqlx::query_scalar("SELECT EXISTS(SELECT FROM sealed_records WHERE sealed LIKE '%library%' OR sealed LIKE '%Afternoon%')")
        .fetch_one(&pool).await.unwrap();
    assert!(!clear);

    let delete = json!({"taskId":task,"push":[{
        "kind":"tasks","id":task,"data":null,"base":seq,"updatedAt":2,
        "deletionFor":{"server":SERVER,"id":REMOTE}
    }]});
    let deleted = accepted(&router, &session, &delete).await;
    let proof = json!({"pairedDeletionState":{"taskId":task,"server":SERVER,"id":REMOTE}});
    let gone = accepted(&router, &session, &proof).await;
    assert_eq!(gone["pull"][0]["seq"], deleted["accepted"][0]["seq"]);
    assert_eq!(gone["pull"][0]["data"], Value::Null);
    let wrong = json!({"pairedDeletionState":{"taskId":task,"server":SERVER,"id":"another"}});
    assert_eq!(accepted(&router, &session, &wrong).await["pull"], json!([]));
}
