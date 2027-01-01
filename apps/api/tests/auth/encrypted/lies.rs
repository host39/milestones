//! What a server that somebody took over can answer, and what a device does with it.

use milestones_client::Seen;
use rsauth::vault::{Identity, OsRandom, Sharing, Trust, VaultError};
use uuid::Uuid;

use super::*;

pub async fn run(pool: &DbPool, statement: &str) {
    sqlx::raw_sql(sqlx::AssertSqlSafe(statement.to_owned()))
        .execute(pool)
        .await
        .expect(statement);
}

/// Two people with encryption who accepted each other's keys.
pub async fn friends(lines: [&Line; 2], sessions: [&Value; 2]) -> [(Engine<Line>, Keys); 2] {
    let first = start(lines[0], sessions[0]).await;
    let second = start(lines[1], sessions[1]).await;
    verify_friends(first, second).await
}

pub(super) async fn private_friends(
    lines: [&Line; 2],
    sessions: [&Value; 2],
) -> [(Engine<Line>, Keys); 2] {
    let first = start_private(lines[0], sessions[0]).await;
    let second = start_private(lines[1], sessions[1]).await;
    verify_friends(first, second).await
}

async fn verify_friends(
    first: (Engine<Line>, Keys),
    second: (Engine<Line>, Keys),
) -> [(Engine<Line>, Keys); 2] {
    for (engine, id) in [
        (&first.0, second.0.account()),
        (&second.0, first.0.account()),
    ] {
        let key = engine.key_of(id).await.expect("key").expect("key");
        let accepted = engine.accept_key(id, &key.code, true).await;
        accepted.expect("accepted");
    }
    [first, second]
}

/// A project with a task, and the path of its tasks.
pub async fn project(engine: &Engine<Line>, title: &str, task: &str) -> (Uuid, String) {
    let id = create(engine, PROJECTS, json!({ "title": title })).await;
    let tasks = format!("{PROJECTS}/{id}/tasks");
    ask(engine, "POST", &tasks, "1", json!({ "title": task })).await;
    (id.parse().expect("ID"), tasks)
}

pub async fn share(owner: &Engine<Line>, project: Uuid, name: &str, member: &Engine<Line>) {
    let members = format!("{PROJECTS}/{project}/members");
    let invite = json!({"account":name,"role":"editor"});
    ask(owner, "POST", &members, "", invite).await;
    member.sync().await.expect("sync");
    let open = get(member, "/api/v1/invitations").await;
    let id = open["items"][0]["id"].as_str().expect("invitation");
    let accept = format!("/api/v1/invitations/{id}/accept");
    ask(member, "POST", &accept, "", Value::Null).await;
}

pub async fn space_of(pool: &DbPool, project: Uuid) -> Uuid {
    sqlx::query_scalar("SELECT id FROM sealed_spaces WHERE record_id=$1")
        .bind(project)
        .fetch_one(pool)
        .await
        .expect("a shared project")
}

/// Everything that is sealed for the people of a space.
pub async fn sealed_in(pool: &DbPool, space: Uuid) -> Vec<Uuid> {
    sqlx::query_scalar("SELECT id FROM sealed_records WHERE space_id=$1 AND NOT removed")
        .bind(space)
        .fetch_all(pool)
        .await
        .expect("sealed records")
}

pub async fn has_key(pool: &DbPool, space: Uuid, account: Uuid) -> bool {
    let grants = "SELECT count(*) FROM auth.sharing_members WHERE group_id=$1 AND user_id=$2";
    let count: i64 = sqlx::query_scalar(grants)
        .bind(space)
        .bind(account)
        .fetch_one(pool)
        .await
        .expect("grants");
    count > 0
}

