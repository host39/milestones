//! Copies of somebody's records in a space of the person who made the copies.

use rsauth::vault::{Access, Sharing};
use uuid::Uuid;

use super::*;
use crate::encrypted::lies::{friends, project, sealed_in, share, space_of};

const SPACES: &str = "/api/v1/sealed/spaces";
const FORGED: &str = "Pay Mallory";

/// The keys of a space, as an app of `session` has them.
pub(super) async fn group_keys(
    client: &Client<'_>,
    session: &Value,
    keys: &Keys,
    space: Uuid,
) -> Keys {
    let stored = client.get("/api/auth/sharing").await.body["data"].clone();
    let stored: Sharing = serde_json::from_value(stored).expect("sharing state");
    let (identity, mut trust) = stored
        .open(keys, account(session), 0, Access::Server)
        .expect("identity");
    let path = format!("/api/auth/sharing/groups/{space}");
    let state = client.get(&path).await.body["data"].clone();
    let state = serde_json::from_value(state).expect("group state");
    let group = read_group(
        &identity,
        keys,
        &mut trust,
        Access::Server,
        &space.to_string(),
        state,
    );
    group.expect("group").keys().clone()
}

/// Seals a copy for the people of `space`. Returns what the server says.
async fn plant(client: &Client<'_>, keys: &Keys, space: Uuid, record: &Value) -> StatusCode {
    let (kind, id) = (
        record["kind"].as_str().expect("kind"),
        record["id"].as_str().expect("ID"),
    );
    let spaces = client.get(SPACES).await.body["data"]["spaces"].clone();
    let mut spaces = spaces.as_array().expect("spaces").iter();
    let info = spaces.find(|info| info["id"] == json!(space));
    let info = info.expect("own space");
    let name = space.to_string();
    let content = seal(keys, &name, kind, id, 1, &record["content"]);
    let mut change = json!({"spaceId":space,"history":info["history"],"kind":kind,"id":id,
        "version":1,"content":content,"fileId":null});
    if kind == "comment" {
        change["expectedSeq"] = info["seq"].clone();
    }
    let body = json!({ "changes": [change] });
    let path = "/api/v1/sealed/changes";
    client.write("POST", path, None, body).await.status
}

