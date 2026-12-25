//! A whole edit crosses the network once, including every task and its history.

use jiff::Timestamp;
use milestones_client::{BackupChoice, Engine};
use milestones_core::{Edit, WorkFields, WorkParent};
use milestones_database::DbPool;
use serde_json::{Value, json};
use uuid::Uuid;

use super::{Line, PROJECTS, ask, create, get, line, me, start, try_ask};
use crate::data;
use crate::resources::sessions_with_storage;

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

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn a_lost_request_or_answer_never_leaves_a_partial_copy_or_deletion(pool: DbPool) {
    let (router, user, _) = sessions_with_storage(pool, None).await;
    let before = line(&router, &user, false);
    let after = line(&router, &user, true);
    let (first, keys) = start(&before, &user).await;
    let owner = me(&user).id;
    let project = create(&first, PROJECTS, json!({"title":"Plants"})).await;
    let id = project.parse().expect("project ID");
    let path = format!("{PROJECTS}/{project}");
    // The supported maximum, including its activity, is more than 1000 records.
    add_tasks(&first, owner, id, 500).await;
    let second = Engine::open(after.clone(), me(&user), keys, None)
        .await
        .expect("opens");
    first.sync().await.expect("same snapshot");
    let copy = format!("{path}/copy");
    let body = json!({"title":"Copy","includeTasks":true});
    for (device, wire, expected) in [(&first, &before, (1, 500)), (&second, &after, (2, 1000))] {
        wire.left.set(Some(0));
        let lost = try_ask(device, "POST", &copy, "", body.clone()).await;
        wire.left.set(None);
        assert_eq!(lost.code(), Some("OFFLINE"));
        assert_eq!(backup(&first).await, expected);
    }
    add_tasks(&first, owner, id, 700).await;
    let refused = try_ask(&first, "POST", &copy, "", body).await;
    assert_eq!(refused.code(), Some("COPY_LIMIT"));
    assert_eq!(backup(&first).await, (2, 1700));
    second.sync().await.expect("same snapshot");
    let tag = data(&get(&first, &path).await, "revision").to_owned();
    for (device, wire, expected) in [(&first, &before, (2, 1700)), (&second, &after, (1, 500))] {
        wire.left.set(Some(0));
        let lost = try_ask(device, "DELETE", &path, &tag, Value::Null).await;
        wire.left.set(None);
        assert_eq!(lost.code(), Some("OFFLINE"));
        assert_eq!(backup(&first).await, expected);
    }
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn an_edit_by_an_editor_does_not_split_a_copy_or_a_deletion(pool: DbPool) {
    let (router, user, root) = sessions_with_storage(pool, None).await;
    let (owner, _) = start(&line(&router, &user, false), &user).await;
    let (editor, _) = start(&line(&router, &root, false), &root).await;
    let project = create(&owner, PROJECTS, json!({"title":"Plants"})).await;
    let path = format!("{PROJECTS}/{project}");
    let id = project.parse().expect("project ID");
    add_tasks(&owner, me(&user).id, id, 500).await;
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
    assert_eq!(backup(&owner).await, (2, 1000));
    assert_eq!(data(&get(&owner, &task_path).await, "title"), "Changed");
    assert_eq!(
        get(&owner, &format!("{PROJECTS}/{copy}/tasks")).await["total"],
        500
    );
    add_tasks(&owner, me(&user).id, id, 700).await;
    editor.sync().await.expect("1,200 tasks");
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
    assert_eq!(backup(&owner).await, (1, 500));
}
