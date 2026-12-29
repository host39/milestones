//! Records of an editor with a changed app that no device can use, move or write again.

use milestones_core::domains::sealed::MAX_SEALED;
use uuid::Uuid;

use super::*;
use crate::encrypted::editor::Forger;
use crate::encrypted::lies::{has_key, project};
use crate::sealed::seal_file;

/// The owner's running device and a new one open, show the private project and remove the editor.
async fn check_open(
    (owner, wire): (&Engine<Line>, Line),
    (user, keys): (&Value, &Keys),
    shared: &str,
    private: &str,
    them: Uuid,
) {
    let fresh = Engine::open(wire.clone(), me(user), keys.clone(), None).await;
    let fresh = fresh.expect("a new device opens");
    for engine in [owner, &fresh] {
        engine.sync().await.expect("sync");
        assert_eq!(titles(engine, private).await, ["Secret"]);
    }
    let member = format!("{shared}/members/{them}");
    ask(&fresh, "DELETE", &member, "", Value::Null).await;
    let again = Engine::open(wire, me(user), keys.clone(), None).await;
    let again = again.expect("opens after the removal");
    for engine in [owner, &fresh, &again] {
        engine.sync().await.expect("sync");
        assert_eq!(titles(engine, private).await, ["Secret"]);
        create(engine, PROJECTS, json!({"title":"Next"})).await;
    }
}

/// Everything in `value` replaced by something that does not belong there, one at a time.
fn mutations(value: &Value) -> Vec<Value> {
    let odd = [
        Value::Null,
        json!(true),
        json!(-1),
        json!(i64::MAX),
        json!(1e300),
        json!(""),
        json!("x".repeat(3000)),
        json!("9999-12-31T23:59:59.999999Z"),
        json!("-009999-01-01T00:00:00Z"),
        json!(Uuid::nil()),
        json!([]),
        json!([[], []]),
        json!({}),
    ];
    let mut found = odd.to_vec();
    match value {
        Value::Object(fields) => {
            for (name, inner) in fields {
                let mut without = fields.clone();
                without.remove(name);
                found.push(without.into());
                for next in mutations(inner) {
                    let mut changed = fields.clone();
                    changed.insert(name.clone(), next);
                    found.push(changed.into());
                }
            }
        }
        Value::Array(items) => {
            found.push([items.clone(), items.clone()].concat().into());
            for (index, inner) in items.iter().enumerate() {
                for next in mutations(inner) {
                    let mut changed = items.clone();
                    changed[index] = next;
                    found.push(changed.into());
                }
            }
        }
        _ => {}
    }
    found
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn thousands_of_broken_records_do_not_keep_the_app_from_opening(pool: DbPool) {
    let (_folder, files) = storage(&pool).await;
    let (router, user, root) = sessions_with_storage(pool, Some((files, 1 << 20))).await;
    let client = Client {
        router: &router,
        token: data(&user, "token"),
    };
    let content = fill(&client).await;
    let shared = &content.paths[7];
    let (owner, keys) = start(&line(&router, &user, false), &user).await;
    let (_, private) = project(&owner, "Diary", "Secret").await;
    let mut device = Device::new(&router, &root).await;
    let (space, group) = join(&owner, &user, shared, &mut device, "editor").await;
    let editor = Forger {
        device,
        space,
        group,
    };

    let mut sent = 0;
    for record in editor.device.records(&editor.space).await {
        let (kind, id) = (
            data(&json!({"data":record}), "kind").to_owned(),
            record["id"].clone(),
        );
        if record["removed"] == true {
            continue;
        }
        let id = id.as_str().expect("ID");
        let content = open(editor.group.keys(), &editor.space, &record).expect("opens");
        let changes: Vec<Value> = mutations(&content)
            .iter()
            .map(|content| {
                let new = Uuid::now_v7().to_string();
                let content = content.to_string().replace(id, &new);
                let content = serde_json::from_str(&content).expect("JSON");
                let sealed = seal(editor.group.keys(), &editor.space, &kind, &new, 1, &content);
                json!({"spaceId":editor.space,"kind":kind,"id":new,"version":1,
                    "content":sealed,"removed":false,"fileId":null})
            })
            .collect();
        for part in changes.chunks(500) {
            let reply = editor.device.save(json!(part)).await;
            if reply.status == StatusCode::NO_CONTENT {
                sent += part.len();
            }
        }
    }
    assert!(sent > 2000, "{sent}");
    let wire = line(&router, &user, false);
    let them = me(&root).id;
    check_open((&owner, wire), (&user, &keys), shared, &private, them).await;
}

impl Forger<'_> {
    /// Puts `content` in the place of a record, for an attachment with a file that it does not name.
    async fn replace(&self, kind: &str, id: &str, content: &Value) {
        let mut file = Value::Null;
        if kind == "attachment" {
            let path = format!("/api/v1/sealed/spaces/{}/files", self.space);
            let path = self.device.observed(&path).await;
            let sealed = seal_file(self.group.keys(), id, b"b");
            file = json!(self.device.upload(&path, &sealed).await);
        }
        let (status, body) = self.write(kind, id, content, false, file).await;
        assert_eq!(status, StatusCode::NO_CONTENT, "{body}");
    }
}