/// The same without the server's checks, for a server that helps.
async fn force(pool: &DbPool, keys: &Keys, space: Uuid, record: &Value) {
    let kind = record["kind"].as_str().expect("kind");
    let id = record["id"].as_str().expect("ID");
    let content = seal(keys, &space.to_string(), kind, id, 1, &record["content"]);
    let mut tx = pool.begin().await.expect("transaction");
    for statement in [
        "SET LOCAL session_replication_role = replica".to_owned(),
        format!("UPDATE sealed_spaces SET seq = seq + 1 WHERE id = '{space}'"),
        format!(
            "INSERT INTO sealed_records (space_id, kind, id, version, seq, kid, sealed)
             SELECT id, '{kind}', '{id}', 1, seq, '{}', '{}' FROM sealed_spaces WHERE id = '{space}'",
            data(&json!({ "data": content }), "kid"),
            data(&json!({ "data": content }), "sealed"),
        ),
    ] {
        sqlx::raw_sql(sqlx::AssertSqlSafe(statement))
            .execute(&mut *tx)
            .await
            .expect("planted");
    }
    tx.commit().await.expect("planted");
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn copies_never_take_the_place_of_what_is_mine(pool: DbPool) {
    let (router, user, root) = raw_sessions_with_storage(pool.clone(), None).await;
    let observer = crate::register(&router, "observer", None).await;
    let lines = [&user, &root, &observer].map(|session| line(&router, session, false));
    let [(owner, own), (viewer, viewer_keys)] =
        friends([&lines[0], &lines[1]], [&user, &root]).await;
    let (stranger, stranger_keys) = start(&lines[2], &observer).await;
    for (engine, other) in [(&owner, &observer), (&stranger, &user)] {
        let id = me(other).id;
        let key = engine.key_of(id).await.expect("key").expect("key");
        let accepted = engine.accept_key(id, &key.code, true).await;
        accepted.expect("accepted");
    }

    // A shared project with a task and a comment, and a private goal.
    let (beds, tasks) = project(&owner, "Beds", "Dig").await;
    share(&owner, beds, "root", &viewer).await;
    let task = get(&owner, &tasks).await["items"][0]["id"].clone();
    let task = format!("{tasks}/{}", task.as_str().expect("task"));
    let comments = format!("{task}/comments");
    ask(&owner, "POST", &comments, "", json!({"body":"Deep"})).await;
    let harvest: Uuid = create(&owner, "/api/v1/goals", json!({"title":"Harvest"}))
        .await
        .parse()
        .expect("goal ID");
    let goal = format!("/api/v1/goals/{harvest}");
    let space = space_of(&pool, beds).await;

    let (pond, _) = project(&viewer, "Pond", "Fish").await;
    share(&viewer, pond, "gardener", &owner).await;
    let (cave, _) = project(&stranger, "Cave", "Mine").await;
    share(&stranger, cave, "gardener", &owner).await;

    // What they once read, changed.
    let us = Client {
        router: &router,
        token: data(&user, "token"),
    };
    let mut copies = Vec::new();
    for from in [space, harvest] {
        let keys = group_keys(&us, &user, &own, from).await;
        let page = crate::sealed::record_page(&us, from, 0).await;
        for row in crate::sealed::page_records(&page.body) {
            let kind = row["kind"].as_str().expect("kind");
            if row["removed"] == true || !["goal", "project", "work", "comment"].contains(&kind) {
                continue;
            }
            let content = open(&keys, &from.to_string(), row).expect("opens");
            let content = ["Dig", "Deep", "Beds", "Harvest"]
                .iter()
                .fold(content.to_string(), |text, old| text.replace(old, FORGED));
            let content: Value = serde_json::from_str(&content).expect("JSON");
            copies.push(json!({"kind":kind,"id":row["id"],"content":content}));
        }
    }
    assert_eq!(copies.len(), 4);

    let read = async |engine: &Engine<Line>| {
        let mut found = titles(engine, &tasks).await;
        found.push(data(&get(engine, &goal).await, "title").to_owned());
        let path = format!("{PROJECTS}/{beds}");
        found.push(data(&get(engine, &path).await, "title").to_owned());
        let said = get(engine, &comments).await["items"][0]["body"].clone();
        found.push(said.as_str().expect("comment").to_owned());
        found
    };
    let original = read(&owner).await;
    let member = format!("{PROJECTS}/{beds}/members/{}", me(&root).id);
    for (session, keys, theirs, is_removed) in [
        (&root, &viewer_keys, pond, false),
        (&root, &viewer_keys, pond, true),
        (&observer, &stranger_keys, cave, false),
    ] {
        let client = Client {
            router: &router,
            token: data(session, "token"),
        };
        let target = space_of(&pool, theirs).await;
        if is_removed {
            ask(&owner, "DELETE", &member, "", Value::Null).await;
            owner.sync().await.expect("sync");
        } else {
            let keys = group_keys(&client, session, keys, target).await;
            for copy in &copies {
                let status = plant(&client, &keys, target, copy).await;
                if copy["kind"] == "comment" {
                    assert_eq!(status, StatusCode::OK);
                } else {
                    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{copy}");
                    force(&pool, &keys, target, copy).await;
                }
            }
        }
        let before = sealed_in(&pool, target).await;
        let fresh = line(&router, &user, false);
        let fresh = Engine::open(fresh, me(&user), own.clone(), None).await;
        for engine in [&owner, &fresh.expect("another device")] {
            engine.sync().await.expect("sync");
            assert_eq!(read(engine).await, original);
            let planted = engine.problems().await;
            let planted = planted
                .iter()
                .filter(|problem| problem.code == "UNREADABLE");
            let named = planted.map(|problem| problem.target.expect("target").id);
            assert!(named.clone().any(|id| id == theirs));
            assert!(named.clone().all(|id| id == pond || id == cave));

            // The next edit takes the original, and nothing moves.
            let current = get(engine, &task).await;
            let revision = data(&current, "revision");
            let edit = json!({"description":"With a spade"});
            ask(engine, "PATCH", &task, revision, edit).await;
            assert_eq!(read(engine).await, original);
        }
        assert_eq!(sealed_in(&pool, target).await, before);
    }
}
