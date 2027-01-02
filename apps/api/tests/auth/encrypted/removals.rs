//! Removing a person or a record is a decision of the owner's devices. A server cannot skip the
//! first, or make up the second.

use uuid::Uuid;

use super::*;
use crate::encrypted::lies::{friends, has_key, project, run, share, space_of};

async fn add(engine: &Engine<Line>, project: Uuid, title: &str) {
    let path = format!("{PROJECTS}/{project}");
    let current = get(engine, &path).await;
    let tasks = format!("{path}/tasks");
    let revision = data(&current, "revision");
    ask(engine, "POST", &tasks, revision, json!({ "title": title })).await;
}

async fn codes(engine: &Engine<Line>) -> Vec<&'static str> {
    let problems = engine.problems().await.into_iter();
    problems.map(|problem| problem.code).collect()
}

/// The server says that it removed the person, and keeps them.
#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn a_server_that_keeps_a_member_does_not_keep_their_key(pool: DbPool) {
    let (router, user, root) = raw_sessions_with_storage(pool.clone(), None).await;
    let lines = [&user, &root].map(|session| line(&router, session, false));
    let [(owner, keys), (friend, _)] = friends([&lines[0], &lines[1]], [&user, &root]).await;
    let (beds, tasks) = project(&owner, "Beds", "Dig").await;
    share(&owner, beds, "root", &friend).await;
    let space = space_of(&pool, beds).await;
    let before = sealed_under(&pool, &space.to_string()).await;

    let them = me(&root).id;
    let member = format!("{PROJECTS}/{beds}/members/{them}");
    ask(&owner, "DELETE", &member, "", Value::Null).await;
    let added = format!(
        "INSERT INTO sealed_members (accepted_at, space_id, account_id, role)
         VALUES (now(), '{space}', '{them}', 'editor')"
    );
    run(&pool, &added).await;
    let fresh = Engine::open(line(&router, &user, false), me(&user), keys, None).await;
    for engine in [&owner, &fresh.expect("another device")] {
        engine.sync().await.expect("sync");
        assert_eq!(codes(engine).await, ["MEMBER_NEW"]);
        assert!(!has_key(&pool, space, them).await);
    }
    add(&owner, beds, "After the removal").await;
    let after = sealed_under(&pool, &space.to_string()).await;
    assert!(after.iter().any(|kid| !before.contains(kid)));
    friend.sync().await.expect("sync");
    let seen = try_ask(&friend, "GET", &tasks, "", Value::Null).await;
    assert!(!String::from_utf8_lossy(&seen.body).contains("After"));

    // An honest server finishes it, and a new invitation works.
    run(
        &pool,
        &format!("DELETE FROM sealed_members WHERE space_id = '{space}' AND account_id = '{them}'"),
    )
    .await;
    owner.sync().await.expect("read the corrected roster");
    assert_eq!(owner.problems().await, []);
    friend.sync().await.expect("sync");
    share(&owner, beds, "root", &friend).await;
    assert_eq!(titles(&friend, &tasks).await, ["Dig", "After the removal"]);
}

