//! Check the records delivered to a viewer before any planning route filters them.

use super::*;

async fn add_task(owner: &Engine<Line>, project: &str, body: Value) -> String {
    let current = get(owner, project).await;
    let tasks = format!("{project}/tasks");
    let task = ask(owner, "POST", &tasks, data(&current, "revision"), body).await;
    format!("{tasks}/{}", data(&task, "id"))
}

async fn remove(owner: &Engine<Line>, task: &str) {
    let current = get(owner, task).await;
    ask(
        owner,
        "DELETE",
        task,
        data(&current, "revision"),
        Value::Null,
    )
    .await;
}

fn visible(keys: &Keys, space: &str, records: &[Value]) -> String {
    let mut text = String::new();
    for row in records {
        if !row["content"].is_null() {
            assert_ne!(row["kind"], "work_links");
            let content = open(keys, space, row).expect("the viewer opens every live record");
            text.push_str(&content.to_string());
        }
    }
    text
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn new_viewer_receives_only_live_project_content(pool: DbPool) {
    let (router, user, root) = sessions_with_storage(pool, None).await;
    let (owner, _) = start(&line(&router, &user, false), &user).await;
    let id = create(&owner, PROJECTS, json!({"title":"Garden"})).await;
    let project = format!("{PROJECTS}/{id}");
    let live = add_task(&owner, &project, json!({"title":"Plant beans"})).await;
    let old = json!({"title":"Private crop","description":"Private details"});
    let gone = add_task(&owner, &project, old).await;
    let comments = format!("{gone}/comments");
    ask(
        &owner,
        "POST",
        &comments,
        "",
        json!({"body":"Private note"}),
    )
    .await;
    for (name, task) in [
        ("Outside", Some(&live)),
        ("Private label", Some(&gone)),
        ("Private unused", None),
    ] {
        let body = json!({"name":name,"color":[5,5,5]});
        let label = create(&owner, "/api/v1/labels", body).await;
        if let Some(task) = task {
            let path = format!("{task}/label-assignments");
            ask(&owner, "POST", &path, "", json!({"labelId":label})).await;
        }
    }
    let current = get(&owner, &project).await;
    let fields = format!("{project}/fields");
    let field = ask(
        &owner,
        "POST",
        &fields,
        data(&current, "revision"),
        json!({"title":"Bed notes","type":"text"}),
    )
    .await;
    let task = get(&owner, &gone).await;
    let recorded = owner
        .request(Call {
            method: "PUT".to_owned(),
            path: format!("{gone}/fields/{}", data(&field, "id")),
            headers: vec![
                (
                    "if-match".to_owned(),
                    format!("\"{}\"", data(&task, "revision")),
                ),
                (
                    "x-field-revision".to_owned(),
                    data(&field, "revision").to_owned(),
                ),
            ],
            payload: Payload::Json(
                json!({"type":"text","value":"Private field value"}).to_string(),
            ),
        })
        .await;
    assert!(
        recorded.is_success(),
        "{}",
        String::from_utf8_lossy(&recorded.body)
    );
    remove(&owner, &gone).await;

    let current = get(&owner, &project).await;
    let views = format!("{project}/views");
    let view = ask(
        &owner,
        "POST",
        &views,
        data(&current, "revision"),
        json!({"title":"Private retired view","layout":"table"}),
    )
    .await;
    remove(&owner, &format!("{views}/{}", data(&view, "id"))).await;
    let links = format!("{live}/links");
    let link = json!({"app":"taskies","server":"https://private.example","id":"Private reference"});
    let current = get(&owner, &live).await;
    ask(
        &owner,
        "POST",
        &links,
        data(&current, "revision"),
        link.clone(),
    )
    .await;

    let mut viewer = Device::new(&router, &root).await;
    viewer.turn_on().await;
    let them = me(&root).id;
    let key = owner.key_of(them).await.expect("key").expect("key");
    owner
        .accept_key(them, &key.code, true)
        .await
        .expect("accepted");
    let invite = json!({"account":"root","role":"viewer"});
    ask(&owner, "POST", &format!("{project}/members"), "", invite).await;
    let invitations = viewer.client.get("/api/v1/sealed/invitations").await.body;
    let invitation = &invitations["items"][0];
    assert_eq!(invitation["role"], "viewer");
    let space = invitation["spaceId"].as_str().expect("shared space");
    let accept = viewer
        .observed(&format!("/api/v1/sealed/spaces/{space}/invitation"))
        .await;
    let joined = viewer
        .client
        .write("POST", &accept, None, Value::Null)
        .await;
    assert_eq!(joined.status, StatusCode::NO_CONTENT);
    let us = account(&user);
    let identity = viewer
        .client
        .get(&format!("/api/auth/sharing/people/{us}"))
        .await;
    let public: PublicKey = serde_json::from_value(identity.body["data"].clone()).expect("owner");
    viewer.trust.accept(us, &public, true).expect("accepted");
    let group = viewer
        .client
        .get(&format!("/api/auth/sharing/groups/{space}"))
        .await;
    let state = serde_json::from_value(group.body["data"].clone()).expect("group state");
    let group = viewer
        .identity
        .open_group(&mut viewer.trust, space, &state)
        .expect("group");

    let records = viewer.records(space).await;
    let text = visible(group.keys(), space, &records);
    assert!(text.contains("Plant beans") && text.contains("Outside"));
    assert!(!text.contains("Private") && !text.contains("private.example"));
    assert_eq!(get(&owner, &links).await["items"][0], link);

    // The viewer still learns that the live task and the last use of its label are gone.
    remove(&owner, &live).await;
    let after = viewer.records(space).await;
    let mut marker = after
        .iter()
        .find(|row| row["kind"] == "work" && row["id"] == current["data"]["id"])
        .expect("task removal marker")
        .clone();
    assert_eq!(marker["content"], Value::Null);
    assert_eq!(marker["fileId"], Value::Null);
    marker["content"] = marker["removal"].take();
    assert_eq!(open(group.keys(), space, &marker), Some(Value::Null));
    let text = visible(group.keys(), space, &after);
    assert!(!text.contains("Plant beans") && !text.contains("Outside"));
}
