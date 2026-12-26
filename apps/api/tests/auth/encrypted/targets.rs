//! What a shared space is for is the owner's decision, whatever the server says about it.

use std::collections::HashMap;

use uuid::Uuid;

use super::*;
use crate::encrypted::lies::{friends, has_key, project, reply, sealed_in, share, space_of};

const SPACES: &str = "/api/v1/sealed/spaces";

async fn closed(engine: &Engine<Line>) -> Vec<Option<Uuid>> {
    let problems = engine.problems().await.into_iter();
    let closed = problems.filter(|problem| problem.code == "CLOSED");
    closed
        .map(|problem| problem.target.map(|target| target.id))
        .collect()
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn a_new_space_cannot_get_another_target(pool: DbPool) {
    let (router, user, root) = raw_sessions_with_storage(pool.clone(), None).await;
    let lines = [&user, &root].map(|session| line(&router, session, false));
    let [(owner, keys), (_friend, _)] = friends([&lines[0], &lines[1]], [&user, &root]).await;
    let (beds, tasks) = project(&owner, "Beds", "Dig").await;
    let (diary, secrets) = project(&owner, "Diary", "Secret").await;

    // From the first answer about the new space, it is for the diary.
    let us = me(&user).id;
    lines[0].lie.replace(Some(Rc::new(move |path, body| {
        if path == SPACES {
            for info in body["data"]["spaces"].as_array_mut().expect("spaces") {
                if info["id"] != json!(us) {
                    info["target"]["id"] = json!(diary);
                }
            }
        }
    })));
    let members = format!("{PROJECTS}/{beds}/members");
    let invite = json!({"account":"root","role":"viewer"});
    try_ask(&owner, "POST", &members, "", invite).await;
    let space = space_of(&pool, beds).await;
    assert!(has_key(&pool, space, us).await);
    let fresh = Engine::open(line(&router, &user, false), me(&user), keys.clone(), None);
    drop(fresh.await.expect("an honest answer"));
    let lying = Engine::open(lines[0].clone(), me(&user), keys, None).await;
    for device in [&owner, &lying.expect("another device")] {
        // The device stops, or it goes on without the space.
        if device.sync().await.is_ok() {
            assert_eq!(closed(device).await, [Some(beds)]);
            assert_eq!(titles(device, &secrets).await, ["Secret"]);
        }
        assert!(!sealed_in(&pool, space).await.contains(&diary));
    }

    lines[0].lie.replace(None);
    owner.sync().await.expect("sync");
    assert_eq!(owner.problems().await, []);
    assert_eq!(titles(&owner, &tasks).await, ["Dig"]);
    assert_eq!(titles(&owner, &secrets).await, ["Secret"]);
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn an_ended_space_does_not_come_back(pool: DbPool) {
    let (router, user, root) = raw_sessions_with_storage(pool.clone(), None).await;
    let lines = [&user, &root].map(|session| line(&router, session, false));
    let [(owner, keys), (friend, _)] = friends([&lines[0], &lines[1]], [&user, &root]).await;
    let (beds, tasks) = project(&owner, "Beds", "Dig").await;
    share(&owner, beds, "root", &friend).await;
    owner.sync().await.expect("sync");
    let space = space_of(&pool, beds).await;

    // The server keeps everything that a new device reads about the space.
    let kept = Rc::new(RefCell::new(HashMap::new()));
    let copy = line(&router, &user, false);
    let answers = Rc::clone(&kept);
    copy.lie.replace(Some(Rc::new(move |path, body| {
        if path == SPACES || path.contains(&space.to_string()) {
            answers.borrow_mut().insert(path.to_owned(), body.clone());
        }
    })));
    let opened = Engine::open(copy, me(&user), keys.clone(), None).await;
    drop(opened.expect("another device"));
    let group = format!("/api/auth/sharing/groups/{space}");
    let client = Client {
        router: &router,
        token: data(&user, "token"),
    };
    let state = client.get(&group).await.body;
    kept.borrow_mut().insert(group, state);
    let infos = kept.borrow()[SPACES]["data"]["spaces"].clone();
    let infos = infos.as_array().expect("spaces");
    let old = infos.iter().find(|info| info["id"] == json!(space));
    let old = old.expect("the shared space").clone();

    let member = format!("{PROJECTS}/{beds}/members/{}", me(&root).id);
    ask(&owner, "DELETE", &member, "", Value::Null).await;
    owner.sync().await.expect("sync");
    assert_eq!(owner.problems().await, []);

    // Later it offers the space again, with or without what was in it.
    for is_empty in [false, true] {
        let device = line(&router, &user, false);
        let mut old = old.clone();
        if is_empty {
            old["seq"] = json!(0);
        }
        device.lie.replace(Some(Rc::new(move |path, body| {
            if path == SPACES {
                let spaces = body["data"]["spaces"].as_array_mut().expect("spaces");
                spaces.push(old.clone());
            }
        })));
        let sent = Rc::new(RefCell::new(Vec::new()));
        let (calls, answers) = (Rc::clone(&sent), Rc::clone(&kept));
        device.impostor.replace(Some(Rc::new(move |call: &Call| {
            if call.method != "GET" {
                if let Payload::Json(body) = &call.payload {
                    calls.borrow_mut().push(format!("{} {body}", call.path));
                }
                return None;
            }
            let answers = answers.borrow();
            let body = answers.get(&call.path).filter(|_| call.path != SPACES)?;
            Some(reply(200, body))
        })));
        let fresh = Engine::open(device.clone(), me(&user), keys.clone(), None).await;
        let again = Engine::open(device, me(&user), keys.clone(), Some(owner.seen().await)).await;
        for engine in [fresh, again].into_iter().flatten() {
            drop(engine.sync().await);
            let current = get(&engine, &format!("{PROJECTS}/{beds}")).await;
            let revision = data(&current, "revision");
            let secret = json!({"title":"After the removal"});
            try_ask(&engine, "POST", &tasks, revision, secret).await;
            drop(engine.sync().await);
            assert_eq!(closed(&engine).await, [Some(beds)]);
        }
        let sent = sent.borrow();
        assert!(!sent.is_empty());
        let space = space.to_string();
        let to_space =
            |call: &&String| call.starts_with("/api/v1/sealed/") && call.contains(&space);
        assert_eq!(sent.iter().find(to_space), None);
    }
    owner.sync().await.expect("sync");
    assert!(titles(&owner, &tasks).await.contains(&"Dig".to_owned()));
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn a_shared_space_cannot_change_hands(pool: DbPool) {
    let (router, user, root) = raw_sessions_with_storage(pool.clone(), None).await;
    let lines = [&user, &root].map(|session| line(&router, session, false));
    let [(owner, keys), (friend, _)] = friends([&lines[0], &lines[1]], [&user, &root]).await;
    let (beds, _) = project(&owner, "Beds", "Dig").await;
    share(&owner, beds, "root", &friend).await;
    let space = space_of(&pool, beds).await;
    let before = sealed_in(&pool, space).await;
    let them = me(&root).id;
    let lie: Lie = Rc::new(move |path, body| {
        if path == SPACES {
            for info in body["data"]["spaces"].as_array_mut().expect("spaces") {
                if info["id"] == json!(space) {
                    info["owner"]["id"] = json!(them);
                    info["role"] = json!("editor");
                }
            }
        }
    });
    lines[0].lie.replace(Some(lie));
    assert_eq!(code(owner.sync().await), "ENCRYPTION_MIXED_UP");
    let fresh = Engine::open(lines[0].clone(), me(&user), keys, None).await;
    let fresh = fresh.expect("another device opens");
    assert_eq!(closed(&fresh).await, [Some(beds)]);
    assert_eq!(sealed_in(&pool, space).await, before);
}

/// The first device stops after every single request, and another one goes on.
#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn another_device_finishes_an_invitation(pool: DbPool) {
    let (router, user, root) = raw_sessions_with_storage(pool.clone(), None).await;
    let lines = [&user, &root].map(|session| line(&router, session, false));
    let [(owner, keys), (friend, _)] = friends([&lines[0], &lines[1]], [&user, &root]).await;
    let second = line(&router, &user, false);
    let second = Engine::open(second, me(&user), keys, None).await;
    let second = second.expect("another device opens");
    let them = me(&root).id;

    // Every lookup of a person counts, so confirm the key only once.
    let (first, _) = project(&owner, "Pond", "Fish").await;
    share(&owner, first, "root", &friend).await;
    let (next, _) = project(&owner, "Hedge", "Trim").await;
    let mut call = Call {
        method: "POST".to_owned(),
        path: format!("{PROJECTS}/{next}/members"),
        headers: Vec::new(),
        payload: Payload::Json(json!({"account":"root","role":"viewer"}).to_string()),
    };
    let reply = owner.request(call.clone()).await;
    let body: Value = serde_json::from_slice(&reply.body).expect("key prompt");
    crate::device::confirm_contact(&mut call, &body["details"]["key"]);
    // The first device has nothing left to write after nine requests.
    for limit in 0..=9 {
        owner.sync().await.expect("sync");
        let (beds, tasks) = project(&owner, "Beds", "Dig").await;
        call.path = format!("{PROJECTS}/{beds}/members");
        lines[0].left.set(Some(limit));
        let reply = owner.request(call.clone()).await;
        assert_eq!(reply.is_success(), limit == 9, "{limit}");
        lines[0].left.set(None);

        second.sync().await.expect("sync");
        // Only the first device knew whom the person meant, so this one asks.
        for problem in second.problems().await {
            assert_eq!((problem.code, problem.account), ("MEMBER_NEW", Some(them)));
            let key = second.key_of(them).await.expect("key").expect("key");
            let admitted = second.admit(beds, them, &key.code, true).await;
            admitted.expect("the owner lets them in");
        }
        friend.sync().await.expect("sync");
        let mut open = get(&friend, "/api/v1/invitations").await;
        if open["total"] == 0 {
            let reply = second.request(call.clone()).await;
            assert!(reply.is_success(), "{limit} {:?}", reply.code());
            friend.sync().await.expect("sync");
            open = get(&friend, "/api/v1/invitations").await;
        }
        let id = open["items"][0]["id"].as_str().expect("invitation");
        let accept = format!("/api/v1/invitations/{id}/accept");
        ask(&friend, "POST", &accept, "", Value::Null).await;
        assert_eq!(titles(&friend, &tasks).await, ["Dig"]);
        for engine in [&owner, &second] {
            engine.sync().await.expect("sync");
            assert_eq!(engine.problems().await, []);
        }
    }
}
