use axum::http::StatusCode;
use milestones_database::DbPool;
use serde_json::{Value, json};

use crate::comments::task;
use crate::resources::{Client, failure, sessions};
use crate::sharing::join;
use crate::{Reply, data, read, register, unauthorized};

const LATEST: &str = "/api/v1/status-updates";

fn update(state: &str, note: &str) -> Value {
    json!({"state":state,"note":note,"start":null,"target":"2027-03-01"})
}

#[track_caller]
fn added(reply: &Reply) -> String {
    assert_eq!(reply.status, StatusCode::CREATED, "{}", reply.body);
    data(&reply.body, "id").to_owned()
}

#[track_caller]
fn done(reply: &Reply) {
    assert_eq!(reply.status, StatusCode::NO_CONTENT, "{}", reply.body);
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn the_owner_and_editors_say_how_it_is_going(pool: DbPool) {
    let (router, user, root) = sessions(pool).await;
    let other = register(&router, "reviewer", None).await;
    let client = |session| Client {
        router: &router,
        token: data(session, "token"),
    };
    let (owner, editor, viewer) = (client(&user), client(&root), client(&other));
    unauthorized(&read(&router, LATEST, None).await);
    let (_, project, _) = task(&owner, "Launch").await;
    let url = format!("{project}/status-updates");
    failure(
        &editor.get(&url).await,
        StatusCode::NOT_FOUND,
        "ENTITY_NOT_FOUND",
    );
    join(&owner, &editor, &project, "root", "editor").await;
    join(&owner, &viewer, &project, "reviewer", "viewer").await;

    let first = added(
        &owner
            .write("POST", &url, None, update("onTrack", " Going **well** "))
            .await,
    );
    let second = added(&editor.write("POST", &url, None, update("atRisk", "")).await);
    let refused = |reply| failure(&reply, StatusCode::FORBIDDEN, "FORBIDDEN");
    refused(
        viewer
            .write("POST", &url, None, update("onTrack", ""))
            .await,
    );

    // Everyone reads the history, and the newest one of each project.
    let history = viewer.get(&url).await.body;
    assert_eq!(history["total"], 2);
    assert_eq!(history["items"][0]["id"], second);
    assert_eq!(history["items"][1]["note"], "Going **well**");
    assert_eq!(history["items"][1]["target"], "2027-03-01");
    assert_eq!(history["items"][1]["editedAt"], Value::Null);
    for reader in [&owner, &editor, &viewer] {
        let latest = reader.get(LATEST).await.body;
        assert_eq!(latest, json!({"items":[history["items"][0]],"total":1}));
    }

    // An editor changes only their own. The owner changes everyone's.
    let item = |id: &str| format!("{url}/{id}");
    refused(
        editor
            .write("PUT", &item(&first), None, update("complete", ""))
            .await,
    );
    refused(
        editor
            .write("DELETE", &item(&first), None, Value::Null)
            .await,
    );
    done(
        &editor
            .write("PUT", &item(&second), None, update("offTrack", "Rain"))
            .await,
    );
    let changed = owner.get(LATEST).await.body;
    assert_eq!(changed["items"][0]["state"], "offTrack");
    assert!(changed["items"][0]["editedAt"].is_string());
    done(
        &owner
            .write("DELETE", &item(&second), None, Value::Null)
            .await,
    );
    assert_eq!(owner.get(LATEST).await.body["items"][0]["id"], first);
    failure(
        &owner
            .write("DELETE", &item(&second), None, Value::Null)
            .await,
        StatusCode::NOT_FOUND,
        "ENTITY_NOT_FOUND",
    );

    let long = "x".repeat(2001);
    for body in [
        update("fine", ""),
        update("onTrack", &long),
        json!({"state":"onTrack","note":"","start":"2027-03-02","target":"2027-03-01"}),
    ] {
        let reply = owner.write("POST", &url, None, body).await;
        assert_eq!(reply.status, StatusCode::BAD_REQUEST, "{}", reply.body);
    }
}
