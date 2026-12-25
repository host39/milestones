use std::io::Cursor;

use serde_json::{Value, json};
use uuid::Uuid;

use crate::tests::{key, merge_rows, package};
use crate::{PreviewError, merge, preview};

fn linked_work() -> Value {
    let mut rows = merge_rows();
    rows["tasks"][0]["revision"] = json!("3");
    rows["workLinks"] = json!([
        {"workId":key(2), "workKind":"task", "projectId":key(1), "position":0,
         "app":"taskies", "server":"https://peer.example.com/base", "remoteId":" ID/履歴 "},
        {"workId":key(2), "workKind":"task", "projectId":key(1), "position":1,
         "app":"habits", "server":"https://peer.example.com/base", "remoteId":" ID/履歴 "}
    ]);
    for revision in ["2", "3"] {
        let mut linked = rows["activity"][1].clone();
        linked["revision"] = json!(revision);
        linked["title"] = json!(false);
        linked["description"] = json!(false);
        linked["links"] = json!(true);
        rows["activity"].as_array_mut().unwrap().push(linked);
    }
    rows
}

#[test]
fn transferred_ids_follow_references_but_leave_taskies_and_quoted_names_untouched() {
    let owner = Uuid::now_v7();
    let mut rows = linked_work();
    let at = "2024-02-01T00:00:00Z";
    let old = key(21);
    rows["fields"] = json!([{
        "id":old,"projectId":key(1),"createdAt":at,"updatedAt":at,"revision":"1",
        "title":"Date","fieldType":"date","sortOrder":0,"unit":null,"autoDurationDays":null,"autoBreakDays":null
    }]);
    rows["workLinks"][0]["remoteId"] = json!(key(2));
    rows["tasks"][0]["description"] = json!(old);
    let query =
        |field: &str| format!(r#"label:"雨 date.{old}" has:"date.{field}" -date.{field}:>=@today"#);
    rows["views"][0]["taskFilter"] = json!(query(&old));
    rows["views"][0]["tableColumns"] = json!(["title", old]);
    rows["views"][0]["tableColumnWidths"] = json!({ (old.clone()): 155 });
    rows["viewVisibleFields"] = json!([{"projectId":key(1),"viewId":key(3),"fieldId":old}]);
    let load = || {
        let archive = package(&rows, |_| {}, None);
        merge::plan(Cursor::new(archive), owner, |_, _| Ok(None))
            .unwrap()
            .1
    };
    let id = |n| Uuid::parse_str(&key(n)).unwrap();
    let names = [(id(2), id(12)), (id(21), id(22))].into();
    let transferred = load().reassign(&names).expect("validated transfer");
    let data = transferred.data();
    assert_eq!(data.projects[0].id(), id(1));
    assert_eq!(data.views[0].id(), id(3));
    assert_eq!(data.views[0].filter(), query(&key(22)));
    assert_eq!(data.views[0].visible_field_ids(), [id(22)]);
    assert_eq!(data.views[0].table_column_widths()[&key(22)], 155);
    assert_eq!(data.views[0].table_columns()[1], key(22));
    assert_eq!(data.work[0].1.fields().details.description, old);
    assert_eq!(data.work[0].1.id(), id(12));
    assert_eq!(data.work_links[&id(12)].as_slice()[0].id(), key(2));
    assert_eq!(data.ranks[0].task, id(12));
    assert_eq!(
        data.history
            .iter()
            .filter(|event| event.id == id(12))
            .count(),
        3
    );
    assert!(load().reassign(&[(id(2), id(1))].into()).is_none());
    assert!(
        load()
            .reassign(&[(id(2), id(12)), (id(3), id(12))].into())
            .is_none()
    );
}

#[test]
fn work_links_preserve_remote_text_and_order_in_full_and_selected_plans() {
    let rows = linked_work();
    let owner = Uuid::now_v7();
    for scope in [Value::Null, json!([key(1)])] {
        let zip = package(&rows, |manifest| manifest["projects"] = scope, None);
        let (_, plan) = merge::plan(Cursor::new(zip), owner, |_, _| Ok(None)).unwrap();
        let work = &plan.data().work[0].1;
        assert_eq!(work.record().owner(), owner);
        let links = plan.data().work_links[&work.id()].as_slice();
        assert_eq!(links.len(), 2);
        assert_eq!(links[0].app().as_str(), "taskies");
        assert_eq!(links[1].app().as_str(), "habits");
        for link in links {
            assert_eq!(link.server(), "https://peer.example.com/base");
            assert_eq!(link.id(), " ID/履歴 ");
        }
    }
}

#[test]
fn taskies_creation_can_include_the_first_work_link() {
    let mut rows = merge_rows();
    rows["activity"][1]["source"] = json!("taskies");
    rows["activity"][1]["links"] = json!(true);
    rows["workLinks"] = json!([linked_work()["workLinks"][0].clone()]);

    let zip = package(&rows, |_| {}, None);
    let (_, plan) = merge::plan(Cursor::new(zip), Uuid::now_v7(), |_, _| Ok(None)).unwrap();
    assert_eq!(
        plan.data().work_links[&Uuid::parse_str(&key(2)).unwrap()]
            .as_slice()
            .len(),
        1
    );
    let event = plan
        .data()
        .history
        .iter()
        .find(|event| event.kind == "task")
        .unwrap();
    assert!(event.changes.contains(&"links"));
    assert!(event.changes.contains(&"title"));
}

#[test]
fn work_links_reject_bad_targets_credentials_duplicates_and_invalid_order() {
    let rows = linked_work();
    for (path, value) in [
        ("/workLinks/0/workId", json!(key(3))),
        ("/workLinks/0/projectId", json!(key(8))),
        ("/workLinks/0/workKind", json!("subtask")),
        ("/workLinks/0/position", json!(1)),
        ("/workLinks/1/position", json!(0)),
        ("/workLinks/1/position", json!(2)),
        ("/workLinks/1/app", json!("taskies")),
        ("/workLinks/0/app", json!("other")),
        (
            "/workLinks/0/server",
            json!("https://credential@peer.example.com"),
        ),
        (
            "/workLinks/0/server",
            json!("https://peer.example.com?token=x"),
        ),
        ("/workLinks/0/server", json!("http://192.168.1.1")),
        ("/workLinks/0/remoteId", json!("a".repeat(201))),
        ("/workLinks/0/remoteId", json!("bad\n")),
        ("/activity/2/description", json!(true)),
        ("/activity/2/kind", json!("project")),
    ] {
        let mut bad = rows.clone();
        *bad.pointer_mut(path).unwrap() = value;
        let zip = package(&bad, |_| {}, None);
        assert_eq!(preview(Cursor::new(zip)), Err(PreviewError::Data), "{path}");
    }
    let mut foreign = rows.clone();
    foreign["workLinks"][0]["ownerId"] = json!(key(20));
    let zip = package(&foreign, |_| {}, None);
    assert_eq!(preview(Cursor::new(zip)), Err(PreviewError::Data));
}

#[test]
fn work_links_bound_each_group_and_exclude_tombstones() {
    let mut rows = linked_work();
    let template = rows["workLinks"][0].clone();
    rows["workLinks"] = json!([]);
    for n in 0..33 {
        let mut link = template.clone();
        link["position"] = json!(n);
        link["remoteId"] = json!(n.to_string());
        rows["workLinks"].as_array_mut().unwrap().push(link);
    }
    let check = |rows: &Value| preview(Cursor::new(package(rows, |_| {}, None)));
    assert_eq!(check(&rows), Err(PreviewError::Data));
    rows["workLinks"].as_array_mut().unwrap().pop();
    assert!(check(&rows).is_ok());
    rows["tasks"] = json!([]);
    rows["viewTaskOrder"] = json!([]);
    let at = "2024-02-01T00:00:00Z";
    rows["tombstones"] = json!([{
        "id":key(2),"kind":"task","projectId":key(1),"parentId":null,
        "revision":"4","createdAt":at,"updatedAt":at,"deletedAt":at
    }]);
    let mut deleted = rows["activity"][3].clone();
    deleted["revision"] = json!("4");
    deleted["links"] = json!(false);
    deleted["deleted"] = json!(true);
    rows["activity"].as_array_mut().unwrap().push(deleted);
    assert_eq!(check(&rows), Err(PreviewError::Data));
    rows["workLinks"] = json!([]);
    assert!(check(&rows).is_ok());
}
