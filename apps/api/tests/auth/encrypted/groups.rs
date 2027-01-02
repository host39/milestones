//! Goal sharing changes the whole subtree, preserving independent project grants.

use super::*;
use crate::encrypted::lies::{friends, share};

const GOALS: &str = "/api/v1/goals";

/// Only count commits that publish group updates. Record maintenance may follow a removal.
type Changes = Rc<RefCell<Vec<(usize, usize, usize)>>>;

fn observe(wire: &Line) -> Changes {
    let changes = Rc::new(RefCell::new(Vec::new()));
    let recorded = Rc::clone(&changes);
    wire.impostor.replace(Some(Rc::new(move |call| {
        if call.method == "POST"
            && matches!(
                call.path.as_str(),
                "/api/v1/sealed/changes" | "/api/v1/sealed/restore"
            )
            && let Payload::Json(body) = &call.payload
        {
            let batch: SaveSealedRequest = serde_json::from_str(body).expect("write");
            if let Some(sharing) = batch.sharing
                && let Some(groups) = sharing.groups
            {
                let updates = groups["groups"].as_array().expect("group edits");
                recorded.borrow_mut().push((
                    updates.len(),
                    sharing.spaces.len(),
                    batch.changes.len(),
                ));
            }
        }
        None
    })));
    changes
}

pub(super) async fn share_goal(owner: &Engine<Line>, goal: &str, member: &Engine<Line>) {
    share_with(owner, goal, member, "root").await;
}

