//! A whole edit crosses the network once, including every task and its history.

use std::rc::Rc;

use jiff::Timestamp;
use milestones_client::{BackupChoice, Engine, Payload, Reply};
use milestones_contracts::sealed::SaveSealedRequest;
use milestones_core::{Edit, WorkFields, WorkParent};
use milestones_database::DbPool;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::data;
use crate::encrypted::{Line, PROJECTS, ask, create, get, line, me, start, try_ask};
use crate::resources::raw_sessions_with_storage;

async fn add_tasks(engine: &Engine<Line>, owner: Uuid, project: Uuid, count: i64) {
    let services = engine.services();
    let parent = WorkParent::Project(project);
    let add = async || {
        let header = services
            .projects
            .get(owner, project)
            .await
            .expect("project");
        let initial = header.record().revision();
        for index in 0..count {
            let edit = Edit {
                owner,
                actor: owner,
                id: project,
                expected_revision: initial + index,
                at: Timestamp::now(),
            };
            let fields = WorkFields {
                title: format!("Task {}", initial + index),
                ..WorkFields::default()
            };
            services
                .work
                .create(parent, edit, None, fields)
                .await
                .expect("task");
        }
        ((), true)
    };
    engine.change(add).await.expect("one edit");
}

async fn backup(engine: &Engine<Line>) -> (u32, u32) {
    let all = BackupChoice {
        projects: None,
        include_attachments: true,
    };
    let archive = engine.back_up(&all, None).await.expect("readable backup");
    let preview = engine
        .preview_backup(archive, None)
        .await
        .expect("can restore");
    assert_eq!(engine.problems().await, []);
    (preview.projects, preview.tasks)
}