/// The person was in the goal, and the server says that they were also invited to its project.
#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn leaving_a_goal_is_not_undone_by_an_invented_project_invitation(pool: DbPool) {
    let (router, user, root) = raw_sessions_with_storage(pool.clone(), None).await;
    let lines = [&user, &root].map(|session| line(&router, session, false));
    let [(owner, keys), (friend, _)] = friends([&lines[0], &lines[1]], [&user, &root]).await;
    let goal = create(&owner, "/api/v1/goals", json!({"title":"Garden"})).await;
    let beds = json!({"title":"Beds","goalId":goal});
    let beds: Uuid = create(&owner, PROJECTS, beds).await.parse().expect("ID");
    add(&owner, beds, "Dig").await;
    let members = format!("/api/v1/goals/{goal}/members");
    let invite = json!({"account":"root","role":"viewer"});
    ask(&owner, "POST", &members, "", invite.clone()).await;
    let accept = async || {
        friend.sync().await.expect("sync");
        let open = get(&friend, "/api/v1/invitations").await;
        let id = open["items"][0]["id"].as_str().expect("invitation");
        let accept = format!("/api/v1/invitations/{id}/accept");
        ask(&friend, "POST", &accept, "", Value::Null).await;
    };
    accept().await;
    let tasks = format!("{PROJECTS}/{beds}/tasks");
    assert_eq!(titles(&friend, &tasks).await, ["Dig"]);
    owner.sync().await.expect("sync");

    let space = space_of(&pool, beds).await;
    let before = sealed_under(&pool, &space.to_string()).await;
    let them = me(&root).id;
    let added = format!(
        "INSERT INTO sealed_members (accepted_at, space_id, account_id, role)
         VALUES (now(), '{space}', '{them}', 'viewer')"
    );
    run(&pool, &added).await;
    ask(
        &owner,
        "DELETE",
        &format!("{members}/{them}"),
        "",
        Value::Null,
    )
    .await;
    let fresh = Engine::open(line(&router, &user, false), me(&user), keys, None).await;
    for engine in [&owner, &fresh.expect("another device")] {
        engine.sync().await.expect("sync");
        assert_eq!(codes(engine).await, ["MEMBER_NEW"]);
        assert!(!has_key(&pool, space, them).await);
    }
    add(&owner, beds, "After the removal").await;
    let after = sealed_under(&pool, &space.to_string()).await;
    assert!(after.iter().any(|kid| !before.contains(kid)));
    friend.sync().await.expect("sync");
    let seen = try_ask(&friend, "GET", &tasks, "", Value::Null).await;
    assert!(!String::from_utf8_lossy(&seen.body).contains("After"));

    let gone = format!("DELETE FROM sealed_members WHERE space_id = '{space}'");
    run(&pool, &gone).await;
    friend.sync().await.expect("sync");
    ask(&owner, "POST", &members, "", invite).await;
    accept().await;
    owner.sync().await.expect("sync");
    assert_eq!(owner.problems().await, []);
    friend.sync().await.expect("sync");
    assert_eq!(titles(&friend, &tasks).await, ["Dig", "After the removal"]);
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn a_server_cannot_remove_a_private_record(pool: DbPool) {
    let (router, user, _) = raw_sessions_with_storage(pool.clone(), None).await;
    let line = line(&router, &user, false);
    let (owner, keys) = start(&line, &user).await;
    let (space, tasks) = project(&owner, "Diary", "Secret").await;
    owner.sync().await.expect("sync");
    let seen = owner.seen().await;
    let task = get(&owner, &tasks).await["items"][0]["id"].clone();
    let task: Uuid = serde_json::from_value(task).expect("task ID");
    let removal = format!(
        "UPDATE sealed_spaces SET seq = seq + 1 WHERE id = '{space}';
         UPDATE sealed_records SET removed = true, version = version + 1,
           seq = (SELECT seq FROM sealed_spaces WHERE id = '{space}')
         WHERE space_id = '{space}' AND id = '{task}'"
    );
    run(&pool, &removal).await;

    // The device was closed meanwhile, and reads the removal when it opens again.
    let opened = Engine::open(line.clone(), me(&user), keys.clone(), Some(seen)).await;
    let opened = opened.expect("opens");
    assert_eq!(codes(&opened).await, ["WENT_BACK"]);
    for engine in [&opened, &owner] {
        assert_eq!(titles(engine, &tasks).await, ["Secret"]);
        engine.sync().await.expect("sync");
    }
    let restored: bool = sqlx::query_scalar(
        "SELECT NOT removed FROM sealed_records WHERE space_id=$1 AND id=$2 AND kind='work'",
    )
    .bind(space)
    .bind(task)
    .fetch_one(&pool)
    .await
    .expect("the task");
    assert!(restored);

    // The running device tells the person too.
    run(&pool, &removal).await;
    owner.sync().await.expect("sync");
    assert_eq!(codes(&owner).await, ["WENT_BACK"]);
    owner.sync().await.expect("sync");
    let fresh = Engine::open(self::line(&router, &user, false), me(&user), keys, None).await;
    let fresh = fresh.expect("another device");
    assert_eq!(titles(&fresh, &tasks).await, ["Secret"]);
}