async fn share_with(owner: &Engine<Line>, goal: &str, member: &Engine<Line>, name: &str) {
    let path = format!("{GOALS}/{goal}/members");
    ask(
        owner,
        "POST",
        &path,
        "",
        json!({"account":name,"role":"viewer"}),
    )
    .await;
    member.sync().await.expect("read invitation");
    let list = get(member, "/api/v1/invitations").await;
    assert_eq!(list["items"][0]["id"], goal);
    ask(
        member,
        "POST",
        &format!("/api/v1/invitations/{goal}/accept"),
        "",
        Value::Null,
    )
    .await;
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn declining_all_invitations_preserves_an_accepted_share(pool: DbPool) {
    let (router, user, root) = raw_sessions_with_storage(pool, None).await;
    let wires = [&user, &root].map(|session| line(&router, session, false));
    let [(owner, _), (member, _)] = friends([&wires[0], &wires[1]], [&user, &root]).await;
    let accepted = create(&owner, GOALS, json!({"title":"Accepted"})).await;
    share_goal(&owner, &accepted, &member).await;
    for title in ["Pending A", "Pending B"] {
        let goal = create(&owner, GOALS, json!({"title":title})).await;
        ask(
            &owner,
            "POST",
            &format!("{GOALS}/{goal}/members"),
            "",
            json!({"account":"root","role":"viewer"}),
        )
        .await;
    }
    member.sync().await.unwrap();
    assert_eq!(get(&member, "/api/v1/invitations").await["total"], 2);

    let send = async |path: String| {
        wires[1]
            .send(Call {
                method: "DELETE".to_owned(),
                path,
                headers: Vec::new(),
                payload: Payload::Empty,
            })
            .await
            .unwrap()
    };
    assert_eq!(
        send("/api/auth/sharing/invitations".to_owned())
            .await
            .status,
        404
    );
    let path = "/api/v1/sealed/invitations";
    assert_eq!(
        send(format!("{path}?accountHistory={}", Uuid::now_v7()))
            .await
            .status,
        409
    );
    assert_eq!(get(&member, "/api/v1/invitations").await["total"], 2);

    let spaces = wires[1]
        .send(Call {
            method: "GET".to_owned(),
            path: "/api/v1/sealed/spaces".to_owned(),
            headers: Vec::new(),
            payload: Payload::Empty,
        })
        .await
        .unwrap();
    let spaces: Value = serde_json::from_slice(&spaces.body).unwrap();
    let history = spaces["data"]["spaces"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["id"] == json!(member.account()))
        .unwrap()["history"]
        .as_str()
        .unwrap();
    let current = format!("{path}?accountHistory={history}");
    assert_eq!(send(current.clone()).await.status, 204);
    assert_eq!(send(current).await.status, 204);
    member.sync().await.unwrap();
    assert_eq!(get(&member, "/api/v1/invitations").await["total"], 0);
    assert_eq!(
        get(&member, &format!("{GOALS}/{accepted}")).await["data"]["title"],
        "Accepted"
    );
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn a_goal_and_its_project_are_one_request_each(pool: DbPool) {
    let (router, user, _) = raw_sessions_with_storage(pool.clone(), None).await;
    let wire = line(&router, &user, false);
    let (owner, _) = start(&wire, &user).await;
    let changes = observe(&wire);
    let goal = create(&owner, GOALS, json!({"title":"Garden"})).await;
    let project = create(&owner, PROJECTS, json!({"title":"Paths","goalId":goal})).await;
    let goal = goal.parse::<Uuid>().expect("goal ID");
    let project = project.parse::<Uuid>().expect("project ID");
    let [
        (goal_edits, goal_places, goal_records),
        (project_edits, project_places, project_records),
    ] = changes.borrow()[..]
    else {
        panic!("one transactional write per creation");
    };
    assert_eq!(
        (goal_edits, goal_places, project_edits, project_places),
        (1, 1, 1, 1)
    );
    assert!(goal_records > 0 && project_records > 0);

    let read_group = |id| {
        sqlx::query_as::<_, (Option<Uuid>, i64, String)>(
            "SELECT parent_id, epoch, kid FROM auth.sharing_groups WHERE id = $1",
        )
        .bind(id)
        .fetch_one(&pool)
    };
    let (parent, goal_epoch, goal_kid) = read_group(goal).await.expect("goal group");
    let (project_parent, project_epoch, project_kid) =
        read_group(project).await.expect("project group");
    assert_eq!((parent, project_parent), (None, Some(goal)));
    assert_eq!((goal_epoch, project_epoch), (0, 0));
    assert_ne!(goal_kid, project_kid);
    assert!(lies::sealed_in(&pool, goal).await.contains(&goal));
    assert!(lies::sealed_in(&pool, project).await.contains(&project));
    let private = lies::sealed_in(&pool, owner.account()).await;
    assert!(!private.contains(&goal) && !private.contains(&project));
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn refused_and_unacknowledged_new_project_writes_reconcile_once(pool: DbPool) {
    let (router, user, _) = raw_sessions_with_storage(pool, None).await;
    let wire = line(&router, &user, false);
    let (owner, _) = start(&wire, &user).await;

    wire.sharing_write_error.set(Some(422));
    let refused = try_ask(&owner, "POST", PROJECTS, "", json!({"title":"Refused"})).await;
    assert_eq!(refused.status, 422);
    owner.sync().await.expect("read after refusal");
    assert!(titles(&owner, PROJECTS).await.is_empty());
    assert!(owner.problems().await.is_empty());

    wire.lose_group_answer.set(true);
    let lost = try_ask(&owner, "POST", PROJECTS, "", json!({"title":"Committed"})).await;
    assert_eq!(lost.code(), Some("OFFLINE"));
    owner.sync().await.expect("read the committed project");
    assert_eq!(titles(&owner, PROJECTS).await, ["Committed"]);
    assert!(owner.problems().await.is_empty());
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn a_goal_with_forty_projects_is_shared_with_one_change(pool: DbPool) {
    let (router, user, root) = raw_sessions_with_storage(pool.clone(), None).await;
    let wires = [&user, &root].map(|session| line(&router, session, false));
    let [(owner, _), (member, _)] = friends([&wires[0], &wires[1]], [&user, &root]).await;
    let goal = create(&owner, GOALS, json!({"title":"Garden"})).await;
    let mut projects = Vec::new();
    for index in 1..=40 {
        let title = format!("Bed {index}");
        let project = create(&owner, PROJECTS, json!({"title":title,"goalId":goal})).await;
        projects.push((project, title));
    }
    let id = goal.parse::<Uuid>().expect("goal ID");
    let positions = || {
        sqlx::query_as::<_, (Uuid, i64)>(
            "SELECT id, seq FROM sealed_spaces WHERE id=$1 OR goal_id=$1 ORDER BY id",
        )
        .bind(id)
        .fetch_all(&pool)
    };
    let before = positions().await.expect("private record positions");
    let changes = observe(&wires[0]);
    share_goal(&owner, &goal, &member).await;
    let [(edits, places, records)] = changes.borrow()[..] else {
        panic!("expected a single sharing write")
    };
    assert_eq!((edits, places), (41, 0));
    assert!(records <= 1, "only the private contact may be written");
    assert_eq!(positions().await.expect("shared record positions"), before);
    for (project, title) in projects {
        let shared = get(&member, &format!("{PROJECTS}/{project}")).await;
        assert_eq!(data(&shared, "title"), title);
    }
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn cached_project_reopens_after_each_first_share(pool: DbPool) {
    let (router, user, root) = raw_sessions_with_storage(pool, None).await;
    let wires = [&user, &root].map(|session| line(&router, session, false));
    let [(owner, keys), (member, _)] = friends([&wires[0], &wires[1]], [&user, &root]).await;
    let goal = create(&owner, GOALS, json!({"title":"Garden"})).await;
    let id = create(&owner, PROJECTS, json!({"title":"Paths","goalId":goal})).await;
    let path = format!("{PROJECTS}/{id}");
    let tasks = format!("{path}/tasks");
    ask(&owner, "POST", &tasks, "1", json!({"title":"Pave"})).await;

    let offline_wire = line(&router, &user, false);
    let read = async |seen| {
        let device = Engine::open(offline_wire.clone(), me(&user), keys.clone(), seen)
            .await
            .expect("an owner reopens the cached project");
        assert_eq!(data(&get(&device, &path).await, "goalId"), goal);
        assert_eq!(titles(&device, &tasks).await, ["Pave"]);
        device.seen().await
    };
    let before = read(None).await;
    share(&owner, id.parse().expect("project ID"), "root", &member).await;
    let detached = read(Some(before)).await;
    share_goal(&owner, &goal, &member).await;
    read(Some(detached)).await;
    assert_eq!(titles(&member, &tasks).await, ["Pave"]);
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn a_private_repair_cannot_commit_after_the_first_share(pool: DbPool) {
    let (router, user, root) = raw_sessions_with_storage(pool, None).await;
    let wires = [&user, &root].map(|session| line(&router, session, false));
    let [(owner, _), (member, _)] = friends([&wires[0], &wires[1]], [&user, &root]).await;
    let (id, tasks) = super::lies::project(&owner, "Garden", "Before").await;
    let path = format!("{PROJECTS}/{id}");
    let revision = data(&get(&owner, &path).await, "revision").to_owned();
    let pending = Rc::new(RefCell::new(None));
    let capture = Rc::clone(&pending);
    let wire = wires[0].clone();
    let suspend = wire.left.clone();
    wire.impostor.replace(Some(Rc::new(move |call| {
        if call.path == "/api/v1/sealed/changes" && call.method == "POST" {
            *capture.borrow_mut() = Some(call.clone());
            suspend.set(Some(0));
        }
        None
    })));
    let unsent = try_ask(
        &owner,
        "POST",
        &tasks,
        &revision,
        json!({"title":"Stale repair"}),
    )
    .await;
    assert_eq!(unsent.code(), Some("OFFLINE"));
    wire.impostor.replace(None);
    wire.left.set(None);

    share(&owner, id, "root", &member).await;
    let mut call = pending.take().expect("captured request");
    let Payload::Json(body) = &mut call.payload else {
        panic!("sealed request");
    };
    let mut batch: SaveSealedRequest = serde_json::from_str(body).expect("sealed write");
    for change in &mut batch.changes {
        change.private_repair = true;
    }
    *body = serde_json::to_string(&batch).expect("guarded write");
    let refused = wire.send(call).await.expect("server response");
    assert_eq!(refused.code(), Some("SEALED_CONFLICT"));
    member.sync().await.expect("project remains readable");
    assert_eq!(titles(&member, &tasks).await, ["Before"]);
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn a_lost_placement_batch_resumes_from_the_committed_spaces(pool: DbPool) {
    use milestones_core::{ProjectFields, ProjectHeader, ProjectStatus, Record};
    use milestones_device::rows::ProjectRow;

    let (router, user, root) = raw_sessions_with_storage(pool.clone(), None).await;
    let wires = [&user, &root].map(|session| line(&router, session, false));
    let [(owner, keys), (member, _)] = friends([&wires[0], &wires[1]], [&user, &root]).await;
    let mut goals = Vec::new();
    for title in ["Garden", "Orchard"] {
        let goal = create(&owner, GOALS, json!({"title":title})).await;
        share_goal(&owner, &goal, &member).await;
        goals.push(goal.parse::<Uuid>().expect("goal ID"));
    }
    owner.sync().await.expect("joined goals");

    // A second device committed private projects before learning the goals were shared.
    let client = Client {
        router: &router,
        token: data(&user, "token"),
    };
    let spaces = client.get("/api/v1/sealed/spaces").await;
    let history = &spaces.body["data"]["spaces"]
        .as_array()
        .unwrap()
        .iter()
        .find(|space| space["id"] == json!(owner.account()))
        .unwrap()["history"];
    let mut records = Vec::new();
    for index in 0..1001 {
        let record = Record::new(owner.account(), None, jiff::Timestamp::UNIX_EPOCH).unwrap();
        let fields = ProjectFields {
            title: format!("Bed {index}"),
            ..ProjectFields::default()
        };
        let header =
            ProjectHeader::restore(record, Some(goals[index % 2]), fields, ProjectStatus::Open)
                .unwrap();
        let project = ProjectRow {
            header,
            assistant_excluded: false,
            samples: BTreeMap::new(),
        };
        let id = record.id().to_string();
        let content = seal(&keys, account(&user), "project", &id, 1, &json!(project));
        records.push(json!({
            "spaceId":owner.account(), "history":history, "kind":"project", "id":id,
            "version":1, "content":content, "fileId":null
        }));
    }
    let saved = client
        .write(
            "POST",
            "/api/v1/sealed/restore",
            None,
            json!({"changes":records}),
        )
        .await;
    assert_eq!(saved.status, StatusCode::OK, "{}", saved.body);

    let changes = observe(&wires[0]);
    wires[0].lose_group_answer.set(true);
    assert_eq!(code(owner.sync().await), "OFFLINE");
    let [(edits, places, records)] = changes.borrow()[..] else {
        panic!("one placement batch");
    };
    assert_eq!((edits, places), (1000, 1000));
    assert!(records >= 2000);
    let private =
        "SELECT count(*) FROM sealed_records WHERE space_id=$1 AND kind='project' AND NOT removed";
    let remaining = || {
        sqlx::query_scalar::<_, i64>(private)
            .bind(owner.account())
            .fetch_one(&pool)
    };
    assert_eq!(remaining().await.unwrap(), 1);

    owner
        .sync()
        .await
        .expect("finish only the remaining placement");
    let [_, (edits, places, records)] = changes.borrow()[..] else {
        panic!("expected two sharing writes")
    };
    assert_eq!((edits, places), (1, 1));
    assert!(records >= 2);
    assert_eq!(remaining().await.unwrap(), 0);
    member
        .sync()
        .await
        .expect("read the projects of both goals");
    let shared = get(&member, "/api/v1/shared").await;
    assert_eq!(shared["data"]["projects"].as_array().unwrap().len(), 1001);
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn removing_a_person_changes_all_keys_with_one_request(pool: DbPool) {
    let (router, user, root) = raw_sessions_with_storage(pool.clone(), None).await;
    let wires = [&user, &root].map(|session| line(&router, session, false));
    let [(owner, _), (member, _)] = friends([&wires[0], &wires[1]], [&user, &root]).await;
    let goal = create(&owner, GOALS, json!({"title":"Garden"})).await;
    let beds = create(&owner, PROJECTS, json!({"title":"Beds","goalId":goal})).await;
    let pond = create(&owner, PROJECTS, json!({"title":"Pond","goalId":goal})).await;
    share(&owner, beds.parse().expect("project"), "root", &member).await;
    share_goal(&owner, &goal, &member).await;
    let person = me(&root).id;
    let old = groups(&pool, owner.account()).await;
    assert_eq!(old.len(), 3);
    let changes = observe(&wires[0]);
    ask(
        &owner,
        "DELETE",
        &format!("{GOALS}/{goal}/members/{person}"),
        "",
        Value::Null,
    )
    .await;
    assert_eq!(changes.borrow().as_slice(), [(3, 0, 0)]);
    let after = groups(&pool, owner.account()).await;
    assert_eq!(after.len(), 3);
    assert!(after.iter().all(|kid| !old.contains(kid)));
    for project in [&beds, &pond] {
        let path = format!("{PROJECTS}/{project}");
        let header = get(&owner, &path).await;
        let task = ask(
            &owner,
            "POST",
            &format!("{path}/tasks"),
            data(&header, "revision"),
            json!({"title":"Later"}),
        )
        .await;
        let kid:String=sqlx::query_scalar("SELECT kid FROM sealed_records WHERE space_id=$1::uuid AND kind='work' AND id=$2::uuid")
        .bind(project)
        .bind(data(&task,"id"))
        .fetch_one(&pool).await.expect("new task");
        assert!(!old.contains(&kid));
        assert!(after.contains(&kid));
    }
    member.sync().await.expect("read changed grants");
    assert_eq!(
        titles(&member, &format!("{PROJECTS}/{beds}/tasks")).await,
        ["Later"]
    );
    for path in [format!("{GOALS}/{goal}"), format!("{PROJECTS}/{pond}")] {
        assert_eq!(
            try_ask(&member, "GET", &path, "", Value::Null).await.status,
            404
        );
    }
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn a_project_moves_between_two_shared_goals(pool: DbPool) {
    let (router, user, root) = raw_sessions_with_storage(pool, None).await;
    let observer = crate::register(&router, "observer", None).await;
    let wires = [&user, &root, &observer].map(|session| line(&router, session, false));
    let [(owner, _), (member, _)] = friends([&wires[0], &wires[1]], [&user, &root]).await;
    let (other, _) = start(&wires[2], &observer).await;
    let first = create(&owner, GOALS, json!({"title":"Garden"})).await;
    let second = create(&owner, GOALS, json!({"title":"House"})).await;
    share_goal(&owner, &first, &member).await;
    share_with(&owner, &second, &other, "observer").await;
    let id = create(&owner, PROJECTS, json!({"title":"Paths","goalId":first})).await;
    let path = format!("{PROJECTS}/{id}");
    let header = get(&owner, &path).await;
    let revision = data(&header, "revision");
    member.sync().await.expect("read the new project");
    assert_eq!(data(&get(&member, &path).await, "title"), "Paths");
    let refused = try_ask(&owner, "PATCH", &path, revision, json!({"goalId":second})).await;
    assert_eq!(refused.code(), Some("SHARING_CONFIRMATION_REQUIRED"));
    let changes = observe(&wires[0]);
    ask(
        &owner,
        "PATCH",
        &path,
        revision,
        json!({"goalId":second,"confirmSharing":true}),
    )
    .await;
    assert_eq!(changes.borrow().len(), 1);
    let (edits, places, records) = changes.borrow()[0];
    assert_eq!((edits, places), (1, 1));
    assert!(records > 0);
    member.sync().await.expect("read removal");
    other.sync().await.expect("read the moved project");
    assert_eq!(
        try_ask(&member, "GET", &path, "", Value::Null).await.status,
        404
    );
    assert_eq!(data(&get(&other, &path).await, "goalId"), second);
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn a_deleted_goal_frees_its_projects_and_ends(pool: DbPool) {
    let (router, user, root) = raw_sessions_with_storage(pool.clone(), None).await;
    let wires = [&user, &root].map(|session| line(&router, session, false));
    let [(owner, _), (member, _)] = friends([&wires[0], &wires[1]], [&user, &root]).await;
    let goal = create(&owner, GOALS, json!({"title":"Garden"})).await;
    let project = create(&owner, PROJECTS, json!({"title":"Paths","goalId":goal})).await;
    share_goal(&owner, &goal, &member).await;
    let goal_path = format!("{GOALS}/{goal}");
    let path = format!("{PROJECTS}/{project}");
    assert_eq!(data(&get(&member, &path).await, "title"), "Paths");
    let header = get(&owner, &goal_path).await;
    ask(
        &owner,
        "DELETE",
        &goal_path,
        data(&header, "revision"),
        Value::Null,
    )
    .await;
    owner.sync().await.expect("end the goal");
    assert_eq!(owner.problems().await, []);
    assert!(get(&owner, &path).await["data"]["goalId"].is_null());
    let ended: bool =
        sqlx::query_scalar("SELECT NOT EXISTS(SELECT 1 FROM sealed_spaces WHERE id=$1::uuid)")
            .bind(&goal)
            .fetch_one(&pool)
            .await
            .expect("goal ended");
    assert!(ended);
    member.sync().await.expect("read removal");
    assert_eq!(
        try_ask(&member, "GET", &path, "", Value::Null).await.status,
        404
    );
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn a_changed_key_does_not_stop_a_removal(pool: DbPool) {
    let (router, user, root) = raw_sessions_with_storage(pool.clone(), None).await;
    let observer = crate::register(&router, "observer", None).await;
    let wires = [&user, &root, &observer].map(|session| line(&router, session, false));
    let [(owner, _), (member, _)] =
        lies::private_friends([&wires[0], &wires[1]], [&user, &root]).await;
    let (other, _) = start_private(&wires[2], &observer).await;
    for (device, id) in [(&owner, other.account()), (&other, owner.account())] {
        let key = device.key_of(id).await.expect("key").expect("contact");
        device
            .accept_key(id, &key.code, true)
            .await
            .expect("accepted");
    }
    let goal = create(&owner, GOALS, json!({"title":"Garden"})).await;
    share_goal(&owner, &goal, &member).await;
    share_with(&owner, &goal, &other, "observer").await;
    owner.sync().await.expect("see both members");
    let (next, slots) = new_vault();
    other
        .replace_key(next, slots)
        .await
        .expect("observer rotates");
    let removed = member.account();
    ask(
        &owner,
        "DELETE",
        &format!("{GOALS}/{goal}/members/{removed}"),
        "",
        Value::Null,
    )
    .await;
    let issues = owner.problems().await;
    assert!(
        issues
            .iter()
            .any(|issue| issue.code == "KEY_CHANGED" && issue.account == Some(other.account())),
        "{issues:?}"
    );
    let project = create(&owner, PROJECTS, json!({"title":"Paths","goalId":goal})).await;
    let path = format!("{PROJECTS}/{project}");
    for device in [&member, &other] {
        device.sync().await.expect("read changed grants");
        assert!(!lies::has_key(&pool, goal.parse().expect("goal"), device.account()).await);
        assert_eq!(
            try_ask(device, "GET", &path, "", Value::Null).await.status,
            404
        );
    }
    let key = owner
        .key_of(other.account())
        .await
        .expect("key")
        .expect("contact");
    owner
        .accept_key(other.account(), &key.code, true)
        .await
        .expect("accept new key");
    assert!(owner.problems().await.is_empty());
    other.sync().await.expect("open with new key");
    assert_eq!(data(&get(&other, &path).await, "title"), "Paths");
    member.sync().await.expect("still removed");
    assert_eq!(
        try_ask(&member, "GET", &path, "", Value::Null).await.status,
        404
    );
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn somebody_who_left_is_invited_again(pool: DbPool) {
    let (router, user, root) = raw_sessions_with_storage(pool.clone(), None).await;
    let wires = [&user, &root].map(|session| line(&router, session, false));
    let [(owner, _), (member, _)] = friends([&wires[0], &wires[1]], [&user, &root]).await;
    let (project, tasks) = lies::project(&owner, "Garden", "Dig").await;
    share(&owner, project, "root", &member).await;
    let members = format!("{PROJECTS}/{project}/members");
    let person = member.account();
    ask(
        &member,
        "DELETE",
        &format!("{members}/{person}"),
        "",
        Value::Null,
    )
    .await;
    owner.sync().await.expect("renew after departure");
    assert!(!lies::has_key(&pool, project, person).await);
    ask(
        &owner,
        "POST",
        &members,
        "",
        json!({"account":"root","role":"editor"}),
    )
    .await;
    member.sync().await.expect("see offer to rejoin");
    let invitations = get(&member, "/api/v1/invitations").await;
    assert_eq!(invitations["total"], 1);
    assert_eq!(invitations["items"][0]["id"], json!(project));
    assert!(!lies::has_key(&pool, project, person).await);
    assert_eq!(
        try_ask(&member, "GET", &tasks, "", Value::Null)
            .await
            .status,
        404
    );
    ask(
        &member,
        "POST",
        &format!("/api/v1/invitations/{project}/accept"),
        "",
        Value::Null,
    )
    .await;
    owner.sync().await.expect("grant the new seat");
    member.sync().await.expect("open with the new seat");
    assert!(lies::has_key(&pool, project, person).await);
    assert_eq!(titles(&member, &tasks).await, ["Dig"]);
    assert!(member.problems().await.is_empty());
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn a_task_move_keeps_its_comment_file_and_account_label(pool: DbPool) {
    let (folder, files) = storage(&pool).await;
    let (router, user, root) = raw_sessions_with_storage(pool, Some((files, 1 << 20))).await;
    let observer = crate::register(&router, "observer", None).await;
    let wires = [&user, &root, &observer].map(|session| line(&router, session, false));
    let [(owner, _), (old_member, _)] = friends([&wires[0], &wires[1]], [&user, &root]).await;
    let (new_member, _) = start(&wires[2], &observer).await;
    let source_goal = create(&owner, GOALS, json!({"title":"Source"})).await;
    let target_goal = create(&owner, GOALS, json!({"title":"Target"})).await;
    share_goal(&owner, &source_goal, &old_member).await;
    share_with(&owner, &target_goal, &new_member, "observer").await;
    let source = create(
        &owner,
        PROJECTS,
        json!({"title":"Before","goalId":source_goal}),
    )
    .await;
    let target = create(
        &owner,
        PROJECTS,
        json!({"title":"After","goalId":target_goal}),
    )
    .await;
    let first = format!("{PROJECTS}/{source}/tasks");
    let project = get(&owner, &format!("{PROJECTS}/{source}")).await;
    let created = ask(
        &owner,
        "POST",
        &first,
        data(&project, "revision"),
        json!({"title":"Carry the notes"}),
    )
    .await;
    let task = data(&created, "id");
    let before = format!("{first}/{task}");
    let label = create(
        &owner,
        "/api/v1/labels",
        json!({"name":"Reference","color":[1,2,3]}),
    )
    .await;
    ask(
        &owner,
        "POST",
        &format!("{before}/label-assignments"),
        "",
        json!({"labelId":label}),
    )
    .await;
    ask(
        &owner,
        "POST",
        &format!("{before}/comments"),
        "",
        json!({"body":"Read this first"}),
    )
    .await;
    let file = owner
        .upload(
            &format!("{before}/attachments"),
            "notes.txt",
            "text/plain",
            b"Notes",
        )
        .await;
    assert!(file.is_success());
    let file: Value = serde_json::from_slice(&file.body).expect("attachment");
    let before_file = format!("{before}/attachments/{}", data(&file, "id"));

    old_member.sync().await.expect("read source");
    let source_labels = get(
        &old_member,
        &format!("{PROJECTS}/{source}/available-labels"),
    )
    .await;
    assert_eq!(source_labels["items"][0]["name"], "Reference");
    assert_eq!(
        old_member
            .download(&before_file)
            .await
            .expect("source file")
            .bytes,
        b"Notes"
    );

    let current = get(&owner, &before).await;
    ask(
        &owner,
        "POST",
        &format!("{before}/move"),
        data(&current, "revision"),
        json!({"projectId":target,"confirmSharing":true}),
    )
    .await;
    old_member.sync().await.expect("read removal");
    new_member.sync().await.expect("receive task");
    assert!(titles(&old_member, &first).await.is_empty());
    assert!(old_member.download(&before_file).await.is_err());
    assert_eq!(
        try_ask(
            &old_member,
            "GET",
            &format!("{before}/comments"),
            "",
            Value::Null
        )
        .await
        .status,
        404
    );
    let source_labels = get(
        &old_member,
        &format!("{PROJECTS}/{source}/available-labels"),
    )
    .await;
    assert_eq!(source_labels["total"], 0);

    let after = format!("{PROJECTS}/{target}/tasks/{task}");
    assert_eq!(
        get(&new_member, &format!("{after}/comments")).await["items"][0]["body"],
        "Read this first"
    );
    assert_eq!(
        get(&new_member, &format!("{after}/label-assignments")).await["items"][0]["labelId"],
        label
    );
    let target_labels = get(
        &new_member,
        &format!("{PROJECTS}/{target}/available-labels"),
    )
    .await;
    assert_eq!(target_labels["items"][0]["name"], "Reference");
    let after_file = format!("{after}/attachments/{}", data(&file, "id"));
    assert_eq!(
        new_member
            .download(&after_file)
            .await
            .expect("moved file")
            .bytes,
        b"Notes"
    );
    tokio::fs::remove_dir_all(folder)
        .await
        .expect("clean fixture");
}