/// The owner shortens the task or deletes the attachment, and nothing is left to do.
async fn repair(owner: &Engine<Line>, kind: &str, id: &str, tasks: &str, list: &str) {
    if kind == "work" {
        let record = format!("{tasks}/{id}");
        let current = get(owner, &record).await;
        let title = json!({"title":"Dig"});
        ask(owner, "PATCH", &record, data(&current, "revision"), title).await;
    } else {
        ask(owner, "DELETE", &format!("{list}/{id}"), "1", Value::Null).await;
    }
    owner.sync().await.expect("sync");
    assert_eq!(owner.problems().await, []);
}

/// An editor puts `change` of a record in its place, which the owner's device can neither move nor
/// write again.
async fn check_stuck(pool: DbPool, kind: &str, change: impl Fn(&mut Value, &Forger<'_>)) {
    let (_folder, files) = storage(&pool).await;
    let (router, user, root) = sessions_with_storage(pool.clone(), Some((files, 1 << 20))).await;
    let (owner, keys) = start(&line(&router, &user, false), &user).await;
    let (_, private) = project(&owner, "Diary", "Secret").await;
    let (beds, tasks) = project(&owner, "Beds", "Dig").await;
    let shared = format!("{PROJECTS}/{beds}");
    let task = get(&owner, &tasks).await["items"][0]["id"].clone();
    let list = format!("{tasks}/{}/attachments", task.as_str().expect("task"));
    let reply = owner.upload(&list, "a.txt", "text/plain", b"a").await;
    let file: Value = serde_json::from_slice(&reply.body).expect("attachment");
    let id = if kind == "work" {
        task.as_str().expect("task")
    } else {
        data(&file, "id")
    };
    let mut device = Device::new(&router, &root).await;
    let them = me(&root).id;
    let (space, group) = join(&owner, &user, &shared, &mut device, "editor").await;
    let editor = Forger {
        device,
        space,
        group,
    };
    let (_, mut content) = editor.record(kind, id).await;
    change(&mut content, &editor);
    editor.replace(kind, id, &content).await;
    let wire = line(&router, &user, false);
    let space: Uuid = editor.space.parse().expect("space");
    assert!(has_key(&pool, space, them).await);
    check_open((&owner, wire), (&user, &keys), &shared, &private, them).await;

    // The editor has no key any more, and the owner sees that something is left to do.
    assert!(!has_key(&pool, space, them).await);
    let unfinished = owner.problems().await;
    assert!(unfinished.iter().any(|item| item.code == "UNFINISHED"));
    repair(&owner, kind, id, &tasks, &list).await;
    assert_eq!(titles(&owner, &tasks).await, ["Dig"]);
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn a_task_of_the_largest_size_does_not_keep_the_app_from_opening(pool: DbPool) {
    check_stuck(pool, "work", |content, editor| {
        let item = &mut content["item"];
        let details = item["fields"]["details"].as_object_mut().expect("details");
        // The owner's device writes them again.
        details.retain(|_, value| !value.is_null());
        // The largest title that the server takes.
        let size = |length: usize| {
            let mut next = content.clone();
            next["item"]["fields"]["title"] = json!("x".repeat(length));
            let sealed = seal(editor.group.keys(), &editor.space, "work", "id", 1, &next);
            (sealed["sealed"].as_str().expect("sealed").len(), next)
        };
        let lengths: Vec<usize> = (1_570_000..1_573_000).collect();
        let largest = lengths.partition_point(|length| size(*length).0 <= MAX_SEALED);
        *content = size(lengths[largest - 1]).1;
    })
    .await;
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn an_attachment_without_its_file_does_not_keep_the_app_from_opening(pool: DbPool) {
    check_stuck(pool, "attachment", |content, _| {
        content["item"]["file_id"] = json!(Uuid::now_v7());
    })
    .await;
}