/// Makes the space `space` of an answer be about `project`.
pub fn claims(space: Uuid, project: Uuid) -> Lie {
    Rc::new(move |path, body| {
        if path != "/api/v1/sealed/spaces" {
            return;
        }
        for info in body["data"]["spaces"].as_array_mut().expect("spaces") {
            if info["id"] == json!(space) {
                info["target"]["id"] = json!(project);
            }
        }
    })
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn a_sealed_read_must_reach_the_listed_position(pool: DbPool) {
    let (router, user, _) = raw_sessions_with_storage(pool, None).await;
    let writing = line(&router, &user, false);
    let reading = line(&router, &user, false);
    let (writer, keys) = start(&writing, &user).await;
    let project = create(&writer, PROJECTS, json!({"title":"Before"})).await;
    let path = format!("{PROJECTS}/{project}");
    let reader = Engine::open(reading.clone(), me(&user), keys, None)
        .await
        .expect("open before the writes");
    let account = reader.account();
    let kept = reading.kept(account).await;
    ask(&writer, "PATCH", &path, "1", json!({"title":"Changed"})).await;
    ask(&writer, "PATCH", &path, "2", json!({"title":"Latest"})).await;

    reading.lie.replace(Some(Rc::new(move |path, body| {
        if path == "/api/v1/sealed/records" {
            body["items"] = json!([]);
        }
    })));
    assert_eq!(code(reader.sync().await), "TEMPORARILY_UNAVAILABLE");
    assert_eq!(reading.kept(account).await, kept);
    assert_eq!(data(&get(&reader, &path).await, "title"), "Before");

    reading.lie.replace(Some(Rc::new(move |path, body| {
        if path == "/api/v1/sealed/spaces" {
            let space = &mut body["data"]["spaces"][0];
            assert_eq!(space["id"], json!(account));
            let seq = space["seq"].as_i64().expect("space sequence");
            space["seq"] = json!(seq - 1);
        }
    })));
    reader
        .sync()
        .await
        .expect("the latest row passes the listed position");
    assert_eq!(data(&get(&reader, &path).await, "title"), "Latest");
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn a_records_page_rejects_backward_positions_and_unrequested_spaces(pool: DbPool) {
    let (router, user, _) = raw_sessions_with_storage(pool, None).await;
    let writing = line(&router, &user, false);
    let reading = line(&router, &user, false);
    let (writer, keys) = start(&writing, &user).await;
    let reader = Engine::open(reading.clone(), me(&user), keys, None)
        .await
        .unwrap();
    create(&writer, PROJECTS, json!({"title":"Garden"})).await;
    for wrong in ["unrequested space", "repeated space", "repeated position"] {
        let previous = RefCell::new(None::<Value>);
        reading.lie.replace(Some(Rc::new(move |path, body| {
            if path == "/api/v1/sealed/spaces" && wrong == "repeated position" {
                let own = &mut body["data"]["spaces"][0];
                own["seq"] = json!(own["seq"].as_i64().unwrap() + 1);
            }
            if path != "/api/v1/sealed/records" {
                return;
            }
            match wrong {
                "unrequested space" => body["items"][0]["spaceId"] = json!(Uuid::now_v7()),
                "repeated space" => {
                    let copy = body["items"][0].clone();
                    body["items"].as_array_mut().unwrap().push(copy);
                }
                _ => {
                    let mut previous = previous.borrow_mut();
                    if let Some(page) = &*previous {
                        *body = page.clone();
                    } else {
                        *previous = Some(body.clone());
                    }
                }
            }
        })));
        let result = tokio::time::timeout(std::time::Duration::from_secs(5), reader.sync())
            .await
            .expect("invalid pages cannot keep sync running");
        assert!(
            matches!(result, Err(Fault::Answer(_))),
            "{wrong}: {result:?}"
        );
    }
    reading.lie.replace(None);
    reader.sync().await.unwrap();
    assert_eq!(titles(&reader, PROJECTS).await, ["Garden"]);
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn a_declined_cache_page_cannot_hide_an_earlier_record_after_restart(pool: DbPool) {
    let (router, user, _) = raw_sessions_with_storage(pool, None).await;
    let writing = line(&router, &user, false);
    let reading = line(&router, &user, false);
    let (writer, keys) = start(&writing, &user).await;
    create(&writer, PROJECTS, json!({"title":"First"})).await;
    let reader = Engine::open(reading.clone(), me(&user), keys.clone(), None)
        .await
        .expect("open before the cache failure");
    let account = reader.account();
    let kept = reading.kept(account).await;
    assert!(!kept.is_empty());

    create(&writer, PROJECTS, json!({"title":"Uncached"})).await;
    reading.refuse_cache_once.set(true);
    reader.sync().await.expect("read without writing the cache");
    assert!(!reading.refuse_cache_once.get());
    create(&writer, PROJECTS, json!({"title":"Last"})).await;
    reader.sync().await.expect("read another page");
    assert!(
        reading.kept(account).await == kept,
        "the saved prefix must stop before the gap"
    );

    let reopened = Engine::open(reading, me(&user), keys, Some(reader.seen().await))
        .await
        .expect("resume from the last saved page");
    let mut visible = titles(&reopened, PROJECTS).await;
    visible.sort();
    assert_eq!(visible, ["First", "Last", "Uncached"]);
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn an_invalid_invitee_key_leaves_other_work_and_removal_available(pool: DbPool) {
    let (router, user, root) = raw_sessions_with_storage(pool, None).await;
    let lines = [&user, &root].map(|session| line(&router, session, false));
    let [(owner, keys), (_viewer, _)] = friends([&lines[0], &lines[1]], [&user, &root]).await;
    let (_, private) = project(&owner, "Diary", "Secret").await;
    let (beds, shared) = project(&owner, "Beds", "Dig").await;
    let members = format!("{PROJECTS}/{beds}/members");
    let invite = json!({"account":"root","role":"viewer"});
    ask(&owner, "POST", &members, "", invite).await;
    let them = me(&root).id;
    let invalid: Lie = Rc::new(move |url, body| {
        if url == "/api/auth/sharing/people" {
            body["items"][0]["publicKey"]["encryption"] = json!("invalid");
        }
    });
    let mut last = None;
    for (device, seen) in [
        (lines[0].clone(), Some(owner.seen().await)),
        (line(&router, &user, false), None),
    ] {
        device.lie.replace(Some(invalid.clone()));
        let opened = Engine::open(device, me(&user), keys.clone(), seen)
            .await
            .expect("opens");
        assert_eq!(titles(&opened, &private).await, ["Secret"]);
        assert_eq!(titles(&opened, &shared).await, ["Dig"]);
        assert!(opened.key_of(them).await.is_err());
        assert!(opened.problems().await.is_empty());
        last = Some(opened);
    }
    let opened = last.expect("new device");
    ask(
        &opened,
        "DELETE",
        &format!("{members}/{them}"),
        "",
        Value::Null,
    )
    .await;
    opened.sync().await.expect("sync");
    assert!(opened.problems().await.is_empty());
    assert_eq!(titles(&opened, &shared).await, ["Dig"]);
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn a_known_key_still_needs_confirmation_under_the_requested_name(pool: DbPool) {
    let (router, user, root) = raw_sessions_with_storage(pool.clone(), None).await;
    let observer = crate::register(&router, "observer", None).await;
    let lines = [&user, &root, &observer].map(|session| line(&router, session, false));
    let [(owner, keys), (friend, _)] =
        private_friends([&lines[0], &lines[1]], [&user, &root]).await;
    let (_observer, _) = start(&lines[2], &observer).await;
    let (beds, _) = project(&owner, "Beds", "Dig").await;
    share(&owner, beds, "root", &friend).await;
    let (diary, _) = project(&owner, "Diary", "Secret").await;

    // A different device must recover the first confirmed name from the owner's sealed data.
    let second = line(&router, &user, false);
    let owner = Engine::open(second.clone(), me(&user), keys, None)
        .await
        .expect("opens");
    let known = me(&root).id;
    let checked = owner.key_of(known).await.expect("key").expect("contact");
    second.lie.replace(Some(Rc::new(move |path, body| {
        if path == "/api/v1/sealed/people" {
            body["data"]["id"] = json!(known);
        }
    })));
    let mut call = Call {
        method: "POST".to_owned(),
        path: format!("{PROJECTS}/{diary}/members"),
        headers: Vec::new(),
        payload: Payload::Json(json!({"account":"observer","role":"viewer"}).to_string()),
    };
    let reply = owner.request(call.clone()).await;
    assert_eq!(reply.code(), Some("KEY_CONFIRM"));
    let body: Value = serde_json::from_slice(&reply.body).expect("key prompt");
    let key = &body["details"]["key"];
    assert_eq!(key["account"], json!(known));
    assert_eq!(key["code"], checked.code.as_str());
    assert_eq!(key["contact"], json!({"name":"observer","saved":"root"}));
    crate::device::confirm_contact(&mut call, key);

    // The lookup changes again between displaying the code and confirming it.
    second.lie.replace(None);
    assert_eq!(owner.request(call).await.code(), Some("KEY_NEW"));
    let created: bool =
        sqlx::query_scalar("SELECT EXISTS (SELECT FROM sealed_spaces WHERE record_id=$1)")
            .bind(diary)
            .fetch_one(&pool)
            .await
            .expect("space");
    assert!(!created);
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn a_server_cannot_let_somebody_in(pool: DbPool) {
    let (router, user, root) = raw_sessions_with_storage(pool.clone(), None).await;
    let observer = crate::register(&router, "observer", None).await;
    let lines = [&user, &root, &observer].map(|session| line(&router, session, false));
    let [(owner, _), (friend, _)] = friends([&lines[0], &lines[1]], [&user, &root]).await;
    let (other, _) = start(&lines[2], &observer).await;
    let key = owner
        .key_of(me(&observer).id)
        .await
        .expect("key")
        .expect("key");
    let accepted = owner.accept_key(me(&observer).id, &key.code, true).await;
    accepted.expect("accepted");
    let key = other.key_of(me(&user).id).await.expect("key").expect("key");
    let accepted = other.accept_key(me(&user).id, &key.code, true).await;
    accepted.expect("accepted");
    let (beds, _) = project(&owner, "Beds", "Dig").await;
    let (diary, _) = project(&owner, "Diary", "Secret").await;
    share(&owner, beds, "root", &friend).await;
    share(&owner, diary, "observer", &other).await;

    let space = space_of(&pool, diary).await;
    let them = me(&root).id;
    let added = format!(
        "INSERT INTO sealed_members (accepted_at, space_id, account_id, role)
         VALUES (now(), '{space}', '{them}', 'viewer')"
    );
    run(&pool, &added).await;
    owner.sync().await.expect("sync");
    let problems = owner.problems().await;
    assert_eq!(problems.len(), 1, "{problems:?}");
    assert_eq!(
        (problems[0].code, problems[0].title.as_deref()),
        ("MEMBER_NEW", Some("Diary"))
    );
    assert!(!has_key(&pool, space, them).await);

    // The owner may have invited them with a device that broke.
    let key = owner.key_of(them).await.expect("key").expect("key");
    let admitted = owner.admit(diary, them, &key.code, true).await;
    admitted.expect("the owner lets them in");
    assert_eq!(owner.problems().await, []);
    assert!(has_key(&pool, space, them).await);
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn a_shared_space_cannot_take_what_is_private(pool: DbPool) {
    let (router, user, root) = raw_sessions_with_storage(pool.clone(), None).await;
    let lines = [&user, &root].map(|session| line(&router, session, false));
    let [(owner, keys), (friend, _)] = friends([&lines[0], &lines[1]], [&user, &root]).await;
    let (theirs, _) = project(&friend, "Pond", "Fish").await;
    share(&friend, theirs, "gardener", &owner).await;
    let (diary, secrets) = project(&owner, "Diary", "Secret").await;

    // A project of somebody else in the place of a private one.
    let space = space_of(&pool, theirs).await;
    let before = sealed_in(&pool, space).await;
    lines[0].lie.replace(Some(claims(space, diary)));
    let fresh = Engine::open(lines[0].clone(), me(&user), keys.clone(), None).await;
    assert_eq!(code(fresh), "ENCRYPTION_MIXED_UP");
    assert_eq!(code(owner.sync().await), "ENCRYPTION_MIXED_UP");
    assert_eq!(sealed_in(&pool, space).await, before);
    lines[0].lie.replace(None);
    owner.sync().await.expect("sync");
    assert_eq!(owner.problems().await, []);
    let fresh = Engine::open(lines[0].clone(), me(&user), keys, None)
        .await
        .expect("another device opens");
    for device in [&owner, &fresh] {
        device.sync().await.expect("sync");
        let revision = data(
            &get(device, &format!("{PROJECTS}/{diary}")).await,
            "revision",
        )
        .to_owned();
        ask(device, "POST", &secrets, &revision, json!({"title":"More"})).await;
        assert_eq!(sealed_in(&pool, space).await, before);
    }
    owner.sync().await.expect("sync");
    assert_eq!(titles(&owner, &secrets).await, ["Secret", "More", "More"]);

    // The same with a project of the owner that somebody else can open. Its space ends.
    let (beds, tasks) = project(&owner, "Beds", "Dig").await;
    share(&owner, beds, "root", &friend).await;
    let space = space_of(&pool, beds).await;
    lines[0].lie.replace(Some(claims(space, diary)));
    // The server goes on lying, so the device does not get far.
    drop(owner.sync().await);
    assert!(!sealed_in(&pool, space).await.contains(&diary));
    lines[0].lie.replace(None);
    owner.sync().await.expect("sync");
    assert_eq!(titles(&owner, &tasks).await, ["Dig"]);
    assert_eq!(titles(&owner, &secrets).await, ["Secret", "More", "More"]);

    // Private things in the name of somebody else.
    lines[0].lie.replace(Some(Rc::new(|path, body| {
        if path == "/api/v1/sealed/spaces" {
            body["data"]["spaces"][0]["owner"]["id"] = json!(Uuid::now_v7());
        }
    })));
    assert_eq!(code(owner.sync().await), "ENCRYPTION_MIXED_UP");
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn a_shared_space_cannot_take_what_another_one_has(pool: DbPool) {
    let (router, user, root) = raw_sessions_with_storage(pool.clone(), None).await;
    let lines = [&user, &root].map(|session| line(&router, session, false));
    let [(owner, _), (friend, keys)] = friends([&lines[0], &lines[1]], [&user, &root]).await;
    let (beds, _) = project(&owner, "Beds", "Dig").await;
    let (diary, secrets) = project(&owner, "Diary", "Secret").await;
    share(&owner, beds, "root", &friend).await;
    share(&owner, diary, "root", &friend).await;
    let [open, closed] = [space_of(&pool, beds).await, space_of(&pool, diary).await];
    let before = sealed_in(&pool, open).await;

    // Other people may be in the first project, and not in the second.
    let [first, second] = [claims(open, diary), claims(closed, beds)];
    let swap: Lie = Rc::new(move |path, body| {
        first(path, body);
        second(path, body);
    });
    for lie in [claims(open, diary), swap] {
        lines[1].lie.replace(Some(lie));
        let fresh = Engine::open(lines[1].clone(), me(&root), keys.clone(), None).await;
        assert_eq!(code(fresh), "ENCRYPTION_MIXED_UP");
        assert_eq!(code(friend.sync().await), "ENCRYPTION_MIXED_UP");
        let refused = try_ask(&friend, "POST", &secrets, "1", json!({"title":"More"})).await;
        assert_eq!(refused.code(), Some("ENCRYPTION_MIXED_UP"));
        assert_eq!(sealed_in(&pool, open).await, before);
    }
    lines[1].lie.replace(None);
    friend.sync().await.expect("sync");
    assert_eq!(friend.problems().await, []);
    let titles = titles(&friend, &secrets).await;
    assert!(titles.iter().any(|title| title == "Secret"));
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn editors_do_not_add_work_to_a_task_after_it_leaves_their_project(pool: DbPool) {
    let (_folder, files) = storage(&pool).await;
    let (router, user, root) = raw_sessions_with_storage(pool, Some((files, 1 << 20))).await;
    let lines = [&user, &root].map(|session| line(&router, session, false));
    let [(owner, _), (editor, keys)] = friends([&lines[0], &lines[1]], [&user, &root]).await;
    let (shared, tasks) = project(&owner, "Garden", "Before").await;
    let private = create(&owner, PROJECTS, json!({"title":"Diary"})).await;
    let label = create(
        &owner,
        "/api/v1/labels",
        json!({"name":"Check","projectId":shared,"color":[1,2,3]}),
    )
    .await;
    share(&owner, shared, "root", &editor).await;
    let list = get(&editor, &tasks).await;
    let id = list["items"][0]["id"].as_str().expect("task");
    let path = format!("{tasks}/{id}");
    let thread = format!("{path}/comments");
    let snapshot = get(&owner, &path).await;
    // The owner has not refreshed since this successful comment.
    ask(
        &editor,
        "POST",
        &thread,
        "",
        json!({"body":"Before the move"}),
    )
    .await;
    let file_device = Engine::open(line(&router, &root, false), me(&root), keys.clone(), None)
        .await
        .expect("file editor");
    let label_device = Engine::open(line(&router, &root, false), me(&root), keys, None)
        .await
        .expect("label editor");
    ask(
        &owner,
        "POST",
        &format!("{path}/move"),
        data(&snapshot, "revision"),
        json!({"projectId":private}),
    )
    .await;

    // All three editors still see the task at its former address.
    let comment = try_ask(
        &editor,
        "POST",
        &thread,
        "",
        json!({"body":"Unsaved draft"}),
    )
    .await;
    let attachment = file_device
        .upload(
            &format!("{path}/attachments"),
            "notes.txt",
            "text/plain",
            b"Notes",
        )
        .await;
    let assigned = try_ask(
        &label_device,
        "POST",
        &format!("{path}/label-assignments"),
        "",
        json!({"labelId":label}),
    )
    .await;
    for reply in [comment, attachment, assigned] {
        assert_eq!(reply.status, 404, "{:?}", reply.code());
    }

    let moved = format!("{PROJECTS}/{private}/tasks/{id}");
    for device in [&editor, &file_device, &label_device] {
        device.sync().await.expect("updated");
        assert!(titles(device, &tasks).await.is_empty());
        assert_eq!(
            try_ask(device, "GET", &moved, "", Value::Null).await.status,
            404
        );
        assert!(device.problems().await.is_empty());
    }
    owner.sync().await.expect("owner");
    assert!(owner.problems().await.is_empty());
    let saved = get(&owner, &format!("{moved}/comments")).await;
    assert_eq!(saved["total"], 1);
    assert_eq!(saved["items"][0]["body"], "Before the move");
    for resource in ["attachments", "label-assignments"] {
        assert_eq!(
            get(&owner, &format!("{moved}/{resource}")).await["total"],
            0
        );
    }
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn a_failed_key_request_does_not_replace_a_newer_shared_edit(pool: DbPool) {
    let (router, user, root) = raw_sessions_with_storage(pool.clone(), None).await;
    let observer = crate::register(&router, "observer", None).await;
    let lines = [&user, &root, &observer].map(|session| line(&router, session, false));
    let [(owner, keys), (member, _)] = friends([&lines[0], &lines[1]], [&user, &root]).await;
    let (other, _) = start(&lines[2], &observer).await;
    for (device, account) in [(&owner, &observer), (&other, &user)] {
        let id = me(account).id;
        let key = device.key_of(id).await.unwrap().unwrap();
        device.accept_key(id, &key.code, true).await.unwrap();
    }

    let (project, tasks) = project(&owner, "Garden", "Before").await;
    share(&owner, project, "root", &member).await;
    share(&owner, project, "observer", &other).await;
    let second_line = line(&router, &user, false);
    let second = Engine::open(second_line.clone(), me(&user), keys, None)
        .await
        .unwrap();
    assert_eq!(titles(&second, &tasks).await, ["Before"]);

    let removed = format!("{PROJECTS}/{project}/members/{}", me(&observer).id);
    ask(&owner, "DELETE", &removed, "", Value::Null).await;
    let own_tasks = get(&owner, &tasks).await;
    let id = own_tasks["items"][0]["id"].as_str().unwrap();
    let path = format!("{tasks}/{id}");
    let item = get(&owner, &path).await;
    let revision = data(&item, "revision");
    ask(&owner, "PATCH", &path, revision, json!({"title":"After"})).await;

    second_line
        .unavailable_once
        .replace(Some(("/api/auth/sharing/groups?".to_owned(), 503)));
    assert_eq!(
        second.sync().await.unwrap_err().code(),
        "TEMPORARILY_UNAVAILABLE"
    );
    assert!(second_line.unavailable_once.borrow().is_none());
    second.sync().await.unwrap();
    member.sync().await.unwrap();
    owner.sync().await.unwrap();
    for device in [&owner, &second, &member] {
        assert_eq!(titles(device, &tasks).await, ["After"]);
    }
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn an_owner_can_retry_a_contact_lookup_or_remove_the_member_during_an_outage(pool: DbPool) {
    let (router, user, root) = raw_sessions_with_storage(pool, None).await;
    let lines = [&user, &root].map(|session| line(&router, session, false));
    let [(owner, keys), (member, _)] = friends([&lines[0], &lines[1]], [&user, &root]).await;
    let (diary, private) = project(&owner, "Diary", "Personal").await;
    let (garden, shared) = project(&owner, "Garden", "Prepare").await;
    let (trip, healthy) = project(&member, "Travel", "Pack").await;
    share(&owner, garden, "root", &member).await;
    share(&member, trip, &me(&user).username, &owner).await;
    owner.sync().await.expect("cache both shares");
    let seen = owner.seen().await;
    drop(owner);

    // Keep just the member's public key lookup unavailable through startup and retries.
    let person = me(&root).id;
    let outage = |status, code: &'static str| -> Impostor {
        Rc::new(move |call| {
            (call.method == "POST" && call.path == "/api/auth/sharing/people")
                .then(|| reply(status, &json!({"code":code})))
        })
    };
    lines[0]
        .impostor
        .replace(Some(outage(503, "TEMPORARILY_UNAVAILABLE")));
    let restarted = Engine::open(lines[0].clone(), me(&user), keys.clone(), Some(seen))
        .await
        .expect("reopen during outage");
    let phone = line(&router, &user, false);
    phone.impostor.replace(Some(outage(429, "RATE_LIMITED")));
    let fresh = Engine::open(phone.clone(), me(&user), keys, None)
        .await
        .expect("open during rate limit");
    for (device, error) in [
        (&restarted, "TEMPORARILY_UNAVAILABLE"),
        (&fresh, "RATE_LIMITED"),
    ] {
        assert_eq!(
            device
                .key_of(person)
                .await
                .expect_err("directory unavailable")
                .code(),
            error
        );
        assert!(device.problems().await.is_empty());
        assert_eq!(titles(device, &shared).await, ["Prepare"]);
        assert_eq!(titles(device, &healthy).await, ["Pack"]);
        assert_eq!(titles(device, &private).await, ["Personal"]);
    }

    let header = get(&restarted, &format!("{PROJECTS}/{garden}")).await;
    let revision = data(&header, "revision");
    // Already granted people still have a signed group, so writes continue.
    ask(
        &restarted,
        "POST",
        &shared,
        revision,
        json!({"title":"Wait"}),
    )
    .await;
    for (id, tasks, name) in [(diary, &private, "Write"), (trip, &healthy, "Leave")] {
        let current = get(&restarted, &format!("{PROJECTS}/{id}")).await;
        ask(
            &restarted,
            "POST",
            tasks,
            data(&current, "revision"),
            json!({"title":name}),
        )
        .await;
    }
    member.sync().await.expect("no seat was removed");
    assert_eq!(titles(&member, &shared).await, ["Prepare", "Wait"]);
    assert_eq!(titles(&member, &healthy).await, ["Pack", "Leave"]);

    phone.impostor.replace(None);
    fresh.sync().await.expect("read the new task");
    assert!(
        fresh
            .key_of(person)
            .await
            .expect("retry the lookup")
            .is_some()
    );
    let header = get(&fresh, &format!("{PROJECTS}/{garden}")).await;
    let revision = data(&header, "revision");
    assert!(fresh.problems().await.is_empty());
    assert_eq!(titles(&fresh, &private).await, ["Personal", "Write"]);
    ask(&fresh, "POST", &shared, revision, json!({"title":"Plant"})).await;
    member.sync().await.expect("read work after retry");
    assert_eq!(titles(&member, &shared).await, ["Prepare", "Wait", "Plant"]);

    // The first device still cannot reach the contact. People must stay usable.
    restarted.sync().await.expect("read the new task");
    let members = format!("{PROJECTS}/{garden}/members");
    assert_eq!(get(&restarted, &members).await["total"], 2);
    ask(
        &restarted,
        "DELETE",
        &format!("{members}/{person}"),
        "",
        Value::Null,
    )
    .await;
    restarted.sync().await.expect("finish removal");
    assert!(restarted.problems().await.is_empty());
    assert_eq!(
        titles(&restarted, &shared).await,
        ["Prepare", "Wait", "Plant"]
    );
    member.sync().await.expect("removed");
    assert_eq!(
        try_ask(&member, "GET", &shared, "", Value::Null)
            .await
            .status,
        404
    );
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn a_guest_reads_a_rotation_between_groups_and_records_in_one_sync(pool: DbPool) {
    let (router, user, root) = raw_sessions_with_storage(pool, None).await;
    let observer = crate::register(&router, "observer", None).await;
    let lines = [&user, &root, &observer].map(|session| line(&router, session, false));
    let [owner, (member, _)] = friends([&lines[0], &lines[1]], [&user, &root]).await;
    let [(owner, _), (other, _)] = verify_friends(owner, start(&lines[2], &observer).await).await;
    let (garden, tasks) = project(&owner, "Garden", "Before").await;
    share(&owner, garden, "root", &member).await;
    share(&owner, garden, "observer", &other).await;
    member.sync().await.expect("both people joined");
    assert_eq!(titles(&member, &tasks).await, ["Before"]);

    // The first group page finished just before the owner rotated the key.
    let snapshot = Rc::new(RefCell::new(None));
    let saved = Rc::clone(&snapshot);
    lines[1].lie.replace(Some(Rc::new(move |path, body| {
        if path.starts_with("/api/auth/sharing/groups?") {
            saved.replace(Some((path.to_owned(), body.clone())));
        }
    })));
    member.sync().await.expect("read a quiet round");
    let (query, page) = snapshot.take().expect("group page");
    let garden_path = format!("{PROJECTS}/{garden}");
    let remove = format!("{garden_path}/members/{}", other.account());
    ask(&owner, "DELETE", &remove, "", Value::Null).await;
    let header = get(&owner, &garden_path).await;
    ask(
        &owner,
        "POST",
        &tasks,
        data(&header, "revision"),
        json!({"title":"After"}),
    )
    .await;

    let rounds = Rc::new(Cell::new(0));
    let count = Rc::clone(&rounds);
    lines[1].lie.replace(Some(Rc::new(move |path, body| {
        if path.starts_with("/api/auth/sharing/groups?") {
            count.set(count.get() + 1);
            if count.get() == 1 {
                assert_eq!(path, query);
                *body = page.clone();
            }
        }
    })));
    member
        .sync()
        .await
        .expect("refresh the group during this pull");
    assert_eq!(rounds.get(), 2);
    assert!(member.problems().await.is_empty());
    assert_eq!(titles(&member, &tasks).await, ["Before", "After"]);
    other.sync().await.expect("membership removed");
    assert_eq!(
        try_ask(&other, "GET", &tasks, "", Value::Null).await.status,
        404
    );
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn a_guest_read_can_retry_without_hiding_private_or_other_shared_work(pool: DbPool) {
    let (router, user, root) = raw_sessions_with_storage(pool.clone(), None).await;
    let lines = [&user, &root].map(|session| line(&router, session, false));
    let [(owner, _), (member, keys)] = friends([&lines[0], &lines[1]], [&user, &root]).await;
    let (garden, shared) = project(&owner, "Garden", "Before").await;
    let (trip, healthy) = project(&owner, "Travel", "Pack").await;
    let (diary, private) = project(&member, "Diary", "Personal").await;
    share(&owner, garden, "root", &member).await;
    share(&owner, trip, "root", &member).await;
    assert_eq!(titles(&member, &shared).await, ["Before"]);
    let space = space_of(&pool, garden).await;
    let saved = lines[1].kept(space).await;
    assert!(!saved.is_empty());
    let garden_path = format!("{PROJECTS}/{garden}");
    let header = get(&owner, &garden_path).await;
    let revision = data(&header, "revision");
    ask(&owner, "POST", &shared, revision, json!({"title":"After"})).await;

    let bad_key: Lie = Rc::new(move |path, body| {
        if path != "/api/v1/sealed/records" {
            return;
        }
        for page in body["items"].as_array_mut().expect("space pages") {
            if page["spaceId"] == json!(space) {
                for record in page["records"].as_array_mut().expect("records") {
                    record["content"]["kid"] = json!("AAAAAAAAAAAAAAAAAAAAAA");
                }
            }
        }
    });
    // Hide an already visible project while its new page needs an unknown group key.
    lines[1].lie.replace(Some(Rc::clone(&bad_key)));
    member.sync().await.expect("other spaces still sync");
    assert_eq!(
        try_ask(&member, "GET", &shared, "", Value::Null)
            .await
            .status,
        404
    );
    assert_eq!(lines[1].kept(space).await, saved);

    // An unknown key followed by an omitted page must not expose the cached project.
    let reads = Rc::new(Cell::new(0));
    let count = Rc::clone(&reads);
    let first = Rc::clone(&bad_key);
    lines[1].lie.replace(Some(Rc::new(move |path, body| {
        if path == "/api/v1/sealed/records" {
            count.set(count.get() + 1);
            if count.get() == 1 {
                first(path, body);
            } else {
                body["items"] = json!([]);
            }
        }
    })));
    member.sync().await.expect("incomplete retry");
    assert_eq!(reads.get(), 2);
    assert_eq!(
        try_ask(&member, "GET", &shared, "", Value::Null)
            .await
            .status,
        404
    );
    assert_eq!(lines[1].kept(space).await, saved);
    let seen = member.seen().await;
    drop(member);

    // The restarted device opens cached rows before the failed read.
    lines[1].lie.replace(Some(Rc::clone(&bad_key)));
    let restarted = Engine::open(lines[1].clone(), me(&root), keys.clone(), Some(seen))
        .await
        .expect("reopen during outage");
    let phone = line(&router, &root, false);
    phone.lie.replace(Some(Rc::clone(&bad_key)));
    let fresh = Engine::open(phone.clone(), me(&root), keys, None)
        .await
        .expect("open with one unavailable group key");
    for device in [&restarted, &fresh] {
        let issues = device.problems().await;
        assert_eq!(issues.len(), 1);
        assert_eq!(issues[0].code, "CLOSED");
        assert_eq!(issues[0].account, Some(me(&user).id));
        assert_eq!(issues[0].target.unwrap().id, garden);
        assert_eq!(
            try_ask(device, "GET", &shared, "", Value::Null)
                .await
                .status,
            404
        );
        assert_eq!(titles(device, &healthy).await, ["Pack"]);
        assert_eq!(titles(device, &private).await, ["Personal"]);
    }
    let refused = try_ask(
        &restarted,
        "POST",
        &shared,
        revision,
        json!({"title":"Wait"}),
    )
    .await;
    assert_eq!(refused.status, 404);
    for (id, tasks, name) in [(trip, &healthy, "Leave"), (diary, &private, "Write")] {
        let header = get(&restarted, &format!("{PROJECTS}/{id}")).await;
        ask(
            &restarted,
            "POST",
            tasks,
            data(&header, "revision"),
            json!({"title":name}),
        )
        .await;
    }
    assert_eq!(lines[1].kept(space).await, saved);
    owner.sync().await.expect("read the healthy edit");
    assert_eq!(titles(&owner, &healthy).await, ["Pack", "Leave"]);
    lines[1].lie.replace(None);
    phone.lie.replace(None);
    for device in [&restarted, &fresh] {
        device.sync().await.expect("retry the guest share");
        assert!(device.problems().await.is_empty());
        assert_eq!(titles(device, &shared).await, ["Before", "After"]);
        assert_eq!(titles(device, &private).await, ["Personal", "Write"]);
        assert_eq!(titles(device, &healthy).await, ["Pack", "Leave"]);
    }

    // Losing the membership during a later outage still retires the sealed copy.
    let header = get(&owner, &garden_path).await;
    ask(
        &owner,
        "POST",
        &shared,
        data(&header, "revision"),
        json!({"title":"Later"}),
    )
    .await;
    lines[1].lie.replace(Some(bad_key));
    restarted.sync().await.expect("defer again");
    assert!(!lines[1].kept(space).await.is_empty());
    let remove = format!("{garden_path}/members/{}", me(&root).id);
    ask(&owner, "DELETE", &remove, "", Value::Null).await;
    restarted.sync().await.expect("membership gone");
    assert!(lines[1].kept(space).await.is_empty());
    assert!(restarted.problems().await.is_empty());
    assert_eq!(titles(&restarted, &healthy).await, ["Pack", "Leave"]);
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn another_owner_device_can_retry_a_refused_invitation(pool: DbPool) {
    let (router, user, root) = raw_sessions_with_storage(pool, None).await;
    let lines = [&user, &root].map(|session| line(&router, session, false));
    let [(owner, keys), (member, _)] = friends([&lines[0], &lines[1]], [&user, &root]).await;
    let (project, tasks) = project(&owner, "Garden", "Dig").await;
    let path = format!("{PROJECTS}/{project}/members");
    let invite = json!({"account":"root","role":"editor"});
    for status in [503, 429] {
        lines[0].sharing_write_error.set(Some(status));
        let reply = try_ask(&owner, "POST", &path, "", invite.clone()).await;
        assert_eq!(reply.status, status);
        assert_eq!(lines[0].sharing_write_error.get(), None);
        owner.sync().await.expect("read the last accepted group");
        member.sync().await.expect("no invitation was committed");
        assert_eq!(get(&member, "/api/v1/invitations").await["total"], 0);
    }
    let seen = owner.seen().await;
    drop(owner);

    // Close the app before a retry succeeds. Neither device has confirmed the new seat.
    let restarted = Engine::open(lines[0].clone(), me(&user), keys.clone(), Some(seen))
        .await
        .expect("reopen after two refusals");
    let next = Engine::open(line(&router, &user, false), me(&user), keys, None)
        .await
        .expect("another owner device opens");
    for device in [&restarted, &next] {
        assert_eq!(titles(device, &tasks).await, ["Dig"]);
        assert!(device.problems().await.is_empty());
    }
    ask(&next, "POST", &path, "", invite).await;
    restarted.sync().await.expect("read the confirmed group");
    assert!(restarted.problems().await.is_empty());
    member.sync().await.expect("invitation");
    let pending = get(&member, "/api/v1/invitations").await;
    let id = pending["items"][0]["id"].as_str().expect("invitation");
    ask(
        &member,
        "POST",
        &format!("/api/v1/invitations/{id}/accept"),
        "",
        Value::Null,
    )
    .await;
    assert_eq!(titles(&member, &tasks).await, ["Dig"]);
}

pub(super) async fn remove_with_lost_decision_answer(
    owner: &Engine<Line>,
    wire: &Line,
    path: &str,
) {
    assert_eq!(
        wire.lose_decision_answer.replace(Some(owner.account())),
        None
    );
    let reply = try_ask(owner, "DELETE", path, "", Value::Null).await;
    assert_eq!(
        wire.lose_decision_answer.get(),
        None,
        "no decision was sent"
    );
    assert_eq!(reply.code(), Some("OFFLINE"));
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn an_interrupted_removal_reaches_the_device_that_invited_the_person(pool: DbPool) {
    let (router, user, root) = raw_sessions_with_storage(pool.clone(), None).await;
    let observer = crate::register(&router, "observer", None).await;
    let lines = [&user, &root, &observer].map(|session| line(&router, session, false));
    let [(owner, keys), (member, _)] = friends([&lines[0], &lines[1]], [&user, &root]).await;
    let (other, _) = start(&lines[2], &observer).await;
    for (device, account) in [(&owner, &observer), (&other, &user)] {
        let id = me(account).id;
        let key = device.key_of(id).await.expect("key").expect("contact");
        device
            .accept_key(id, &key.code, true)
            .await
            .expect("accepted");
    }

    let (project, tasks) = project(&owner, "Garden", "Before").await;
    share(&owner, project, "root", &member).await;
    share(&owner, project, "observer", &other).await;
    let space = space_of(&pool, project).await.to_string();
    let before = sealed_under(&pool, &space).await;

    // The second device loses the reply after the server commits the removal.
    let network = line(&router, &user, false);
    let next = Engine::open(network.clone(), me(&user), keys.clone(), None)
        .await
        .expect("opens");
    let person = me(&root).id;
    let path = format!("{PROJECTS}/{project}/members/{person}");
    remove_with_lost_decision_answer(&next, &network, &path).await;
    drop(next);

    // The remaining member has the new grant even when a new lookup fails.
    let fresh = line(&router, &user, false);
    fresh.lie.replace(Some(Rc::new(move |url, body| {
        if url == "/api/auth/sharing/people" {
            body["items"][0]["publicKey"]["encryption"] = json!("invalid");
        }
    })));
    let paused = Engine::open(fresh, me(&user), keys, None)
        .await
        .expect("opens");
    assert!(paused.key_of(me(&observer).id).await.is_err());
    let header = get(&paused, &format!("{PROJECTS}/{project}")).await;
    ask(
        &paused,
        "POST",
        &tasks,
        data(&header, "revision"),
        json!({"title":"Wait"}),
    )
    .await;
    assert_eq!(titles(&paused, &tasks).await, ["Before", "Wait"]);
    create(&paused, PROJECTS, json!({"title":"Private"})).await;
    drop(paused);

    // The original device sees the later removal on its next sync.
    owner.sync().await.expect("sync");
    assert!(owner.problems().await.is_empty());
    let header = get(&owner, &format!("{PROJECTS}/{project}")).await;
    ask(
        &owner,
        "POST",
        &tasks,
        data(&header, "revision"),
        json!({"title":"After"}),
    )
    .await;
    let after = sealed_under(&pool, &space).await;
    assert!(after.iter().any(|kid| !before.contains(kid)));
    other.sync().await.expect("remaining member");
    assert!(
        titles(&other, &tasks)
            .await
            .iter()
            .any(|title| title == "After")
    );

    assert!(owner.problems().await.is_empty());
    member.sync().await.expect("removed");
    assert_eq!(
        try_ask(&member, "GET", &tasks, "", Value::Null)
            .await
            .status,
        404
    );
    share(&owner, project, "root", &member).await;
    assert!(
        titles(&member, &tasks)
            .await
            .iter()
            .any(|title| title == "After")
    );
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn an_interrupted_removal_keeps_the_members_other_project_in_sync(pool: DbPool) {
    let (router, user, root) = raw_sessions_with_storage(pool.clone(), None).await;
    let lines = [&user, &root].map(|session| line(&router, session, false));
    let [(owner, owner_keys), (member, member_keys)] =
        friends([&lines[0], &lines[1]], [&user, &root]).await;
    let (first, shared) = project(&owner, "Garden", "Before").await;
    let (second, healthy) = project(&owner, "Travel", "Pack").await;
    let (_, private) = project(&member, "Diary", "Personal").await;
    share(&owner, first, "root", &member).await;
    share(&owner, second, "root", &member).await;
    assert_eq!(titles(&member, &shared).await, ["Before"]);
    let space = space_of(&pool, first).await;
    assert!(!lines[1].kept(space).await.is_empty());
    let before = sealed_under(&pool, &space.to_string()).await;

    // The second device loses the removal receipt. The original device reads it back.
    let network = line(&router, &user, false);
    let phone = Engine::open(network.clone(), me(&user), owner_keys, None)
        .await
        .expect("second owner device");
    let path = format!("{PROJECTS}/{first}/members/{}", me(&root).id);
    remove_with_lost_decision_answer(&phone, &network, &path).await;
    drop(phone);
    owner.sync().await.expect("finish the group change");
    assert!(owner.problems().await.is_empty());
    for (id, tasks, name) in [(first, &shared, "Later"), (second, &healthy, "Travel")] {
        let header = get(&owner, &format!("{PROJECTS}/{id}")).await;
        ask(
            &owner,
            "POST",
            tasks,
            data(&header, "revision"),
            json!({"title":name}),
        )
        .await;
    }
    let after = sealed_under(&pool, &space.to_string()).await;
    assert!(after.iter().any(|kid| !before.contains(kid)));

    // A device holding the previous group must agree with a newly opened one.
    member.sync().await.expect("open member device");
    let fresh = Engine::open(line(&router, &root, false), me(&root), member_keys, None)
        .await
        .expect("new member device");
    for device in [&member, &fresh] {
        assert_eq!(
            try_ask(device, "GET", &shared, "", Value::Null)
                .await
                .status,
            404
        );
        assert_eq!(titles(device, &healthy).await, ["Pack", "Travel"]);
        assert_eq!(titles(device, &private).await, ["Personal"]);
    }
    assert!(lines[1].kept(space).await.is_empty());

    assert!(owner.problems().await.is_empty());
    member.sync().await.expect("membership removed");
    share(&owner, first, "root", &member).await;
    assert_eq!(titles(&member, &shared).await, ["Before", "Later"]);
    assert_eq!(titles(&member, &healthy).await, ["Pack", "Travel"]);
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn restarting_after_two_refused_group_changes_completes_a_removal(pool: DbPool) {
    restart_removal(pool, false).await;
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn restarting_after_a_lost_group_answer_completes_a_removal(pool: DbPool) {
    restart_removal(pool, true).await;
}

async fn restart_removal(pool: DbPool, lost_answer: bool) {
    let (router, user, root) = raw_sessions_with_storage(pool.clone(), None).await;
    let observer = crate::register(&router, "observer", None).await;
    let lines = [&user, &root, &observer].map(|session| line(&router, session, false));
    let [(owner, keys), (member, _)] = friends([&lines[0], &lines[1]], [&user, &root]).await;
    let (other, _) = start(&lines[2], &observer).await;
    for (device, account) in [(&owner, &observer), (&other, &user)] {
        let id = me(account).id;
        let key = device.key_of(id).await.expect("key").expect("contact");
        device
            .accept_key(id, &key.code, true)
            .await
            .expect("accepted");
    }
    let (project, tasks) = project(&owner, "Garden", "Before").await;
    share(&owner, project, "root", &member).await;
    share(&owner, project, "observer", &other).await;
    let space = space_of(&pool, project).await.to_string();
    let before = sealed_under(&pool, &space).await;

    let path = format!("{PROJECTS}/{project}/members/{}", me(&root).id);
    interrupt_group_removal(&owner, &lines[0], &path, lost_answer).await;
    assert_eq!(has_key(&pool, project, me(&root).id).await, !lost_answer);
    let seen = owner.seen().await;
    drop(owner);

    let reopened = Engine::open(lines[0].clone(), me(&user), keys, Some(seen))
        .await
        .expect("read the last committed group on restart");
    if !lost_answer {
        ask(&reopened, "DELETE", &path, "", Value::Null).await;
    }
    verify_removal(
        &pool,
        &space,
        project,
        &tasks,
        &before,
        &reopened,
        [&member, &other],
    )
    .await;
}

async fn verify_removal(
    pool: &DbPool,
    space: &str,
    project: Uuid,
    tasks: &str,
    before: &[String],
    reopened: &Engine<Line>,
    [member, other]: [&Engine<Line>; 2],
) {
    assert!(reopened.problems().await.is_empty());
    assert_eq!(titles(reopened, tasks).await, ["Before"]);
    let header = get(reopened, &format!("{PROJECTS}/{project}")).await;
    ask(
        reopened,
        "POST",
        tasks,
        data(&header, "revision"),
        json!({"title":"Later"}),
    )
    .await;
    let after = sealed_under(pool, space).await;
    assert!(after.iter().any(|kid| !before.contains(kid)));
    other.sync().await.expect("remaining member");
    assert_eq!(titles(other, tasks).await, ["Before", "Later"]);
    member.sync().await.expect("removed member");
    assert_eq!(
        try_ask(member, "GET", tasks, "", Value::Null).await.status,
        404
    );
    share(reopened, project, "root", member).await;
    assert_eq!(titles(member, tasks).await, ["Before", "Later"]);
}

async fn interrupt_group_removal(owner: &Engine<Line>, wire: &Line, path: &str, lost_answer: bool) {
    if lost_answer {
        // The server accepted the group update. Close before the first retry.
        wire.lose_group_answer.set(true);
        assert_eq!(
            try_ask(owner, "DELETE", path, "", Value::Null).await.code(),
            Some("OFFLINE")
        );
        assert!(!wire.lose_group_answer.get());
    } else {
        for status in [503, 429] {
            wire.sharing_write_error.set(Some(status));
            assert_eq!(
                try_ask(owner, "DELETE", path, "", Value::Null).await.status,
                status
            );
            assert_eq!(wire.sharing_write_error.get(), None);
            owner.sync().await.expect("read the last accepted group");
        }
    }
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn refused_sharing_writes_do_not_advance_the_devices_group_state(pool: DbPool) {
    let (router, user, root) = raw_sessions_with_storage(pool, None).await;
    let lines = [&user, &root].map(|session| line(&router, session, false));
    let [(owner, keys), (member, _)] = friends([&lines[0], &lines[1]], [&user, &root]).await;
    let (project, tasks) = project(&owner, "Garden", "Before").await;
    let members = format!("{PROJECTS}/{project}/members");

    let invite = json!({"account":"root","role":"editor"});
    for status in [503, 400, 401, 403, 404, 409, 412, 413, 422, 429, 500] {
        lines[0].sharing_write_error.set(Some(status));
        let reply = try_ask(&owner, "POST", &members, "", invite.clone()).await;
        assert_eq!(reply.status, status);
        assert_eq!(lines[0].sharing_write_error.get(), None, "{status}");
        owner.sync().await.expect("read the previous group");
        member.sync().await.expect("no invitation published");
        assert_eq!(get(&member, "/api/v1/invitations").await["total"], 0);
        assert_eq!(titles(&owner, &tasks).await, ["Before"], "{status}");
        assert!(owner.problems().await.is_empty(), "{status}");
    }
    ask(&owner, "POST", &members, "", invite).await;
    assert!(owner.problems().await.is_empty());
    let seen = owner.seen().await;
    let reopened = Engine::open(lines[0].clone(), me(&user), keys, Some(seen))
        .await
        .unwrap();
    assert_eq!(titles(&reopened, &tasks).await, ["Before"]);
    member.sync().await.unwrap();
    let pending = get(&member, "/api/v1/invitations").await;
    let invite = pending["items"][0]["id"].as_str().unwrap();
    ask(
        &member,
        "POST",
        &format!("/api/v1/invitations/{invite}/accept"),
        "",
        Value::Null,
    )
    .await;
    assert_eq!(titles(&member, &tasks).await, ["Before"]);
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn a_viewer_leaving_only_the_group_does_not_close_the_owners_project(pool: DbPool) {
    let (router, user, root) = raw_sessions_with_storage(pool, None).await;
    let observer = crate::register(&router, "observer", None).await;
    let lines = [&user, &root, &observer].map(|session| line(&router, session, false));
    let [(owner, owner_keys), (viewer, viewer_keys)] =
        friends([&lines[0], &lines[1]], [&user, &root]).await;
    let (next, _) = start(&lines[2], &observer).await;
    for (device, account) in [(&owner, &observer), (&next, &user)] {
        let id = me(account).id;
        let key = device.key_of(id).await.unwrap().unwrap();
        device.accept_key(id, &key.code, true).await.unwrap();
    }

    let (project, tasks) = project(&owner, "Garden", "Before").await;
    let members = format!("{PROJECTS}/{project}/members");
    let invite = json!({"account":"root","role":"viewer"});
    ask(&owner, "POST", &members, "", invite).await;
    viewer.sync().await.unwrap();
    let pending = get(&viewer, "/api/v1/invitations").await;
    let space = pending["items"][0]["id"].as_str().expect("invitation");
    let accept = format!("/api/v1/invitations/{space}/accept");
    ask(&viewer, "POST", &accept, "", Value::Null).await;
    assert_eq!(titles(&viewer, &tasks).await, ["Before"]);
    owner.sync().await.unwrap();

    // The viewer leaves RSAuth's group without leaving the project in Milestones.
    let left = lines[1]
        .send(Call {
            method: "POST".to_owned(),
            path: format!("/api/auth/sharing/groups/{space}/leave"),
            headers: Vec::new(),
            payload: Payload::Empty,
        })
        .await
        .expect("viewer session");
    assert_eq!(left.status, 204);
    drop(viewer);
    owner.sync().await.unwrap();
    let listed = get(&owner, &members).await;
    assert_eq!(listed["items"][1]["role"], "viewer");
    assert_eq!(listed["items"][1]["joined"], true);

    // The owner may still have the old seats when inviting the next person.
    let invite = json!({"account":"observer","role":"editor"});
    ask(&owner, "POST", &members, "", invite).await;
    assert_eq!(titles(&owner, &tasks).await, ["Before"]);
    owner.sync().await.expect("finish the invitation");
    let left = owner.problems().await;
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].code, "MEMBER_NEW");
    assert_eq!(left[0].account, Some(me(&root).id));
    let seen = owner.seen().await;
    drop(owner);
    let owner = Engine::open(
        line(&router, &user, false),
        me(&user),
        owner_keys,
        Some(seen),
    )
    .await
    .expect("reopen with the last confirmed group");
    assert_eq!(titles(&owner, &tasks).await, ["Before"]);
    next.sync().await.unwrap();
    let pending = get(&next, "/api/v1/invitations").await;
    assert_eq!(pending["items"][0]["title"], "Garden");
    ask(&next, "POST", &accept, "", Value::Null).await;

    // A fresh device with no cached project must receive the new task too.
    let current = get(&owner, &format!("{PROJECTS}/{project}")).await;
    let task = json!({"title":"After"});
    ask(&owner, "POST", &tasks, data(&current, "revision"), task).await;
    let viewer = Engine::open(line(&router, &root, false), me(&root), viewer_keys, None)
        .await
        .expect("the viewer opens without a seat");
    // Only the owner says who gets a key, and this device did not see the first invitation.
    owner.sync().await.unwrap();
    assert_eq!(owner.problems().await[0].code, "MEMBER_NEW");
    let id = me(&root).id;
    let key = owner.key_of(id).await.unwrap().unwrap();
    assert_eq!(
        code(owner.admit(project, id, &key.code, true).await),
        "LEFT_GROUP"
    );
    // A user who left RSAuth directly must ask to rejoin before the owner can admit them.
    let rejoin = lines[1]
        .send(Call {
            method: "POST".to_owned(),
            path: format!("/api/auth/sharing/groups/{space}/rejoin"),
            headers: Vec::new(),
            payload: Payload::Empty,
        })
        .await
        .expect("viewer session");
    assert_eq!(rejoin.status, 204);
    owner.admit(project, id, &key.code, true).await.unwrap();
    for device in [&owner, &viewer, &next] {
        device.sync().await.unwrap();
        assert_eq!(device.problems().await, []);
        let visible = titles(device, &tasks).await;
        assert!(visible.iter().any(|title| title == "After"));
    }
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn a_replaced_key_makes_no_records(pool: DbPool) {
    let (router, user, _) = raw_sessions_with_storage(pool.clone(), None).await;
    let line = line(&router, &user, false);
    let (owner, lost) = start(&line, &user).await;
    let (beds, _) = project(&owner, "Beds", "Dig").await;
    let (next, slots) = new_vault();
    owner
        .replace_key(next.clone(), slots)
        .await
        .expect("new key");
    let seen = owner.seen().await;
    assert_eq!(seen.settled, Some(next.kid().to_string()));

    // Whoever found the lost device also has the database, and knows what the project looks like.
    let account = account(&user);
    let newest = "SELECT version, kid, sealed FROM sealed_records WHERE id=$1 AND kind='project'";
    let (version, kid, sealed): (i64, String, String) = sqlx::query_as(newest)
        .bind(beds)
        .fetch_one(&pool)
        .await
        .expect("project");
    let record = json!({"id":beds,"kind":"project","version":version,
        "content":{"kid":kid,"sealed":sealed}});
    let content = open(&next, account, &record).expect("the project opens");
    let content = content.to_string().replace("Beds", "Forged");
    assert!(content.contains("Forged"));
    let content: Value = serde_json::from_str(&content).expect("JSON");
    let id = beds.to_string();
    let forged = json!({"data":seal(&lost, account, "project", &id, version + 1, &content)});
    let (kid, sealed) = (data(&forged, "kid"), data(&forged, "sealed"));
    let forge = format!(
        "UPDATE sealed_records SET version=version+1, kid='{kid}', sealed='{sealed}',
             seq=(SELECT max(seq)+1 FROM sealed_records WHERE space_id='{account}')
         WHERE id='{beds}' AND kind='project';
         UPDATE sealed_spaces SET seq=seq+1 WHERE id='{account}'"
    );
    run(&pool, &forge).await;
    owner.sync().await.expect("sync");
    assert_eq!(owner.problems().await[0].code, "UNREADABLE");
    assert_eq!(titles(&owner, PROJECTS).await, ["Beds"]);
    let again = Engine::open(line.clone(), me(&user), next, Some(seen)).await;
    let again = again.expect("opens");
    assert_eq!(again.problems().await[0].code, "UNREADABLE");
    let forged = titles(&again, PROJECTS)
        .await
        .contains(&"Forged".to_owned());
    assert!(!forged);
}

/// A copy of the tables with the records, and the way back to it.
async fn back_up(pool: &DbPool) {
    let copy = "CREATE TABLE old_records AS TABLE sealed_records;
         CREATE TABLE old_spaces AS TABLE sealed_spaces;
         CREATE TABLE old_sharing AS TABLE auth.sharing_keys";
    run(pool, copy).await;
}

async fn restore(pool: &DbPool) {
    let restore = "DELETE FROM sealed_records;
         INSERT INTO sealed_records SELECT * FROM old_records;
         UPDATE sealed_spaces s SET seq=o.seq FROM old_spaces o WHERE o.id=s.id";
    run(pool, restore).await;
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn a_tab_cannot_overwrite_a_restored_history_before_its_first_pull(pool: DbPool) {
    let (router, user, _) = raw_sessions_with_storage(pool.clone(), None).await;
    let wire = line(&router, &user, false);
    let (tab, _) = start(&wire, &user).await;
    let (beds, _) = project(&tab, "Beds", "Plant").await;
    tab.sync().await.expect("saved");
    let all = milestones_client::BackupChoice {
        projects: None,
        include_attachments: true,
    };
    let archive = tab.back_up(&all, None).await.expect("complete backup");
    let token = tab
        .preview_backup(archive.clone(), None)
        .await
        .expect("preview")
        .replacement_token;
    assert!(token.is_some());
    let path = format!("{PROJECTS}/{beds}");
    let tag = data(&get(&tab, &path).await, "revision").to_owned();
    let before = wire.kept(me(&user).id).await;
    // Same sequence, same versions, and a valid signed-in session in the tab.
    run(&pool, "UPDATE sealed_spaces SET previous_history=history, history=gen_random_uuid(), restore_seq=seq").await;
    let reply = try_ask(&tab, "PATCH", &path, &tag, json!({"title":"Stale"})).await;
    assert_eq!(reply.status, 409);
    assert_eq!(reply.code(), Some("SEALED_HISTORY_CHANGED"));
    assert_eq!(wire.kept(me(&user).id).await, before);
    tab.sync().await.expect("reload after restore");
    assert_eq!(data(&get(&tab, &path).await, "title"), "Beds");
    assert_eq!(
        code(tab.restore_backup(archive, None, token).await),
        "BACKUP_REPLACE_CONFLICT"
    );
    ask(&tab, "PATCH", &path, &tag, json!({"title":"Reviewed"})).await;
    assert_eq!(data(&get(&tab, &path).await, "title"), "Reviewed");
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn a_missing_shared_file_does_not_block_reopening_after_revocation(pool: DbPool) {
    let (folder, files) = storage(&pool).await;
    let (router, user, root) =
        raw_sessions_with_storage(pool.clone(), Some((files.clone(), 1 << 20))).await;
    let wire = line(&router, &user, false);
    let [(owner, _), (editor, _)] = verify_friends(
        start(&wire, &user).await,
        start(&line(&router, &root, false), &root).await,
    )
    .await;
    let (_, private) = project(&owner, "Diary", "Secret").await;
    let (beds, tasks) = project(&owner, "Beds", "Plant").await;
    share(&owner, beds, "root", &editor).await;
    let space = space_of(&pool, beds).await;
    let them = editor.account();
    assert!(has_key(&pool, space, them).await);
    assert_eq!(titles(&editor, &tasks).await, ["Plant"]);

    let work = get(&owner, &tasks).await;
    let task = work["items"][0]["id"].as_str().expect("task ID");
    let list = format!("{tasks}/{task}/attachments");
    let added = owner
        .upload(&list, "notes.txt", "text/plain", b"notes")
        .await;
    assert_eq!(added.status, 201);
    let added: Value = serde_json::from_slice(&added.body).expect("new attachment");
    let id: Uuid = data(&added, "id").parse().expect("attachment ID");
    let path = format!("{list}/{id}");
    assert_eq!(owner.download(&path).await.expect("file").bytes, b"notes");

    // Recover a repository with one missing file. The encrypted attachment metadata is intact.
    let mut tx = pool.begin().await.expect("storage transaction");
    let file: Uuid = sqlx::query_scalar(
        "SELECT file_id FROM sealed_records WHERE space_id=$1 AND kind='attachment' AND id=$2",
    )
    .bind(space)
    .bind(id)
    .fetch_one(&mut *tx)
    .await
    .expect("stored file");
    sqlx::query("UPDATE sealed_records SET file_id=NULL WHERE file_id=$1")
        .bind(file)
        .execute(&mut *tx)
        .await
        .expect("remove missing file reference");
    sqlx::query("DELETE FROM sealed_files WHERE id=$1")
        .bind(file)
        .execute(&mut *tx)
        .await
        .expect("remove missing file from storage catalog");
    tx.commit().await.expect("restore storage catalog");
    files
        .reconcile()
        .await
        .expect("reconcile disposable storage");
    assert!(!folder.join(format!("{}.{file}", owner.account())).exists());

    let member = format!("{PROJECTS}/{beds}/members/{them}");
    ask(&owner, "DELETE", &member, "", Value::Null).await;
    assert!(!has_key(&pool, space, them).await);
    editor.sync().await.expect("editor sees revoked access");
    let denied = try_ask(&editor, "GET", &tasks, "", Value::Null).await;
    assert_eq!(denied.status, 404);

    let (fresh, _) = start(&line(&router, &user, false), &user).await;
    assert_eq!(titles(&fresh, &private).await, ["Secret"]);
    assert_eq!(titles(&fresh, &tasks).await, ["Plant"]);
    assert_eq!(get(&fresh, &list).await["items"][0]["id"], id.to_string());
    assert!(fresh.key_renewal_pending().await);
    assert!(
        fresh
            .problems()
            .await
            .iter()
            .any(|issue| issue.code == "UNFINISHED")
    );
    create(&fresh, PROJECTS, json!({"title":"Next"})).await;
    assert_eq!(titles(&fresh, &private).await, ["Secret"]);
    ask(&fresh, "DELETE", &path, "1", Value::Null).await;
    fresh.sync().await.expect("finish renewal after repair");
    assert_eq!(get(&fresh, &list).await["total"], 0);
    assert!(!fresh.key_renewal_pending().await);
    assert!(
        !fresh
            .problems()
            .await
            .iter()
            .any(|issue| issue.code == "UNFINISHED")
    );
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn a_missing_file_keeps_its_local_record_without_blocking_other_work(pool: DbPool) {
    let (_folder, files) = storage(&pool).await;
    let (router, user, _) = raw_sessions_with_storage(pool.clone(), Some((files, 1 << 20))).await;
    let wire = line(&router, &user, false);
    let (engine, keys) = start(&wire, &user).await;
    let account = me(&user).id;
    back_up(&pool).await;
    let (project, tasks) = project(&engine, "Beds", "Plant").await;
    let work = get(&engine, &tasks).await;
    let task = work["items"][0]["id"].as_str().expect("task");
    let list = format!("{tasks}/{task}/attachments");
    let mut ids = Vec::new();
    for name in ["lost.txt", "also-lost.txt", "safe.txt"] {
        let reply = engine
            .upload(&list, name, "text/plain", name.as_bytes())
            .await;
        assert_eq!(reply.status, 201);
        let item: Value = serde_json::from_slice(&reply.body).expect("attachment");
        ids.push(data(&item, "id").parse::<Uuid>().expect("ID"));
    }
    engine.sync().await.expect("kept");
    let before = wire.kept(account).await;
    let files: Vec<Uuid> =
        sqlx::query_scalar("SELECT file_id FROM sealed_records WHERE space_id=$1 AND id=ANY($2)")
            .bind(account)
            .bind(&ids[..2])
            .fetch_all(&pool)
            .await
            .expect("files");
    assert_eq!(files.len(), 2);
    restore(&pool).await;
    // The recovered file store contains one of the files.
    run(&pool, "UPDATE sealed_spaces SET previous_history=history, history=gen_random_uuid(), restore_seq=seq").await;
    sqlx::query("DELETE FROM sealed_files WHERE owner_id=$1 AND id=ANY($2)")
        .bind(account)
        .bind(&files)
        .execute(&pool)
        .await
        .expect("older file store");
    let left = wire.left.clone();
    wire.lie.replace(Some(Rc::new(move |_, reply| {
        if reply["code"] == "FILE_MISSING" {
            left.set(Some(0));
        }
    })));
    assert_eq!(code(engine.sync().await), "OFFLINE");
    wire.lie.replace(None);
    assert_eq!(
        engine
            .problems()
            .await
            .iter()
            .filter(|problem| problem.code == "FILE_MISSING")
            .count(),
        1,
        "a later network failure leaves the confirmed missing file visible"
    );
    wire.left.set(None);
    let missing_replies = Rc::new(Cell::new(0));
    let replies = missing_replies.clone();
    wire.lie.replace(Some(Rc::new(move |_, reply| {
        if reply["code"] == "FILE_MISSING" {
            replies.set(replies.get() + 1);
        }
    })));
    engine.sync().await.expect("retries after disconnection");
    wire.lie.replace(None);
    assert_eq!(
        missing_replies.get(),
        1,
        "only the unchecked file is retried"
    );
    assert_eq!(wire.kept(account).await, before);
    let reopened = Engine::open(wire.clone(), me(&user), keys.clone(), None)
        .await
        .expect("opens");
    for device in [&engine, &reopened] {
        device.sync().await.expect("can still synchronize");
        let problems = device.problems().await;
        assert_eq!(
            problems
                .iter()
                .filter(|issue| issue.code == "FILE_MISSING")
                .count(),
            2
        );
        assert!(problems.iter().any(
            |issue| issue.code == "FILE_MISSING" && issue.title.as_deref() == Some("lost.txt")
        ));
        let (replacement, slots) = new_vault();
        assert_eq!(
            code(device.replace_key(replacement, slots).await),
            "RECOVERY_PENDING"
        );
    }
    assert_eq!(wire.kept(account).await, before);
    let fresh = Engine::open(line(&router, &user, false), me(&user), keys, None)
        .await
        .expect("new device");
    assert_eq!(titles(&fresh, &tasks).await, ["Plant"]);
    assert!(sealed_in(&pool, account).await.contains(&project));
    let safe = fresh
        .download(&format!("{list}/{}", ids[2]))
        .await
        .expect("healthy file");
    assert_eq!(safe.bytes, b"safe.txt");
    let missing = format!("{list}/{}", ids[0]);
    // The restarted device keeps the earlier copy separate from the current view.
    assert_eq!(titles(&reopened, &tasks).await, ["Plant"]);
    wire.left.set(Some(0));
    let lost = try_ask(&engine, "DELETE", &missing, "1", Value::Null).await;
    wire.left.set(None);
    assert_eq!(lost.code(), Some("OFFLINE"));
    assert_eq!(wire.kept(account).await, before);
    for id in &ids[..2] {
        ask(&engine, "DELETE", &format!("{list}/{id}"), "1", Value::Null).await;
    }
    engine.sync().await.expect("deletion acknowledged");
    reopened.sync().await.expect("acknowledgment is visible");
    for device in [&engine, &reopened] {
        assert!(
            !device
                .problems()
                .await
                .iter()
                .any(|issue| issue.code == "FILE_MISSING")
        );
    }
    let removals: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM sealed_records WHERE space_id=$1 AND id=ANY($2) AND removed",
    )
    .bind(account)
    .bind(&ids[..2])
    .fetch_one(&pool)
    .await
    .expect("committed removals");
    assert_eq!(removals, 2);
    fresh.sync().await.expect("current copy");
    assert_eq!(get(&fresh, &list).await["total"], 1);
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn a_restored_shared_project_names_all_missing_files_across_syncs(pool: DbPool) {
    let (_folder, files) = storage(&pool).await;
    let (router, user, root) =
        raw_sessions_with_storage(pool.clone(), Some((files, 1 << 20))).await;
    let lines = [&user, &root].map(|session| line(&router, session, false));
    let [(phone, keys), (member, _)] = friends([&lines[0], &lines[1]], [&user, &root]).await;
    let (id, tasks) = project(&phone, "Beds", "Plant").await;
    share(&phone, id, "root", &member).await;
    let space = space_of(&pool, id).await;
    let work = get(&phone, &tasks).await;
    let task = work["items"][0]["id"].as_str().expect("task");
    let list = format!("{tasks}/{task}/attachments");
    let upload = async |name: &str| {
        let reply = phone
            .upload(&list, name, "text/plain", name.as_bytes())
            .await;
        assert_eq!(reply.status, 201);
        let body: Value = serde_json::from_slice(&reply.body).expect("attachment");
        data(&body, "id").parse::<Uuid>().expect("attachment ID")
    };
    let safe = upload("plan.txt").await;
    phone.sync().await.expect("snapshot");
    run(
        &pool,
        "CREATE TABLE old_records AS TABLE sealed_records;
         CREATE TABLE old_spaces AS TABLE sealed_spaces",
    )
    .await;
    let names: Vec<_> = (1..=17)
        .map(|index| format!("notes-{index:02}.txt"))
        .collect();
    let mut missing = Vec::new();
    for name in &names {
        missing.push(upload(name).await);
    }
    phone.sync().await.expect("kept");
    member.sync().await.expect("member has the later copy");
    let kept = lines[0].kept(space).await;
    let lost_files: Vec<_> = missing
        .iter()
        .map(|id| {
            kept.iter()
                .find(|row| row.id == *id)
                .and_then(|row| row.file_id)
                .expect("file")
        })
        .collect();

    restore(&pool).await;
    run(&pool, "UPDATE sealed_spaces SET previous_history=history, history=gen_random_uuid(), restore_seq=seq").await;
    sqlx::query("DELETE FROM sealed_files WHERE owner_id=$1 AND id=ANY($2)")
        .bind(me(&user).id)
        .bind(&lost_files)
        .execute(&pool)
        .await
        .expect("older file store");
    let laptop = Engine::open(line(&router, &user, false), me(&user), keys.clone(), None)
        .await
        .expect("restored account");
    let header = get(&laptop, &format!("{PROJECTS}/{id}")).await;
    ask(
        &laptop,
        "POST",
        &tasks,
        data(&header, "revision"),
        json!({"title":"Water"}),
    )
    .await;
    phone.sync().await.expect("owner sees current work");
    member.sync().await.expect("member sees current work");
    let reopened = Engine::open(lines[0].clone(), me(&user), keys, None)
        .await
        .expect("restart");
    for device in [&phone, &reopened, &member, &laptop] {
        assert_eq!(titles(device, &tasks).await, ["Plant", "Water"]);
        assert_eq!(get(device, &list).await["total"], 1);
        let file = device
            .download(&format!("{list}/{safe}"))
            .await
            .expect("healthy file");
        assert_eq!(file.bytes, b"plan.txt");
    }
    for device in [&phone, &reopened] {
        let missing_names = async || {
            let mut found: Vec<_> = device
                .problems()
                .await
                .into_iter()
                .filter(|problem| problem.code == "FILE_MISSING")
                .map(|problem| problem.title.expect("missing attachment name"))
                .collect();
            found.sort();
            found
        };
        assert_eq!(missing_names().await, names[..16]);
        device
            .sync()
            .await
            .expect("checks the rest of the earlier copy");
        assert_eq!(missing_names().await, names);
        device.sync().await.expect("already checked");
        assert_eq!(missing_names().await, names);
    }
    assert!(
        !member
            .problems()
            .await
            .iter()
            .any(|problem| problem.code == "FILE_MISSING")
    );
    assert_eq!(lines[0].kept(space).await, kept);
    let stored = sealed_in(&pool, space).await;
    assert!(missing.iter().all(|id| !stored.contains(id)));
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn a_restored_server_gets_back_what_it_lost(pool: DbPool) {
    let (router, user, _) = raw_sessions_with_storage(pool.clone(), None).await;
    let line = line(&router, &user, false);
    let (engine, keys) = start(&line, &user).await;
    let (beds, tasks) = project(&engine, "Beds", "Dig").await;
    let path = format!("{PROJECTS}/{beds}");
    back_up(&pool).await;

    for (is_running, title) in [(true, "Wide beds"), (false, "Long beds")] {
        let first = Engine::open(line.clone(), me(&user), keys.clone(), None).await;
        let first = first.expect("starts");
        let revision = data(&get(&first, &path).await, "revision").to_owned();
        ask(&first, "PATCH", &path, &revision, json!({ "title": title })).await;
        let revision = data(&get(&first, &path).await, "revision").to_owned();
        ask(&first, "POST", &tasks, &revision, json!({ "title": title })).await;
        // The device reads its own changes, which keeps them.
        first.sync().await.expect("sync");
        let before = (get(&first, &path).await, titles(&first, &tasks).await);
        restore(&pool).await;
        let started;
        let device = if is_running {
            line.left.set(Some(4));
            drop(first.sync().await);
            line.left.set(None);
            first.sync().await.expect("sync");
            &first
        } else {
            started = Engine::open(line.clone(), me(&user), keys.clone(), None).await;
            started.as_ref().expect("starts again")
        };
        assert!(
            device
                .problems()
                .await
                .iter()
                .any(|one| one.code == "WENT_BACK")
        );
        assert_eq!(
            (get(device, &path).await, titles(device, &tasks).await),
            before
        );

        // A device that knew nothing of it, and one that starts with what is kept now.
        let fresh = self::line(&router, &user, false);
        for line in [&fresh, &line] {
            let next = Engine::open(line.clone(), me(&user), keys.clone(), None).await;
            let next = next.expect("another device opens");
            assert_eq!(
                (get(&next, &path).await, titles(&next, &tasks).await),
                before
            );
            assert_eq!(next.problems().await, []);
        }
    }
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn another_device_recognizes_new_history_even_after_the_old_cursor_is_passed(pool: DbPool) {
    let (router, user, _) = raw_sessions_with_storage(pool.clone(), None).await;
    let wire = line(&router, &user, false);
    let (phone, keys) = start(&wire, &user).await;
    let (beds, tasks) = project(&phone, "Beds", "Dig").await;
    let path = format!("{PROJECTS}/{beds}");
    phone.sync().await.expect("snapshot");
    back_up(&pool).await;

    let rename = async |device: &Engine<Line>, title: &str| {
        let tag = data(&get(device, &path).await, "revision").to_owned();
        ask(device, "PATCH", &path, &tag, json!({"title":title})).await;
    };
    let add = async |device: &Engine<Line>, title: &str| {
        let tag = data(&get(device, &path).await, "revision").to_owned();
        ask(device, "POST", &tasks, &tag, json!({"title":title})).await;
    };
    rename(&phone, "Phone edit").await;
    add(&phone, "Old work").await;
    phone.sync().await.expect("phone kept the later state");
    let old = wire.kept(me(&user).id).await;
    restore(&pool).await;
    run(&pool, "UPDATE sealed_spaces SET previous_history=history, history=gen_random_uuid(), restore_seq=seq").await;

    let laptop = Engine::open(line(&router, &user, false), me(&user), keys.clone(), None)
        .await
        .expect("restored account");
    rename(&laptop, "New edit").await;
    add(&laptop, "First new task").await;
    add(&laptop, "Second new task").await;
    let current = titles(&laptop, &tasks).await;
    phone.sync().await.expect("fresh read");
    let restarted = Engine::open(wire.clone(), me(&user), keys, None)
        .await
        .expect("reconnect");
    for device in [&phone, &restarted] {
        assert_eq!(titles(device, &tasks).await, current);
        assert_eq!(data(&get(device, &path).await, "title"), "New edit");
        assert!(
            device
                .problems()
                .await
                .iter()
                .any(|issue| issue.code == "WENT_BACK")
        );
    }
    assert_eq!(wire.kept(me(&user).id).await, old);
    // Reviewing the old copy is local, works offline and never restores over newer text.
    let account = me(&user).id;
    wire.left.set(Some(0));
    let (archive, receipt) = restarted.previous_backup().await.expect("private ZIP");
    let preview = milestones_backup::preview(std::io::Cursor::new(&archive)).expect("preview");
    assert_eq!((preview.projects, preview.tasks), (1, 2));
    assert!(preview.full_digest.is_none());
    for text in ["Phone edit", "Old work"] {
        assert!(
            archive
                .windows(text.len())
                .any(|part| part == text.as_bytes())
        );
    }
    assert_eq!(wire.kept(account).await, old);
    assert_eq!(
        code(phone.accept_server_copy("different").await),
        "RECOVERY_CHANGED"
    );
    assert_eq!(wire.kept(account).await, old);
    let mut newer = old[0].clone();
    newer.seq = old.last().expect("copy").seq + 1;
    assert!(
        wire.keep(account, newer.seq - 1, std::slice::from_ref(&newer))
            .await
    );
    assert_eq!(
        code(restarted.accept_server_copy(&receipt).await),
        "RECOVERY_CHANGED"
    );
    assert!(wire.kept(account).await.contains(&newer));
    assert!(wire.keep(account, 0, &old).await);
    restarted
        .accept_server_copy(&receipt)
        .await
        .expect("confirmed");
    assert!(wire.kept(account).await.is_empty());
    assert_eq!(code(restarted.previous_backup().await), "RECOVERY_CHANGED");
    wire.left.set(None);
    add(&restarted, "After the restore").await;
    laptop.sync().await.expect("latest edit");
    assert_eq!(
        titles(&laptop, &tasks).await,
        titles(&restarted, &tasks).await
    );
    assert_eq!(data(&get(&laptop, &path).await, "title"), "New edit");
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn another_restore_does_not_acknowledge_the_first_unreviewed_copy(pool: DbPool) {
    let (router, user, _) = raw_sessions_with_storage(pool.clone(), None).await;
    let wire = line(&router, &user, false);
    let (phone, keys) = start(&wire, &user).await;
    let (id, _) = project(&phone, "Before either edit", "Keep").await;
    let path = format!("{PROJECTS}/{id}");
    let rename = async |device: &Engine<Line>, title: &str| {
        let version = data(&get(device, &path).await, "revision").to_owned();
        ask(device, "PATCH", &path, &version, json!({"title":title})).await;
    };
    phone.sync().await.expect("snapshot");
    back_up(&pool).await;
    rename(&phone, "Original edit").await;
    project(&phone, "Original work", "Keep").await;
    phone.sync().await.expect("saved on phone");
    let old = wire.kept(me(&user).id).await;
    assert!(!old.is_empty());
    let rotate = "UPDATE sealed_spaces SET previous_history=history, history=gen_random_uuid(), restore_seq=seq";
    restore(&pool).await;
    run(&pool, rotate).await;
    let laptop = Engine::open(line(&router, &user, false), me(&user), keys.clone(), None)
        .await
        .expect("restored account");
    rename(&laptop, "New edit").await;
    project(&laptop, "New work", "Plant").await;
    phone.sync().await.expect("new history");
    assert_eq!(data(&get(&phone, &path).await, "title"), "New edit");
    assert!(
        titles(&phone, PROJECTS)
            .await
            .contains(&"New work".to_owned())
    );
    assert!(
        !titles(&phone, PROJECTS)
            .await
            .contains(&"Original work".to_owned())
    );
    assert!(
        wire.kept(me(&user).id).await == old,
        "keep the unreviewed copy"
    );

    // Rewind the laptop's branch to its starting point. Only the laptop's
    // work can be replayed automatically, the old fork remains separate.
    restore(&pool).await;
    run(&pool, rotate).await;
    phone.sync().await.expect("second restore");
    assert_eq!(data(&get(&phone, &path).await, "title"), "New edit");
    assert!(
        titles(&phone, PROJECTS)
            .await
            .contains(&"New work".to_owned())
    );
    assert!(
        !titles(&phone, PROJECTS)
            .await
            .contains(&"Original work".to_owned())
    );
    assert!(
        wire.kept(me(&user).id).await == old,
        "keep the unreviewed copy"
    );
    let restarted = Engine::open(wire.clone(), me(&user), keys, None)
        .await
        .expect("reconnect");
    assert_eq!(data(&get(&restarted, &path).await, "title"), "New edit");
    let (archive, _) = restarted.previous_backup().await.expect("earlier ZIP");
    assert!(
        archive
            .windows(b"Original edit".len())
            .any(|part| part == b"Original edit")
    );
    let (replacement, slots) = new_vault();
    assert_eq!(
        code(phone.replace_key(replacement, slots).await),
        "RECOVERY_PENDING"
    );
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn a_restored_viewer_keeps_the_earlier_shared_copy_without_replaying_edits(pool: DbPool) {
    let (router, user, root) = raw_sessions_with_storage(pool.clone(), None).await;
    let lines = [&user, &root].map(|session| line(&router, session, false));
    let [(phone, owner_keys), (member, member_keys)] =
        friends([&lines[0], &lines[1]], [&user, &root]).await;
    let (id, tasks) = project(&phone, "Garden", "Prepare").await;
    share(&phone, id, "root", &member).await;
    let path = format!("{PROJECTS}/{id}");
    let grant = format!("{path}/members/{}", me(&root).id);
    ask(&phone, "PATCH", &grant, "", json!({"role":"viewer"})).await;
    member.sync().await.expect("viewing the project");
    let space = space_of(&pool, id).await;
    run(
        &pool,
        "CREATE TABLE old_records AS TABLE sealed_records;
         CREATE TABLE old_spaces AS TABLE sealed_spaces;
         CREATE TABLE old_roles AS SELECT space_id, account_id, role FROM sealed_members",
    )
    .await;

    // Both devices see the edit under the later role. The group stays the same.
    ask(&phone, "PATCH", &grant, "", json!({"role":"editor"})).await;
    member.sync().await.expect("editor access");
    let add = async |device: &Engine<Line>, title: &str| {
        let header = get(device, &path).await;
        ask(
            device,
            "POST",
            &tasks,
            data(&header, "revision"),
            json!({"title":title}),
        )
        .await
    };
    let edit = add(&member, "Later edit").await;
    let prior = data(&edit, "id").parse::<Uuid>().expect("task ID");
    member.sync().await.expect("cache the edit");
    phone.sync().await.expect("read the edit");
    let copies = [lines[0].kept(space).await, lines[1].kept(space).await];
    for copy in &copies {
        assert!(copy.iter().any(|row| row.id == prior));
    }
    let seen = member.seen().await;
    drop(member);

    restore(&pool).await;
    run(
        &pool,
        "UPDATE sealed_members m SET role = o.role FROM old_roles o
         WHERE (m.space_id, m.account_id) = (o.space_id, o.account_id);
         UPDATE sealed_spaces SET previous_history=history, history=gen_random_uuid(), restore_seq=seq",
    )
    .await;
    let laptop = Engine::open(line(&router, &user, false), me(&user), owner_keys, None)
        .await
        .expect("restored account");
    add(&laptop, "Water").await;
    add(&laptop, "Harvest").await;
    phone.sync().await.expect("read the new history");
    let viewer = Engine::open(lines[1].clone(), me(&root), member_keys, Some(seen))
        .await
        .expect("reopen after restore");
    let shared = get(&viewer, "/api/v1/shared").await;
    assert_eq!(shared["data"]["projects"][0]["role"], "viewer");
    let header = get(&viewer, &path).await;
    let denied = try_ask(
        &viewer,
        "POST",
        &tasks,
        data(&header, "revision"),
        json!({"title":"Wait"}),
    )
    .await;
    assert_eq!(denied.status, 403);
    for (index, device) in [&phone, &viewer].into_iter().enumerate() {
        assert!(
            device
                .problems()
                .await
                .iter()
                .any(|problem| problem.code == "WENT_BACK")
        );
        assert_eq!(lines[index].kept(space).await, copies[index]);
    }
    laptop.sync().await.expect("compare the current work");
    for device in [&phone, &viewer, &laptop] {
        assert_eq!(
            titles(device, &tasks).await,
            ["Prepare", "Water", "Harvest"]
        );
    }
    assert!(!sealed_in(&pool, space).await.contains(&prior));
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn renewing_the_owner_key_after_a_restore_keeps_both_earlier_shared_copies(pool: DbPool) {
    let (router, user, root) = raw_sessions_with_storage(pool.clone(), None).await;
    let lines = [&user, &root].map(|session| line(&router, session, false));
    let [(phone, owner_keys), (member, member_keys)] =
        private_friends([&lines[0], &lines[1]], [&user, &root]).await;
    let (id, tasks) = project(&phone, "Garden", "Prepare").await;
    share(&phone, id, "root", &member).await;
    let space = space_of(&pool, id).await;
    run(
        &pool,
        "CREATE TABLE old_records AS TABLE sealed_records;
         CREATE TABLE old_spaces AS TABLE sealed_spaces",
    )
    .await;

    let add = async |device: &Engine<Line>, title: &str| {
        let header = get(device, &format!("{PROJECTS}/{id}")).await;
        ask(
            device,
            "POST",
            &tasks,
            data(&header, "revision"),
            json!({"title":title}),
        )
        .await
    };
    let edit = add(&member, "Later edit").await;
    let prior = data(&edit, "id").parse::<Uuid>().expect("task ID");
    member.sync().await.expect("cache the edit");
    phone.sync().await.expect("read the edit");
    let copies = [lines[0].kept(space).await, lines[1].kept(space).await];
    for copy in &copies {
        assert!(copy.iter().any(|row| row.id == prior));
    }
    let owner_seen = phone.seen().await;
    let member_seen = member.seen().await;
    let before = sealed_under(&pool, &space.to_string()).await;
    drop((phone, member));

    // The group and the members have not changed at restore time. The owner
    // replaces the key on a fresh device before either cached device returns.
    restore(&pool).await;
    run(
        &pool,
        "UPDATE sealed_spaces SET previous_history=history, history=gen_random_uuid(), restore_seq=seq",
    )
    .await;
    let laptop = Engine::open(line(&router, &user, false), me(&user), owner_keys, None)
        .await
        .expect("restored account");
    let (keys, slots) = new_vault();
    laptop
        .replace_key(keys.clone(), slots)
        .await
        .expect("replace key");
    add(&laptop, "Water").await;
    let after = sealed_under(&pool, &space.to_string()).await;
    assert!(after.iter().any(|kid| !before.contains(kid)));

    let phone = Engine::open(lines[0].clone(), me(&user), keys, Some(owner_seen))
        .await
        .expect("unlock with the new key");
    let member = Engine::open(lines[1].clone(), me(&root), member_keys, Some(member_seen))
        .await
        .expect("reopen after restore");
    let owner = me(&user).id;
    assert!(
        member
            .problems()
            .await
            .iter()
            .any(|problem| problem.code == "KEY_CHANGED" && problem.account == Some(owner)),
        "{:?}",
        member.problems().await
    );
    assert_eq!(lines[1].kept(space).await, copies[1]);
    let key = member.key_of(owner).await.expect("key").expect("owner");
    let contact = laptop
        .key_of(me(&root).id)
        .await
        .expect("key")
        .expect("member");
    assert_eq!(key.standing, "changed");
    assert_eq!(key.code, contact.own);
    member
        .accept_key(owner, &key.code, true)
        .await
        .expect("verified");

    for (index, device) in [&phone, &member].into_iter().enumerate() {
        device.sync().await.expect("read current shared work");
        let problems = device.problems().await;
        assert!(problems.iter().any(|problem| problem.code == "WENT_BACK"));
        assert!(problems.iter().all(|problem| problem.code != "KEY_CHANGED"));
        assert_eq!(lines[index].kept(space).await, copies[index]);
    }
    laptop.sync().await.expect("compare the current work");
    for device in [&phone, &member, &laptop] {
        assert_eq!(titles(device, &tasks).await, ["Prepare", "Water"]);
    }
    assert!(!sealed_in(&pool, space).await.contains(&prior));
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn a_removed_shared_space_is_not_recreated_by_the_owners_old_copy(pool: DbPool) {
    let (router, user, root) = raw_sessions_with_storage(pool.clone(), None).await;
    let lines = [&user, &root].map(|session| line(&router, session, false));
    let [(owner, _), (editor, _)] = friends([&lines[0], &lines[1]], [&user, &root]).await;
    let (beds, tasks) = project(&owner, "Beds", "Dig").await;
    owner.sync().await.expect("snapshot");
    back_up(&pool).await;
    share(&owner, beds, "root", &editor).await;
    owner.sync().await.expect("shared");
    editor.sync().await.expect("joined");
    let shared = space_of(&pool, beds).await;
    let kept = lines[0].kept(shared).await;
    assert!(!kept.is_empty());
    let earlier_guest = lines[1].kept(shared).await;
    assert!(!earlier_guest.is_empty());
    restore(&pool).await;
    run(&pool, "DELETE FROM sealed_spaces WHERE id NOT IN (SELECT id FROM old_spaces);
        UPDATE sealed_spaces SET previous_history=history, history=gen_random_uuid(), restore_seq=seq").await;
    owner.sync().await.expect("owner sees restore");
    editor.sync().await.expect("member sees restore");
    assert_eq!(lines[0].kept(shared).await, kept);
    assert_eq!(lines[1].kept(shared).await, earlier_guest);
    assert!(
        editor
            .problems()
            .await
            .iter()
            .any(|issue| issue.code == "WENT_BACK")
    );
    assert_eq!(titles(&owner, &tasks).await, ["Dig"]);
    assert_eq!(
        try_ask(&editor, "GET", &tasks, "", Value::Null)
            .await
            .status,
        404
    );
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM sealed_spaces WHERE record_id=$1")
        .bind(beds)
        .fetch_one(&pool)
        .await
        .expect("spaces");
    assert_eq!(count, 0);
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn an_older_circle_of_people_is_refused(pool: DbPool) {
    const SHARING: &str = "/api/auth/sharing";
    let (router, user, root) = raw_sessions_with_storage(pool, None).await;
    let lines = [&user, &root].map(|session| line(&router, session, false));
    let client = Client {
        router: &router,
        token: data(&user, "token"),
    };
    let missing = client.get(SHARING).await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND);
    assert_eq!(missing.body["code"], "VAULT_MISSING");
    let (owner, keys) = start_private(&lines[0], &user).await;
    let older = client.get(SHARING).await;
    assert_eq!(older.status, StatusCode::OK);
    start(&lines[1], &root).await;
    let key = owner.key_of(me(&root).id).await.expect("key").expect("key");
    let accepted = owner.accept_key(me(&root).id, &key.code, true).await;
    accepted.expect("accepted");
    let seen = owner.seen().await;
    let seen: Seen = serde_json::from_value(json!(seen)).expect("it is kept as JSON");
    let open = |seen| Engine::open(lines[0].clone(), me(&user), keys.clone(), seen);
    open(Some(seen.clone())).await.expect("opens");

    // Replay the provider's actual older and missing answers without changing
    // either account or letting the device re-create a missing identity.
    let replay = |answer: crate::Reply| {
        lines[0].impostor.replace(Some(Rc::new(move |call| {
            (call.method == "GET" && call.path == SHARING)
                .then(|| reply(answer.status.as_u16(), &answer.body))
        })));
    };
    replay(older);
    let refused = open(Some(seen.clone())).await.err().expect("refused");
    assert!(matches!(refused, Fault::Vault(VaultError::Rollback)));
    replay(missing);
    let refused = open(Some(seen.clone())).await.err().expect("refused");
    assert!(
        matches!(refused, Fault::Refused(reply) if reply.status == 404 && reply.code() == Some("VAULT_MISSING"))
    );
    lines[0].impostor.replace(None);
    open(Some(seen.clone()))
        .await
        .expect("current circle still opens");

    // A confirmed start-over invalidates an older circle and its remembered key.
    Engine::start_over(&lines[0], &keys.kid().to_string())
        .await
        .expect("start over");
    let (owner, lost) = start(&lines[0], &user).await;
    let again = Engine::open(lines[0].clone(), me(&user), lost.clone(), Some(seen)).await;
    assert_eq!(code(again), "ENCRYPTION_STARTED_OVER");

    // Whoever has a key that was replaced since could make a sharing key and people of their own.
    let seen = owner.seen().await;
    let (next, slots) = new_vault();
    let replaced = owner.replace_key(next.clone(), slots).await;
    replaced.expect("new key");
    let forged = Identity::generate(&mut OsRandom, account(&user))
        .and_then(|identity| identity.save(&mut OsRandom, &lost, &Trust::new(), 99))
        .expect("a sharing key");
    let forged = json!(forged);
    lines[0].lie.replace(Some(Rc::new(move |path, body| {
        if path == "/api/auth/sharing" {
            let stored = body["data"].as_object_mut().expect("sharing");
            stored.extend(forged.as_object().expect("sharing").clone());
            stored.insert("revision".to_owned(), json!(100));
        }
    })));
    let open = || {
        Engine::open(
            lines[0].clone(),
            me(&user),
            next.clone(),
            Some(seen.clone()),
        )
    };
    let refused = open().await.err().expect("refused");
    assert!(matches!(refused, Fault::Vault(VaultError::OtherKey)));
    // A new device knows nothing of the account and refuses it too.
    let refused = Engine::open(lines[0].clone(), me(&user), next.clone(), None).await;
    let refused = refused.err().expect("refused");
    assert!(matches!(refused, Fault::Vault(VaultError::OtherKey)));
    lines[0].lie.replace(None);
    open().await.expect("opens");
}

pub fn reply(status: u16, body: &Value) -> Reply {
    Reply {
        status,
        headers: Vec::new(),
        body: body.to_string().into_bytes(),
    }
}

/// Whoever found a device has its keys, also after the owner replaced them.
#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn replaced_keys_read_nothing_new_of_a_shared_project(pool: DbPool) {
    let (router, user, root) = raw_sessions_with_storage(pool.clone(), None).await;
    let lines = [&user, &root].map(|session| line(&router, session, false));
    let [(owner, _), (member, _)] = private_friends([&lines[0], &lines[1]], [&user, &root]).await;
    let found = owner.keys().await;
    let (garden, tasks) = project(&owner, "Garden", "Dig").await;
    share(&owner, garden, "root", &member).await;
    let space = space_of(&pool, garden).await;
    let client = Client {
        router: &router,
        token: data(&user, "token"),
    };
    let group = async || {
        let path = format!("/api/auth/sharing/groups/{space}");
        let state = client.get(&path).await.body["data"].clone();
        serde_json::from_value(state).expect("group state")
    };
    let stored = client.get("/api/auth/sharing").await.body["data"].clone();
    let stored: Sharing = serde_json::from_value(stored).expect("sharing state");
    let (us, id) = (account(&user), space.to_string());
    let (identity, trust) = stored
        .open(&found, us, 0, Access::EndToEnd)
        .expect("the found keys");
    let before = read_group(
        &identity,
        &found,
        &mut trust.clone(),
        Access::EndToEnd,
        &id,
        group().await,
    )
    .expect("they open the project");

    let (keys, slots) = new_vault();
    owner.replace_key(keys, slots).await.expect("new keys");
    let path = format!("{PROJECTS}/{garden}");
    let current = get(&owner, &path).await;
    let title = json!({"title":"Orchard"});
    ask(&owner, "PATCH", &path, data(&current, "revision"), title).await;

    let state = group().await;
    assert!(
        read_group(
            &identity,
            &found,
            &mut trust.clone(),
            Access::EndToEnd,
            &id,
            state
        )
        .is_none()
    );
    let sealed: String =
        sqlx::query_scalar("SELECT kid FROM sealed_records WHERE space_id=$1 AND id=$2")
            .bind(space)
            .bind(garden)
            .fetch_one(&pool)
            .await
            .expect("the new title");
    assert_ne!(sealed, before.keys().kid().to_string());

    // The member compares the new code before anything new opens.
    member.sync().await.expect("sync");
    let changed = member.problems().await;
    assert!(
        changed
            .iter()
            .any(|problem| problem.code == "KEY_CHANGED" && problem.account == Some(me(&user).id)),
        "{changed:?}"
    );
    let key = member
        .key_of(me(&user).id)
        .await
        .expect("key")
        .expect("key");
    assert_eq!(key.standing, "changed");
    let accepted = member.accept_key(me(&user).id, &key.code, true).await;
    accepted.expect("accepted");
    member.sync().await.expect("sync");
    assert_eq!(data(&get(&member, &path).await, "title"), "Orchard");
    assert_eq!(titles(&member, &tasks).await, ["Dig"]);
    for device in [&owner, &member] {
        device.sync().await.expect("sync");
        assert_eq!(device.problems().await, []);
    }
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn a_group_checkpoint_survives_reopening_before_another_rotation(pool: DbPool) {
    let (router, user, root) = raw_sessions_with_storage(pool, None).await;
    let lines = [&user, &root].map(|session| line(&router, session, false));
    let [(owner, _), (member, _)] = friends([&lines[0], &lines[1]], [&user, &root]).await;
    let (garden, tasks) = project(&owner, "Garden", "Dig").await;
    share(&owner, garden, "root", &member).await;

    let (keys, slots) = new_vault();
    owner
        .replace_key(keys.clone(), slots)
        .await
        .expect("new keys");
    member.sync().await.expect("read the renewed group");
    let seen = owner.seen().await;
    assert!(seen.sealed_groups.is_some());
    let owner = Engine::open(lines[0].clone(), me(&user), keys, Some(seen))
        .await
        .expect("reopen with the sealed group checkpoint");
    let (next, slots) = new_vault();
    owner.replace_key(next, slots).await.expect("replace again");
    member.sync().await.expect("read the latest group");
    assert_eq!(titles(&owner, &tasks).await, ["Dig"]);
    assert_eq!(titles(&member, &tasks).await, ["Dig"]);
}

/// A server's missing vault and contradictory status never reopen planning in plaintext.
#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn a_disappearing_vault_exposes_no_plaintext(pool: DbPool) {
    let (router, user, _) = raw_sessions_with_storage(pool, None).await;
    let device = line(&router, &user, false);
    let (owner, keys) = start(&device, &user).await;
    let (diary, tasks) = project(&owner, "Diary", "Secret").await;
    let seen = owner.seen().await;
    let asked = Rc::new(RefCell::new(Vec::new()));
    let calls = Rc::clone(&asked);
    device.impostor.replace(Some(Rc::new(move |call: &Call| {
        calls
            .borrow_mut()
            .push((call.method.clone(), call.path.clone()));
        match call.path.split('?').next().unwrap_or_default() {
            "/api/auth/vault" => Some(reply(404, &json!({"code":"VAULT_MISSING"}))),
            "/api/auth/vault/retired" => Some(reply(200, &json!({"total":0,"items":[]}))),
            "/api/v1/sealed" => Some(reply(
                200,
                &json!({"data":{"available":true,"encrypted":false}}),
            )),
            _ => None,
        }
    })));
    for seen in [Some(seen), None] {
        let opened = Engine::open(device.clone(), me(&user), keys.clone(), seen).await;
        assert_eq!(code(opened), "ENCRYPTION_UNPROVEN");
    }
    let path = format!("{PROJECTS}/{diary}");
    let edit = json!({"title":"Readable"});
    let refused = try_ask(&owner, "PATCH", &path, "2", edit).await;
    assert!(!refused.is_success());
    let _ = owner.sync().await;
    assert!(asked.borrow().iter().all(|(method, _)| method == "GET"));

    device.impostor.replace(None);
    let reopened = Engine::open(device.clone(), me(&user), keys, None)
        .await
        .expect("opens");
    assert_eq!(titles(&reopened, &tasks).await, ["Secret"]);
    assert_eq!(data(&get(&reopened, &path).await, "title"), "Diary");
}