// Allow the current-key check before the edit. Lose only the request carrying
// the entire edit, or its answer, according to how this device's line was set up.
async fn interrupt_write(wire: &Line, tasks: usize, edit: impl Future<Output = Reply>) {
    let left = Rc::clone(&wire.left);
    wire.impostor.replace(Some(Rc::new(move |call| {
        if matches!(
            call.path.as_str(),
            "/api/v1/sealed/changes" | "/api/v1/sealed/restore"
        ) {
            assert_eq!(call.method, "POST");
            assert_eq!(call.path, "/api/v1/sealed/restore");
            let Payload::Json(body) = &call.payload else {
                panic!("expected an encrypted batch");
            };
            let batch: SaveSealedRequest = serde_json::from_str(body).expect("sealed edit");
            let work: std::collections::BTreeSet<_> = batch
                .changes
                .iter()
                .filter(|row| row.kind == "work")
                .map(|row| row.id)
                .collect();
            assert_eq!(work.len(), tasks);
            assert_eq!(left.replace(Some(0)), None, "more than one write");
        }
        None
    })));
    let lost = edit.await;
    wire.impostor.take();
    assert_eq!(
        wire.left.take(),
        Some(0),
        "edit never sent: {:?}",
        lost.code()
    );
    assert_eq!(lost.code(), Some("OFFLINE"));
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn a_lost_request_or_answer_never_leaves_a_partial_copy_or_deletion(pool: DbPool) {
    let (router, user, _) = raw_sessions_with_storage(pool, None).await;
    let before = line(&router, &user, false);
    let after = line(&router, &user, true);
    let (first, keys) = start(&before, &user).await;
    let owner = me(&user).id;
    let project = create(&first, PROJECTS, json!({"title":"Plants"})).await;
    let id = project.parse().expect("project ID");
    let path = format!("{PROJECTS}/{project}");
    // The supported maximum, including its activity, is more than 1000 records.
    add_tasks(&first, owner, id, 1_200).await;
    let second = Engine::open(after.clone(), me(&user), keys, None)
        .await
        .expect("opens");
    first.sync().await.expect("same snapshot");
    let reopened = async || {
        let fresh = Engine::connect(line(&router, &user, false), me(&user), None, None)
            .await
            .expect("reopen without a cached snapshot");
        let page = get(&fresh, PROJECTS).await;
        let mut names = Vec::new();
        for row in page["items"].as_array().expect("projects") {
            let id = row["id"].as_str().expect("project ID");
            let tasks = format!("{PROJECTS}/{id}/tasks");
            assert_eq!(get(&fresh, &tasks).await["total"], 1_200);
            names.push(row["title"].as_str().expect("title").to_owned());
        }
        assert_eq!(fresh.problems().await, []);
        names.sort_unstable();
        names
    };
    let copy = format!("{path}/copy");
    let body = json!({"title":"Copy","includeTasks":true});
    for (device, wire, expected) in [(&first, &before, (1, 1_200)), (&second, &after, (2, 2_400))] {
        interrupt_write(
            wire,
            1_200,
            try_ask(device, "POST", &copy, "", body.clone()),
        )
        .await;
        assert_eq!(backup(&first).await, expected);
    }
    assert_eq!(reopened().await, ["Copy", "Plants"]);
    add_tasks(&first, owner, id, 1).await;
    let refused = try_ask(&first, "POST", &copy, "", body).await;
    assert_eq!(refused.code(), Some("COPY_LIMIT"));
    assert_eq!(backup(&first).await, (2, 2_401));
    second.sync().await.expect("same snapshot");
    let tag = data(&get(&first, &path).await, "revision").to_owned();
    for (device, wire, expected) in [(&first, &before, (2, 2_401)), (&second, &after, (1, 1_200))] {
        interrupt_write(
            wire,
            1_201,
            try_ask(device, "DELETE", &path, &tag, Value::Null),
        )
        .await;
        assert_eq!(backup(&first).await, expected);
    }
    assert_eq!(reopened().await, ["Copy"]);
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn an_edit_by_an_editor_does_not_split_a_copy_or_a_deletion(pool: DbPool) {
    let (router, user, root) = raw_sessions_with_storage(pool, None).await;
    let (owner, _) = start(&line(&router, &user, false), &user).await;
    let (editor, _) = start(&line(&router, &root, false), &root).await;
    let project = create(&owner, PROJECTS, json!({"title":"Plants"})).await;
    let path = format!("{PROJECTS}/{project}");
    let id = project.parse().expect("project ID");
    add_tasks(&owner, me(&user).id, id, 1_200).await;
    let (them, us) = (me(&root).id, me(&user).id);
    let theirs = owner.key_of(them).await.expect("key").expect("key");
    let ours = editor.key_of(us).await.expect("key").expect("key");
    owner
        .accept_key(them, &theirs.code, true)
        .await
        .expect("accepted");
    editor
        .accept_key(us, &ours.code, true)
        .await
        .expect("accepted");
    let members = format!("{path}/members");
    ask(
        &owner,
        "POST",
        &members,
        "",
        json!({"account":"root","role":"editor"}),
    )
    .await;
    editor.sync().await.expect("invited");
    let open = get(&editor, "/api/v1/invitations").await;
    let invitation = open["items"][0]["id"].as_str().expect("invitation");
    ask(
        &editor,
        "POST",
        &format!("/api/v1/invitations/{invitation}/accept"),
        "",
        Value::Null,
    )
    .await;
    owner.sync().await.expect("editor joined");
    let tasks = format!("{path}/tasks");
    let page = get(&editor, &tasks).await;
    let task = page["items"][0]["id"].as_str().expect("task");
    let task_path = format!("{tasks}/{task}");
    ask(
        &editor,
        "PATCH",
        &task_path,
        "1",
        json!({"title":"Changed"}),
    )
    .await;

    // The copy can use the owner's old snapshot, but it never writes back into the source.
    let copy = create(
        &owner,
        &format!("{path}/copy"),
        json!({"title":"Copy","includeTasks":true}),
    )
    .await;
    assert_eq!(backup(&owner).await, (2, 2_400));
    assert_eq!(data(&get(&owner, &task_path).await, "title"), "Changed");
    assert_eq!(
        get(&owner, &format!("{PROJECTS}/{copy}/tasks")).await["total"],
        1_200
    );
    let tag = data(&get(&owner, &path).await, "revision").to_owned();
    ask(
        &editor,
        "PATCH",
        &task_path,
        "2",
        json!({"title":"Changed again"}),
    )
    .await;
    // The first attempt has an old task version. A retry must still find the project.
    ask(&owner, "DELETE", &path, &tag, Value::Null).await;
    assert_eq!(backup(&owner).await, (1, 1_200));
}
