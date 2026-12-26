//! What a shared space is for is the owner's decision, whatever the server says about it.

use std::collections::HashMap;

use uuid::Uuid;

use super::*;
use crate::encrypted::lies::{
    friends, has_key, private_friends, project, reply, sealed_in, share, space_of,
};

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

/// A second private device can recover an interrupted invitation, with its own confirmation.
#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn another_device_finishes_an_invitation(pool: DbPool) {
    let (router, user, root) = raw_sessions_with_storage(pool.clone(), None).await;
    let lines = [&user, &root].map(|session| line(&router, session, false));
    let [(owner, keys), (friend, _)] =
        private_friends([&lines[0], &lines[1]], [&user, &root]).await;
    let second = Engine::open(line(&router, &user, false), me(&user), keys, None)
        .await
        .expect("another device opens the private vault");
    let them = me(&root).id;
    let (first, original) = project(&owner, "Pond", "Fish").await;
    share(&owner, first, "root", &friend).await;
    let invitation = json!({"account":"root","role":"viewer"});

    for interruption in [
        InvitationInterruption::Request,
        InvitationInterruption::Answer,
    ] {
        let (beds, tasks) = project(&owner, "Beds", "Dig").await;
        let members = format!("{PROJECTS}/{beds}/members");
        let confirmed = confirm_private_invitation(&owner, &members, &invitation).await;
        interrupt_membership_invite(&owner, &lines[0], confirmed, them, interruption).await;
        let interrupted_space = space_of(&pool, beds).await;

        second
            .sync()
            .await
            .expect("read the interrupted invitation");
        friend
            .sync()
            .await
            .expect("check access before confirmation");
        assert_eq!(titles(&friend, &original).await, ["Fish"]);
        assert_eq!(
            try_ask(&friend, "GET", &tasks, "", Value::Null)
                .await
                .status,
            404
        );
        assert!(!has_key(&pool, interrupted_space, them).await);
        match interruption {
            InvitationInterruption::Request => {
                assert!(second.problems().await.is_empty());
                assert_eq!(get(&friend, "/api/v1/invitations").await["total"], 0);
                let confirmed = confirm_private_invitation(&second, &members, &invitation).await;
                let reply = second.request(confirmed).await;
                assert!(reply.is_success(), "{:?}", reply.code());
            }
            InvitationInterruption::Answer => {
                let problems = second.problems().await;
                let [problem] = problems.as_slice() else {
                    panic!("expected one pending confirmation: {problems:?}");
                };
                assert_eq!((problem.code, problem.account), ("MEMBER_NEW", Some(them)));
                assert_eq!(problem.target.map(|target| target.id), Some(beds));
                let key = second.key_of(them).await.expect("key").expect("contact");
                second
                    .admit(beds, them, &key.code, true)
                    .await
                    .expect("the owner confirms");
            }
        }
        friend.sync().await.expect("find the confirmed invitation");
        let open = get(&friend, "/api/v1/invitations").await;
        assert_eq!(open["total"], 1);
        let pending = &open["items"][0];
        assert_eq!(pending["title"], "Beds");
        assert_eq!(pending["kind"], "project");
        assert_eq!(pending["role"], "viewer");
        let invitation_id = pending["id"].as_str().expect("invitation ID");
        let space = space_of(&pool, beds).await;
        // An undelivered invite leaves an empty group that the next sync can retire.
        match interruption {
            InvitationInterruption::Request => assert_ne!(space, interrupted_space),
            InvitationInterruption::Answer => assert_eq!(space, interrupted_space),
        }
        assert_eq!(invitation_id, space.to_string());
        let accept = format!("/api/v1/invitations/{invitation_id}/accept");
        ask(&friend, "POST", &accept, "", Value::Null).await;
        // Joining the project and taking its RSAuth seat are separate operations.
        second
            .sync()
            .await
            .expect("finish provisioning the accepted invitation");
        friend
            .sync()
            .await
            .expect("take the provisioned group seat");
        assert!(has_key(&pool, space, them).await);
        let copied = get(&friend, &format!("{PROJECTS}/{beds}")).await;
        assert_eq!(data(&copied, "title"), "Beds");
        assert_eq!(titles(&friend, &tasks).await, ["Dig"]);
        assert_eq!(titles(&friend, &original).await, ["Fish"]);
        for engine in [&owner, &second] {
            engine.sync().await.expect("sync");
            assert_eq!(engine.problems().await, []);
        }
    }
}
