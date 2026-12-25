mod field_ids;
mod links;

use std::io::{Cursor, Write};

use milestones_core::{BoardSwimlane, TableGrouping};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

use super::*;

fn empty() -> Value {
    let mut data = json!({});
    for &(name, _) in data::COLLECTIONS {
        data[name] = json!([]);
    }
    data
}

fn package(data: &Value, change: impl FnOnce(&mut Value), extra: Option<&str>) -> Vec<u8> {
    let bytes = serde_json::to_vec_pretty(data).unwrap();
    package_bytes(data, &bytes, change, extra)
}

fn package_bytes(
    data: &Value,
    bytes: &[u8],
    change: impl FnOnce(&mut Value),
    extra: Option<&str>,
) -> Vec<u8> {
    let mut counts = json!({});
    for &(name, _) in data::COLLECTIONS {
        counts[name] = json!(data[name].as_array().map_or(0, Vec::len));
    }
    let mut manifest = json!({
        "format":"milestones-backup", "version":1, "app":"0.0.0",
        "createdAt":"2026-06-01T00:00:00Z", "projects":null,
        "data":{"path":"data.json","size":bytes.len(),"sha256":hex::encode(Sha256::digest(bytes))},
        "counts":counts, "includeAttachments":true, "attachments":[],
    });
    change(&mut manifest);
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    let options = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
    zip.start_file("manifest.json", options).unwrap();
    serde_json::to_writer_pretty(&mut zip, &manifest).unwrap();
    zip.start_file("data.json", options).unwrap();
    zip.write_all(bytes).unwrap();
    if let Some(name) = extra {
        if name == "symlink" {
            zip.add_symlink(name, "data.json", options).unwrap();
        } else {
            zip.start_file(name, options).unwrap();
            zip.write_all(b"file").unwrap();
        }
    }
    zip.finish().unwrap().into_inner()
}

#[test]
fn empty_account_has_no_planning_rows() {
    let summary = preview(Cursor::new(package(&empty(), |_| {}, None))).unwrap();
    assert_eq!(summary.version, 1);
    assert_eq!(
        (
            summary.projects,
            summary.goals,
            summary.tasks,
            summary.subtasks,
            summary.attachments
        ),
        (0, 0, 0, 0, 0)
    );
}

#[test]
fn attachment_choice_is_required_even_without_files() {
    for include in [true, false] {
        let bytes = package(&empty(), |m| m["includeAttachments"] = json!(include), None);
        let summary = preview(Cursor::new(&bytes)).unwrap();
        assert_eq!(summary.attachments, 0);
        let (merged, _) = merge::plan(Cursor::new(bytes), Uuid::now_v7(), |_, _| {
            panic!("empty archives must not stage files")
        })
        .unwrap();
        assert_eq!(merged, summary);
    }
    let missing = package(
        &empty(),
        |m| {
            m.as_object_mut().unwrap().remove("includeAttachments");
        },
        None,
    );
    assert_eq!(preview(Cursor::new(missing)), Err(PreviewError::Manifest));
    for invalid in [Value::Null, json!("false"), json!(0)] {
        let bytes = package(&empty(), |m| m["includeAttachments"] = invalid, None);
        assert_eq!(preview(Cursor::new(bytes)), Err(PreviewError::Manifest));
    }
}

#[test]
fn refuses_unsafe_or_unlisted_members_and_duplicate_names() {
    for path in [
        "../private",
        "/absolute",
        "symlink",
        "attachments/missing.bin",
    ] {
        assert!(preview(Cursor::new(package(&empty(), |_| {}, Some(path)))).is_err());
    }
    let mut duplicate = package(&empty(), |_| {}, Some("dupe.json"));
    let mut replaced = 0;
    for i in 0..=duplicate.len() - 9 {
        if &duplicate[i..i + 9] == b"dupe.json" {
            duplicate[i..i + 9].copy_from_slice(b"data.json");
            replaced += 1;
        }
    }
    assert_eq!(replaced, 2);
    assert_eq!(preview(Cursor::new(duplicate)), Err(PreviewError::Archive));
}

#[test]
fn refuses_invalid_counts_versions_and_integrity() {
    for (key, value, kind) in [
        ("/version", json!(2), PreviewError::Version),
        ("/counts/tasks", json!(1), PreviewError::Data),
        ("/counts/goals", json!(100_001), PreviewError::Limit),
        ("/data/size", json!(1), PreviewError::Integrity),
        ("/data/size", json!(1073741824), PreviewError::Limit),
        ("/data/sha256", json!("private"), PreviewError::Integrity),
        ("/data/path", json!("../data.json"), PreviewError::Manifest),
    ] {
        let bytes = package(&empty(), |m| *m.pointer_mut(key).unwrap() = value, None);
        assert_eq!(preview(Cursor::new(bytes)), Err(kind));
    }
    let mut invalid = empty();
    invalid["tasks"] = json!([{"title":"private"}]);
    assert_eq!(
        preview(Cursor::new(package(&invalid, |_| {}, None))),
        Err(PreviewError::Data)
    );
}

#[test]
fn checks_the_whole_data_entry_before_reporting_an_invalid_collection() {
    let rows = empty();
    let mut bytes = br#"{"projects":null}"#.to_vec();
    // Invalid collection syntax is evident before the reader reaches the end.
    bytes.extend(std::iter::repeat_n(b' ', 96 * 1024));
    for (digest, expected) in [(true, PreviewError::Data), (false, PreviewError::Integrity)] {
        let archive = package_bytes(
            &rows,
            &bytes,
            |manifest| {
                if !digest {
                    manifest["data"]["sha256"] = json!("0".repeat(64));
                }
            },
            None,
        );
        assert_eq!(preview(Cursor::new(archive)), Err(expected));
    }
    let archive = package_bytes(
        &rows,
        &bytes,
        |manifest| manifest["counts"]["goals"] = json!(100_001),
        None,
    );
    assert_eq!(preview(Cursor::new(archive)), Err(PreviewError::Limit));
}

#[test]
fn refuses_oversize_catalog_before_indexing() {
    let mut bytes = package(&empty(), |_| {}, None);
    let start = bytes.len() - 22;
    bytes[start + 8..start + 12].copy_from_slice(&[255; 4]);
    assert_eq!(preview(Cursor::new(bytes)), Err(PreviewError::Limit));
    assert_eq!(
        preview(Cursor::new(b"not an archive")),
        Err(PreviewError::Archive)
    );
}

#[test]
fn verifies_actual_file_bytes_and_metadata_against_both_json_entries() {
    let mut rows = empty();
    let id = Uuid::now_v7();
    let path = attachment_path(id, "image/png");
    let file = json!({
        "id":id.to_string(), "name":"photo.png", "path":path, "mimeType":"image/png",
        "size":4, "sha256":hex::encode(Sha256::digest(b"file")),
    });
    let mut row = file.clone();
    row["createdAt"] = json!("2026-06-01T00:00:00Z");
    row["updatedAt"] = row["createdAt"].clone();
    row["projectId"] = json!(Uuid::now_v7().to_string());
    row["workId"] = json!(Uuid::now_v7().to_string());
    row["goalId"] = Value::Null;
    row["workKind"] = json!("task");
    row["revision"] = json!("1");
    rows["attachments"] = json!([row]);
    let check = |data: &Value, item: &Value| {
        preview(Cursor::new(package(
            data,
            |m| m["attachments"] = json!([item]),
            Some(&path),
        )))
    };
    assert_eq!(check(&rows, &file).unwrap().attachments, 1);
    let with_file = package(&rows, |m| m["attachments"] = json!([file]), Some(&path));
    assert!(matches!(
        merge::plan(Cursor::new(with_file), Uuid::now_v7(), |_, _| Ok(None)),
        Err(PreviewError::Data)
    ));
    let mut mismatch = file.clone();
    mismatch["name"] = json!("changed");
    assert_eq!(check(&rows, &mismatch), Err(PreviewError::Data));
    mismatch["path"] = json!("../private");
    assert_eq!(check(&rows, &mismatch), Err(PreviewError::Manifest));
    let mut wrong = file.clone();
    wrong["sha256"] = json!("0".repeat(64));
    rows["attachments"][0]["sha256"] = wrong["sha256"].clone();
    assert_eq!(check(&rows, &wrong), Err(PreviewError::Integrity));
}

fn key(n: u8) -> String {
    format!("018d0000-0000-7000-8000-{n:012}")
}

fn scoped_fields() -> Value {
    let mut rows = empty();
    let date = "2024-02-01T00:00:00Z";
    rows["projects"] = json!([{
        "id":key(1),"createdAt":date,"updatedAt":date,"revision":"1",
        "title":"Garden","goalId":null,"shortDescription":"","readme":"","icon":"","color":null,
        "startDate":null,"endDate":null,"archived":false,"status":"open"
    }]);
    rows["tasks"] = json!([{
        "id":key(2),"createdAt":date,"updatedAt":date,"revision":"1",
        "projectId":key(1),"parentId":null,"title":"Test","description":"","status":"todo",
        "priority":"medium","sortOrder":0,"startDate":null,"dueDate":null,"estimatePoints":null,"trackedMinutes":null
    }]);
    let field = |n, kind: &str| {
        json!({
            "id":key(n),"createdAt":date,"updatedAt":date,"revision":"1",
            "projectId":key(1),"fieldType":kind,"title":kind,"sortOrder":n,"unit":null,"autoDurationDays":null,"autoBreakDays":null
        })
    };
    rows["fields"] = json!([
        field(3, "single_select"),
        field(4, "single_select"),
        field(5, "iteration")
    ]);
    rows["fields"][2]["autoDurationDays"] = json!(14);
    rows["fields"][2]["autoBreakDays"] = json!(1);
    let option = |n, field, order| {
        json!({
            "id":key(n),"projectId":key(1),"fieldId":key(field),"fieldType":"single_select",
            "sortOrder":order,"name":format!("Option {n}"),"color":255,"description":""
        })
    };
    rows["fieldOptions"] = json!([option(6, 3, 0), option(7, 3, 1), option(8, 4, 0)]);
    let cycle = |n, ordinal, start: &str, end: &str| {
        json!({
            "id":key(n),"projectId":key(1),"fieldId":key(5),"fieldType":"iteration",
            "ordinal":ordinal,"firstDate":start,"lastDate":end,"durationDays":2,"name":null
        })
    };
    rows["fieldIterations"] = json!([
        cycle(9, 1, "2024-02-28", "2024-02-29"),
        cycle(10, 2, "2024-03-02", "2024-03-03")
    ]);
    rows["fieldIterations"][0]["name"] = json!("First sprint");
    rows["fieldValues"] = json!([
        {"projectId":key(1),"taskId":key(2),"fieldId":key(3),"fieldType":"single_select",
         "textValue":null,"dateValue":null,"numberValue":null,"optionId":key(7),"iterationId":null},
        {"projectId":key(1),"taskId":key(2),"fieldId":key(5),"fieldType":"iteration",
         "textValue":null,"dateValue":null,"numberValue":null,"optionId":null,"iterationId":key(9)}
    ]);
    rows
}

#[test]
fn streams_reordered_collections_with_multibyte_legacy_text() {
    let mut rows = scoped_fields();
    let planning = merge_rows();
    rows["activity"] = planning["activity"].clone();
    rows["views"] = planning["views"].clone();
    rows["views"][0]["id"] = json!(key(20));
    let text = "Plant 🌱 after the \"late\u{a0}frost\".\n".repeat(5_000);
    rows["tasks"][0]["description"] = json!(&text);
    let mut bytes = Vec::new();
    bytes.write_all(b" \r\n{").unwrap();
    for (index, &(name, _)) in data::COLLECTIONS.iter().rev().enumerate() {
        if index != 0 {
            bytes.write_all(b",").unwrap();
        }
        let escaped = if name == "fieldValues" {
            r"field\u0056alues"
        } else {
            name
        };
        write!(&mut bytes, "\n \"{escaped}\" \t: \r\n").unwrap();
        serde_json::to_writer(&mut bytes, &rows[name]).unwrap();
        bytes.write_all(b" \n").unwrap();
    }
    bytes.write_all(b"}\t \r\n").unwrap();

    let archive = package_bytes(&rows, &bytes, |_| {}, None);
    let summary = preview(Cursor::new(&archive)).unwrap();
    assert_eq!((summary.projects, summary.tasks), (1, 1));
    let (merged, plan) =
        merge::plan(Cursor::new(archive), Uuid::now_v7(), |_, _| Ok(None)).unwrap();
    assert_eq!(merged, summary);
    assert_eq!(plan.data().work[0].1.fields().details.description, text);
    let field = Uuid::parse_str(&key(3)).unwrap();
    assert_eq!(plan.data().fields[&field].options.len(), 2);
    assert_eq!(plan.data().fields[&field].values.len(), 1);
}

#[test]
fn generation_requires_an_iteration_field_and_an_existing_calendar() {
    let reject = |rows: &Value| {
        assert_eq!(
            preview(Cursor::new(package(rows, |_| {}, None))),
            Err(PreviewError::Data)
        )
    };
    let mut rows = scoped_fields();
    rows["fields"][0]["autoDurationDays"] = json!(1);
    rows["fields"][0]["autoBreakDays"] = json!(0);
    reject(&rows);
    let mut rows = scoped_fields();
    rows["fieldValues"] = json!([]);
    rows["fieldIterations"] = json!([]);
    reject(&rows);
    let mut rows = scoped_fields();
    rows["fields"][2]
        .as_object_mut()
        .unwrap()
        .remove("autoBreakDays");
    reject(&rows);
}

#[test]
fn choices_and_iterations_must_belong_to_the_exported_project_and_field() {
    let original = scoped_fields();
    let check = |data: &Value| preview(Cursor::new(package(data, |_| {}, None)));
    assert_eq!(check(&original).unwrap().tasks, 1);
    for (path, value) in [
        ("/fields/2/autoDurationDays", Value::Null),
        ("/fields/2/autoDurationDays", json!(0)),
        ("/fields/2/autoBreakDays", json!(366)),
        ("/fieldOptions", json!([])),
        ("/fieldOptions/1/sortOrder", json!(0)),
        ("/fieldOptions/1/projectId", json!(key(14))),
        ("/fieldValues/0/optionId", json!(key(8))),
        ("/fieldValues/0/textValue", json!("unexpected")),
        ("/fieldValues/1/iterationId", json!(key(7))),
        ("/fieldIterations/0/ordinal", json!(0)),
        ("/fieldIterations/0/firstDate", json!("2023-02-29")),
        ("/fieldIterations/0/durationDays", json!(1)),
        ("/fieldIterations/0/name", json!(" leading")),
        ("/fieldIterations/1/ordinal", json!(3)),
        ("/fieldIterations/1/firstDate", json!("2024-02-29")),
        ("/tasks/0/projectId", json!(key(14))),
    ] {
        let mut rows = original.clone();
        *rows.pointer_mut(path).unwrap() = value;
        assert_eq!(check(&rows), Err(PreviewError::Data), "{path}");
    }
    let mut overlap = original.clone();
    overlap["fieldIterations"][1]["firstDate"] = json!("2024-02-29");
    overlap["fieldIterations"][1]["lastDate"] = json!("2024-03-01");
    assert_eq!(check(&overlap), Err(PreviewError::Data));
    let mut foreign = original.clone();
    foreign["fieldOptions"][0]["ownerId"] = json!(key(15));
    assert_eq!(check(&foreign), Err(PreviewError::Data));
    let mut rows = original;
    rows["fieldValues"][1]
        .as_object_mut()
        .unwrap()
        .remove("optionId");
    assert_eq!(check(&rows), Err(PreviewError::Data));
}

#[test]
fn tasks_and_subtasks_must_belong_to_an_exported_project() {
    let mut rows = scoped_fields();
    let mut subtask = rows["tasks"][0].clone();
    subtask["id"] = json!(key(11));
    subtask["parentId"] = json!(key(2));
    // The writer orders UUIDs, which need not put the parent before the subtask.
    rows["tasks"].as_array_mut().unwrap().insert(0, subtask);
    let check = |data: &Value| preview(Cursor::new(package(data, |_| {}, None)));
    let summary = check(&rows).unwrap();
    assert_eq!((summary.tasks, summary.subtasks), (1, 1));

    rows["tasks"][0]["parentId"] = json!(key(12));
    assert_eq!(check(&rows), Err(PreviewError::Data));

    let mut other_project = rows["projects"][0].clone();
    other_project["id"] = json!(key(13));
    rows["projects"].as_array_mut().unwrap().push(other_project);
    rows["tasks"][0]["parentId"] = json!(key(2));
    rows["tasks"][0]["projectId"] = json!(key(13));
    assert_eq!(check(&rows), Err(PreviewError::Data));

    let mut orphan = scoped_fields();
    orphan["fieldValues"] = json!([]);
    orphan["tasks"][0]["projectId"] = json!(key(14));
    assert_eq!(check(&orphan), Err(PreviewError::Data));
}

#[test]
fn selection_requires_a_canonical_manifest_and_exact_project_set() {
    let rows = scoped_fields();
    let check = |selection| {
        preview(Cursor::new(package(
            &rows,
            |m| m["projects"] = selection,
            None,
        )))
    };
    assert!(check(json!([key(1)])).is_ok());
    for invalid in [
        json!([]),
        json!([key(1), key(1)]),
        json!([key(2), key(1)]),
        json!(["bad"]),
        json!((1..=101).map(key).collect::<Vec<_>>()),
    ] {
        assert_eq!(check(invalid), Err(PreviewError::Manifest));
    }
    for mismatch in [json!([key(2)]), json!([key(1), key(2)])] {
        assert_eq!(check(mismatch), Err(PreviewError::Data));
    }
    let omitted = package(
        &rows,
        |m| {
            m.as_object_mut().unwrap().remove("projects");
        },
        None,
    );
    assert_eq!(preview(Cursor::new(omitted)), Err(PreviewError::Manifest));
}

#[test]
fn selection_rejects_dangling_goals_and_dependencies() {
    let check = |rows: &Value| {
        preview(Cursor::new(package(
            rows,
            |m| m["projects"] = json!([key(1)]),
            None,
        )))
    };
    let mut rows = scoped_fields();
    rows["projects"][0]["goalId"] = json!(key(50));
    assert_eq!(check(&rows), Err(PreviewError::Data));
    rows["projects"][0]["goalId"] = Value::Null;
    rows["dependencies"] = json!([{
        "id":key(50),"createdAt":"2024-02-01T00:00:00Z","updatedAt":"2024-02-01T00:00:00Z","revision":"1",
        "blockerId":key(1),"blockerKind":"project","blockedId":key(2),"blockedKind":"task"
    }]);
    assert!(check(&rows).is_ok());
    rows["dependencies"][0]["blockerKind"] = json!("task");
    assert_eq!(check(&rows), Err(PreviewError::Data));
    rows["dependencies"][0]["blockerKind"] = json!("project");
    rows["dependencies"][0]["blockedKind"] = json!("subtask");
    assert_eq!(check(&rows), Err(PreviewError::Data));
    let mut subtask = rows["tasks"][0].clone();
    subtask["id"] = json!(key(52));
    subtask["parentId"] = json!(key(2));
    rows["tasks"].as_array_mut().unwrap().push(subtask);
    rows["dependencies"][0]["blockedId"] = json!(key(52));
    assert!(check(&rows).is_ok());
    rows["dependencies"][0]["blockedId"] = json!(key(51));
    assert_eq!(check(&rows), Err(PreviewError::Data));
}

fn merge_rows() -> Value {
    let mut rows = scoped_fields();
    for name in ["fields", "fieldOptions", "fieldIterations", "fieldValues"] {
        rows[name] = json!([]);
    }
    let at = "2024-02-01T00:00:00Z";
    rows["views"] = json!([{
        "id":key(3),"createdAt":at,"updatedAt":at,"revision":"1","projectId":key(1),
        "title":"Table","layout":"table","taskFilter":"","sortOrder":0,"boardColumnFieldId":null,"boardSwimlane":"none","tableGrouping":"none",
        "roadmapStartFieldId":null,"roadmapEndFieldId":null,
        "sortField":null,"sortDirection":null,"thenField":null,"thenDirection":null
    }]);
    rows["viewTaskOrder"] =
        json!([{"projectId":key(1),"viewId":key(3),"taskId":key(2),"rank":"-12"}]);
    let event = |n, kind: &str| {
        json!({"recordId":key(n),"kind":kind,"revision":"1","occurredAt":at,"title":true,
            "description":true,"icon":false,"color":false,"sortOrder":false,"goalLink":false,
            "readme":false,"startDate":false,"endDate":false,"archived":false,"status":false,
            "progress":false,"views":false,"deleted":false,"priority":false,"estimate":false,
            "trackedMinutes":false,"fields":false,"customFields":false,"links":false,"assignees":false,
            "project":false})
    };
    rows["activity"] = json!([event(1, "project"), event(2, "task")]);
    rows
}

#[test]
fn all_256_files_round_trip_with_their_own_ids_and_contents() {
    let mut writer = Writer::new(Cursor::new(Vec::new()));
    let mut expected = BTreeMap::new();
    for byte in 0..=u8::MAX {
        let id = Uuid::now_v7();
        let name = format!("{}x-{byte:03}.png", "é".repeat(123));
        assert_eq!(name.len(), 255);
        let row = json!({
            "id":id.to_string(), "name":name, "size":1, "mimeType":"image/png",
            "createdAt":2, "updatedAt":2, "revision":"1", "goalId":key(1),
            "projectId":null, "workId":null, "workKind":null
        });
        writer.attach(&row.to_string(), &[byte][..]).unwrap();
        expected.insert(id, byte);
    }
    let goal = json!({
        "id":key(1), "createdAt":1, "updatedAt":1, "revision":"1",
        "title":"Garden", "description":"", "icon":"", "color":null, "sortOrder":0
    });
    let mut created = merge_rows()["activity"][0].clone();
    created["kind"] = json!("goal");
    created["occurredAt"] = json!(1);
    let rows = Collections::from([
        ("goals", vec![goal.to_string()]),
        ("activity", vec![created.to_string()]),
    ]);
    let zip = writer.finish(rows, None, true).unwrap().into_inner();
    let summary = preview(Cursor::new(&zip)).unwrap();
    assert_eq!(summary.attachments, 256);
    let owner = Uuid::now_v7();
    let (imported, plan) = merge::plan(Cursor::new(&zip), owner, |_, _| Ok(None)).unwrap();
    assert_eq!(summary, imported);
    let mut files = Files::open(Cursor::new(zip)).unwrap();
    for (_, item) in &plan.data().attachments {
        assert_eq!(item.record().owner(), owner);
        assert_eq!(
            files.read(item).unwrap(),
            [expected.remove(&item.id()).unwrap()]
        );
    }
    assert!(expected.is_empty());
}

#[test]
fn merge_checks_attachment_target_and_project_even_in_full_backups() {
    let owner = Uuid::now_v7();
    let mut rows = merge_rows();
    let path = format!("attachments/{}.png", key(4));
    let file = json!({
        "id":key(4), "name":"photo.png", "path":path, "mimeType":"image/png",
        "size":4, "sha256":hex::encode(Sha256::digest(b"file")),
    });
    let mut row = file.clone();
    row["createdAt"] = rows["tasks"][0]["createdAt"].clone();
    row["updatedAt"] = row["createdAt"].clone();
    row["revision"] = json!("1");
    row["projectId"] = json!(key(1));
    row["workId"] = json!(key(2));
    row["goalId"] = Value::Null;
    row["workKind"] = json!("task");
    rows["attachments"] = json!([row]);
    let check = |rows: &Value| {
        let bytes = package(rows, |m| m["attachments"] = json!([file]), Some(&path));
        merge::plan(Cursor::new(bytes), owner, |_, _| Ok(None))
    };
    let (_, plan) = check(&rows).unwrap();
    assert_eq!(plan.data().attachments[0].1.record().owner(), owner);
    let mut missing = rows.clone();
    let file_row = &mut missing["attachments"][0];
    file_row["goalId"] = json!(key(1));
    for field in ["projectId", "workId", "workKind"] {
        file_row[field] = Value::Null;
    }
    assert!(matches!(check(&missing), Err(PreviewError::Data)));
    let omitted = |m: &mut Value| m["includeAttachments"] = json!(false);
    let tampered = package(
        &rows,
        |m| {
            omitted(m);
            m["attachments"] = json!([file]);
        },
        Some(&path),
    );
    assert_eq!(preview(Cursor::new(&tampered)), Err(PreviewError::Manifest));
    assert!(matches!(
        merge::plan(Cursor::new(tampered), owner, |_, _| panic!(
            "unexpected staging"
        )),
        Err(PreviewError::Manifest)
    ));
    let rows_only = package(&rows, omitted, None);
    assert_eq!(preview(Cursor::new(rows_only)), Err(PreviewError::Data));
    let file_only = package(&empty(), omitted, Some(&path));
    assert_eq!(preview(Cursor::new(file_only)), Err(PreviewError::Archive));
    for (field, value) in [
        ("fileId", json!(key(6))),
        ("file_id", json!(key(6))),
        ("goalId", json!(key(1))),
        ("workKind", json!("subtask")),
        ("projectId", json!(key(5))),
        ("workId", json!(key(3))),
    ] {
        let mut invalid = rows.clone();
        invalid["attachments"][0][field] = value;
        assert!(matches!(check(&invalid), Err(PreviewError::Data)));
    }
}

#[test]
fn merge_requires_complete_scoped_references_and_history() {
    let owner = Uuid::now_v7();
    let check = |rows: &Value| {
        merge::plan(Cursor::new(package(rows, |_| {}, None)), owner, |_, _| {
            Ok(None)
        })
        .map(|(_, plan)| plan)
    };
    let rows = merge_rows();
    let plan = check(&rows).unwrap();
    assert!(plan.records().all(|(_, record)| record.owner() == owner));
    assert_eq!(plan.data().ranks[0].rank, -12);
    // Definitions alone cannot satisfy the required saved view and history.
    assert!(matches!(check(&scoped_fields()), Err(PreviewError::Data)));
    for (name, key, value) in [
        ("tasks", "status", json!("other")),
        ("tasks", "estimatePoints", json!(-1)),
        ("projects", "goalId", json!(key(50))),
        ("projects", "title", json!(" Trim ")),
        ("views", "projectId", json!(key(50))),
        ("views", "sortDirection", json!("desc")),
        ("viewTaskOrder", "taskId", json!(key(50))),
        ("activity", "revision", json!("2")),
        ("activity", "kind", json!("task")),
        ("activity", "occurredAt", json!("2024-01-01T00:00:00Z")),
    ] {
        let mut invalid = rows.clone();
        invalid[name][0][key] = value;
        assert!(
            matches!(check(&invalid), Err(PreviewError::Data)),
            "{name}.{key}"
        );
    }
    for name in ["activity", "views"] {
        let mut invalid = rows.clone();
        invalid[name] = json!([]);
        assert!(matches!(check(&invalid), Err(PreviewError::Data)));
    }
    let mut deleted = rows.clone();
    deleted["activity"][0]["deleted"] = json!(true);
    assert!(matches!(check(&deleted), Err(PreviewError::Data)));
}

#[test]
fn merge_accepts_exported_history_and_markdown_above_the_old_import_limits() {
    let mut rows = merge_rows();
    let description = "a".repeat(64 * 1024 + 1);
    rows["tasks"][0]["description"] = json!(description);
    rows["tasks"][0]["revision"] = json!("10001");
    let mut update = rows["activity"][1].clone();
    update["title"] = json!(false);
    let history = rows["activity"].as_array_mut().unwrap();
    for revision in 2..=10_001 {
        update["revision"] = json!(revision.to_string());
        history.push(update.clone());
    }

    let archive = package(&rows, |_| {}, None);
    let (_, plan) = merge::plan(Cursor::new(archive), Uuid::now_v7(), |_, _| Ok(None)).unwrap();
    assert_eq!(plan.data().history.len(), 10_002);
    assert_eq!(
        plan.data().work[0].1.fields().details.description,
        description
    );
}

#[test]
fn merge_checks_project_completion_against_top_level_tasks() {
    let owner = Uuid::now_v7();
    let check = |rows: &Value| {
        merge::plan(Cursor::new(package(rows, |_| {}, None)), owner, |_, _| {
            Ok(None)
        })
    };
    let mut rows = merge_rows();
    rows["projects"][0]["status"] = json!("completed");
    assert!(matches!(check(&rows), Err(PreviewError::Data)));
    rows["tasks"][0]["status"] = json!("done");
    let mut subtask = rows["tasks"][0].clone();
    subtask["id"] = json!(key(4));
    subtask["parentId"] = json!(key(2));
    subtask["status"] = json!("todo");
    rows["tasks"].as_array_mut().unwrap().push(subtask);
    let mut event = rows["activity"][1].clone();
    event["recordId"] = json!(key(4));
    event["kind"] = json!("subtask");
    rows["activity"].as_array_mut().unwrap().push(event);
    assert!(check(&rows).is_ok());
    rows["projects"][0]["status"] = json!("in_progress");
    assert!(matches!(check(&rows), Err(PreviewError::Data)));
}

#[test]
fn merge_preserves_manual_status_without_tasks() {
    let owner = Uuid::now_v7();
    let mut rows = merge_rows();
    rows["tasks"] = json!([]);
    rows["viewTaskOrder"] = json!([]);
    rows["activity"].as_array_mut().unwrap().truncate(1);
    for (state, expected) in [
        ("open", milestones_core::ProjectStatus::Open),
        ("in_progress", milestones_core::ProjectStatus::InProgress),
    ] {
        rows["projects"][0]["status"] = json!(state);
        let (_, plan) = merge::plan(Cursor::new(package(&rows, |_| {}, None)), owner, |_, _| {
            Ok(None)
        })
        .unwrap();
        assert_eq!(plan.data().projects[0].status(), expected);
    }
    rows["projects"][0]["status"] = json!("completed");
    assert!(matches!(
        merge::plan(Cursor::new(package(&rows, |_| {}, None)), owner, |_, _| Ok(
            None
        )),
        Err(PreviewError::Data)
    ));
}

#[test]
fn merge_preserves_valid_label_links_in_the_callers_scope() {
    let owner = Uuid::now_v7();
    let at = "2024-02-01T00:00:00Z";
    let mut rows = empty();
    rows["labels"] = json!([{
        "id":key(6), "revision":"1", "createdAt":at, "updatedAt":at,
        "projectId":null, "name":"Watering", "color":65536, "description":"Notes",
        "labelLinks":[["taskies", "https://taskies.example.com", "plant-care"]]
    }]);
    let archive = |rows: &Value| Cursor::new(package(rows, |_| {}, None));
    let (_, plan) = merge::plan(archive(&rows), owner, |_, _| Ok(None)).unwrap();
    let label = &plan.data().labels[0];
    assert_eq!(label.record().owner(), owner);
    assert_eq!(label.links().as_slice()[0].id(), "plant-care");
    assert_eq!(label.description(), "Notes");

    rows["labels"][0]["labelLinks"][0][0] = json!("habits");
    assert!(matches!(preview(archive(&rows)), Err(PreviewError::Data)));
}

#[test]
fn merge_validates_label_and_dependency_pairs_across_projects() {
    let owner = Uuid::now_v7();
    let check = |rows: &Value| {
        merge::plan(Cursor::new(package(rows, |_| {}, None)), owner, |_, _| {
            Ok(None)
        })
    };
    let mut rows = merge_rows();
    let mut other = rows["projects"][0].clone();
    other["id"] = json!(key(4));
    rows["projects"].as_array_mut().unwrap().push(other);
    let mut view = rows["views"][0].clone();
    view["id"] = json!(key(5));
    view["projectId"] = json!(key(4));
    rows["views"].as_array_mut().unwrap().push(view);
    let mut event = rows["activity"][0].clone();
    event["recordId"] = json!(key(4));
    rows["activity"].as_array_mut().unwrap().push(event);
    let at = "2024-02-01T00:00:00Z";
    rows["labels"] = json!([{
        "id":key(6), "revision":"1", "createdAt":at, "updatedAt":at,
        "projectId":null, "name":"Watering", "color":65536, "description":"Notes"
    }]);
    rows["labelAssignments"] = json!([{
        "id":key(7), "revision":"1", "createdAt":at, "updatedAt":at,
        "projectId":key(1), "workId":key(2), "workKind":"task", "labelId":key(6)
    }]);
    rows["dependencies"] = json!([{
        "id":key(8), "revision":"1", "createdAt":at, "updatedAt":at,
        "blockerId":key(4), "blockerKind":"project", "blockedId":key(2), "blockedKind":"task"
    }]);
    let (_, plan) = check(&rows).unwrap();
    assert!(plan.records().all(|(_, record)| record.owner() == owner));
    assert_eq!(plan.data().labels[0].color(), [1, 0, 0]);
    rows["labels"][0]["projectId"] = json!(key(1));
    assert!(check(&rows).is_ok());
    for (name, field, value) in [
        ("labels", "color", json!(16777216)),
        ("labels", "projectId", json!(key(4))),
        ("labels", "projectId", json!(key(20))),
        ("labelAssignments", "workKind", json!("subtask")),
        ("labelAssignments", "projectId", json!(key(4))),
        ("labelAssignments", "labelId", json!(key(30))),
        ("dependencies", "blockedKind", json!("project")),
        ("dependencies", "blockerId", json!(key(20))),
    ] {
        let mut invalid = rows.clone();
        invalid[name][0][field] = value;
        assert!(
            matches!(check(&invalid), Err(PreviewError::Data)),
            "{name}.{field}"
        );
    }
    for name in ["dependencies", "labelAssignments"] {
        let mut invalid = rows.clone();
        let mut duplicate = invalid[name][0].clone();
        duplicate["id"] = json!(key(9));
        invalid[name].as_array_mut().unwrap().push(duplicate);
        assert!(matches!(check(&invalid), Err(PreviewError::Data)));
    }
}

#[test]
fn merge_resolves_only_live_values_in_the_declared_field() {
    let owner = Uuid::now_v7();
    let check = |rows: &Value| {
        merge::plan(Cursor::new(package(rows, |_| {}, None)), owner, |_, _| {
            Ok(None)
        })
    };
    let mut rows = scoped_fields();
    let planning = merge_rows();
    rows["views"] = planning["views"].clone();
    rows["views"][0]["id"] = json!(key(20));
    rows["activity"] = planning["activity"].clone();
    let (_, plan) = check(&rows).unwrap();
    assert_eq!(plan.data().fields.len(), 3);
    let calendar = &plan.data().fields[&Uuid::parse_str(&key(5)).unwrap()].iterations;
    assert_eq!(calendar[0].name.as_deref(), Some("First sprint"));
    assert!(calendar[1].name.is_none());
    for (path, value) in [
        ("/fieldValues/0/optionId", json!(key(8))),
        ("/fieldValues/1/iterationId", json!(key(17))),
        ("/fieldValues/1/taskId", json!(key(1))),
        ("/fieldValues/0/projectId", json!(key(20))),
        ("/fieldIterations/1/ordinal", json!(3)),
        ("/fieldIterations/0/name", json!(" padded ")),
        ("/fieldOptions/0/description", json!("a\0b")),
        ("/fieldOptions/0/sortOrder", json!(1)),
        ("/fields/0/title", json!(" title ")),
    ] {
        let mut invalid = rows.clone();
        *invalid.pointer_mut(path).unwrap() = value;
        assert!(matches!(check(&invalid), Err(PreviewError::Data)), "{path}");
    }
}

#[test]
fn deleted_task_preserves_terminal_history_without_joining_live_work() {
    let owner = Uuid::now_v7();
    let check = |rows: &Value| {
        merge::plan(Cursor::new(package(rows, |_| {}, None)), owner, |_, _| {
            Ok(None)
        })
    };
    let mut rows = merge_rows();
    let at = "2024-02-01T00:00:00Z";
    let later = "2024-02-02T00:00:00Z";
    rows["tombstones"] = json!([{
        "id":key(4),"kind":"task","projectId":key(1),"parentId":null,
        "revision":"2","createdAt":at,"updatedAt":later,"deletedAt":later
    }]);
    let mut created = rows["activity"][1].clone();
    created["recordId"] = json!(key(4));
    let mut deleted = created.clone();
    deleted["occurredAt"] = json!(later);
    deleted["revision"] = json!("2");
    deleted["deleted"] = json!(true);
    deleted["title"] = json!(false);
    deleted["description"] = json!(false);
    rows["activity"]
        .as_array_mut()
        .unwrap()
        .extend([created, deleted]);
    let (summary, plan) = check(&rows).unwrap();
    assert_eq!(summary.tasks, 1);
    assert_eq!(plan.data().work.len(), 1);
    assert_eq!(plan.records().filter(|(_, r)| r.is_deleted()).count(), 1);
    for (path, value) in [
        ("/tombstones", json!([])),
        ("/tombstones/0/id", json!(key(2))),
        ("/tombstones/0/kind", json!("subtask")),
        ("/tombstones/0/projectId", json!(key(2))),
        ("/tombstones/0/revision", json!("3")),
        ("/tombstones/0/deletedAt", json!(at)),
        ("/activity/3/deleted", json!(false)),
        ("/activity/3/title", json!(true)),
        ("/activity/3/occurredAt", json!(at)),
        ("/viewTaskOrder/0/taskId", json!(key(4))),
    ] {
        let mut invalid = rows.clone();
        *invalid.pointer_mut(path).unwrap() = value;
        assert!(matches!(check(&invalid), Err(PreviewError::Data)), "{path}");
    }
    let selected = package(&rows, |m| m["projects"] = json!([key(1)]), None);
    assert_eq!(preview(Cursor::new(selected)), Err(PreviewError::Data));
    rows["tombstones"][0]["title"] = json!("not an archive field");
    assert!(matches!(check(&rows), Err(PreviewError::Data)));
}

#[test]
fn merge_rejects_a_subtask_that_is_older_than_its_task() {
    let owner = Uuid::now_v7();
    let check = |rows: &Value| {
        merge::plan(Cursor::new(package(rows, |_| {}, None)), owner, |_, _| {
            Ok(None)
        })
    };
    let mut rows = merge_rows();
    let mut subtask = rows["tasks"][0].clone();
    subtask["id"] = json!(key(4));
    subtask["parentId"] = json!(key(2));
    let mut event = rows["activity"][1].clone();
    event["recordId"] = json!(key(4));
    event["kind"] = json!("subtask");
    rows["tasks"].as_array_mut().unwrap().push(subtask);
    rows["activity"].as_array_mut().unwrap().push(event);
    assert!(check(&rows).is_ok());

    // A task can come from an older project, a subtask always came after its task.
    let later = "2024-02-02T00:00:00Z";
    for (collection, event, moved) in [("projects", 0usize, true), ("tasks", 1, false)] {
        let mut invalid = rows.clone();
        invalid[collection][0]["createdAt"] = json!(later);
        invalid[collection][0]["updatedAt"] = json!(later);
        invalid["activity"][event]["occurredAt"] = json!(later);
        assert_eq!(check(&invalid).is_ok(), moved, "{collection}");
    }
}

#[test]
fn board_columns_refer_to_an_eligible_field_in_the_exported_project() {
    let mut rows = scoped_fields();
    let date = "2024-02-01T00:00:00Z";
    rows["views"] = json!([{
        "id":key(16), "revision":"1", "createdAt":date, "updatedAt":date,
        "projectId":key(1), "title":"Board", "layout":"board", "taskFilter":"",
        "sortOrder":0, "sortField":null, "sortDirection":null, "thenField":null,
        "thenDirection":null, "boardColumnFieldId":key(3), "boardSwimlane":"none","tableGrouping":"none",
        "roadmapStartFieldId":null,"roadmapEndFieldId":null
    }]);
    let check = |data: &Value| preview(Cursor::new(package(data, |_| {}, None)));
    assert!(check(&rows).is_ok());

    let mut calendar = rows.clone();
    calendar["views"][0]["boardColumnFieldId"] = json!(key(5));
    calendar["viewWipLimits"] = json!([{
        "projectId":key(1), "viewId":key(16),
        "laneKind":"iteration", "laneId":key(9), "maxItems":0
    }]);
    assert!(check(&calendar).is_ok());
    calendar["viewWipLimits"][0]["laneId"] = json!(key(7));
    assert_eq!(check(&calendar), Err(PreviewError::Data));
    calendar["viewWipLimits"][0]["laneKind"] = json!("single_select");
    assert_eq!(check(&calendar), Err(PreviewError::Data));

    rows["views"][0]["layout"] = json!("table");
    assert_eq!(check(&rows), Err(PreviewError::Data));
    rows["views"][0]["boardColumnFieldId"] = Value::Null;
    assert!(check(&rows).is_ok());

    rows["views"][0]["layout"] = json!("board");
    rows["views"][0]["boardColumnFieldId"] = json!(key(17));
    assert_eq!(check(&rows), Err(PreviewError::Data));
    let mut other = rows["projects"][0].clone();
    other["id"] = json!(key(18));
    rows["projects"].as_array_mut().unwrap().push(other);
    rows["views"][0]["projectId"] = json!(key(18));
    rows["views"][0]["boardColumnFieldId"] = json!(key(3));
    assert_eq!(check(&rows), Err(PreviewError::Data));
}

#[test]
fn board_wip_rejects_duplicate_lanes_and_nonlocal_boards() {
    let mut rows = merge_rows();
    rows["views"][0]["layout"] = json!("board");
    rows["viewWipLimits"] = json!([{
        "projectId":key(1), "viewId":rows["views"][0]["id"],
        "laneKind":"todo", "laneId":null, "maxItems":0,
    }]);
    let check = |rows: &Value| preview(Cursor::new(package(rows, |_| {}, None)));
    assert!(check(&rows).is_ok());
    for (path, value) in [
        ("/viewWipLimits/0/projectId", json!(key(60))),
        ("/viewWipLimits/0/viewId", json!(key(60))),
        ("/viewWipLimits/0/maxItems", json!(100001)),
        ("/viewWipLimits/0/laneKind", json!("unassigned")),
        ("/views/0/layout", json!("table")),
    ] {
        let mut invalid = rows.clone();
        *invalid.pointer_mut(path).unwrap() = value;
        assert_eq!(check(&invalid), Err(PreviewError::Data), "{path}");
    }
    let duplicate = rows["viewWipLimits"][0].clone();
    rows["viewWipLimits"]
        .as_array_mut()
        .unwrap()
        .push(duplicate);
    assert_eq!(check(&rows), Err(PreviewError::Data));
}

#[test]
fn roadmap_sources_require_scoped_date_fields() {
    let mut rows = merge_rows();
    let at = "2024-02-01T00:00:00Z";
    rows["fields"] = json!([
        {"id":key(21),"projectId":key(1),"createdAt":at,"updatedAt":at,"revision":"1",
         "title":"Kickoff","fieldType":"date","sortOrder":0,"unit":null,"autoDurationDays":null,"autoBreakDays":null},
        {"id":key(22),"projectId":key(1),"createdAt":at,"updatedAt":at,"revision":"1",
         "title":"Launch","fieldType":"date","sortOrder":1,"unit":null,"autoDurationDays":null,"autoBreakDays":null}
    ]);
    rows["views"][0]["layout"] = json!("roadmap");
    rows["views"][0]["roadmapStartFieldId"] = json!(key(21));
    rows["views"][0]["roadmapEndFieldId"] = json!(key(22));
    let owner = Uuid::now_v7();
    let check = |rows: &Value| {
        merge::plan(Cursor::new(package(rows, |_| {}, None)), owner, |_, _| {
            Ok(None)
        })
    };
    let (_, plan) = check(&rows).unwrap();
    assert_eq!(
        plan.data().views[0].roadmap_start_field_id(),
        data::id(&key(21))
    );
    assert_eq!(
        plan.data().views[0].roadmap_end_field_id(),
        data::id(&key(22))
    );

    for (path, value) in [
        ("/views/0/layout", json!("table")),
        ("/views/0/roadmapEndFieldId", json!(key(23))),
        ("/fields/1/fieldType", json!("number")),
    ] {
        let mut invalid = rows.clone();
        *invalid.pointer_mut(path).unwrap() = value;
        assert!(matches!(check(&invalid), Err(PreviewError::Data)), "{path}");
    }
}

#[test]
fn full_and_selected_backups_require_the_saved_number_field_in_the_view_project() {
    check_backup_filter("number", ">=3");
}

#[test]
fn full_and_selected_backups_require_the_saved_date_field_in_the_view_project() {
    check_backup_filter("date", "<=@today+7d");
}

fn check_backup_filter(kind: &str, comparison: &str) {
    let mut rows = merge_rows();
    let at = "2024-02-01T00:00:00Z";
    rows["fields"] = json!([{
        "id":key(21),"projectId":key(1),"createdAt":at,"updatedAt":at,"revision":"1",
        "title":"Custom field","fieldType":kind,"sortOrder":0,"unit":null,"autoDurationDays":null,"autoBreakDays":null
    }]);
    let query = format!("{kind}.{}:{comparison}", key(21));
    rows["views"][0]["taskFilter"] = json!(query);
    let owner = Uuid::now_v7();
    for scope in [Value::Null, json!([key(1)])] {
        let check = |rows: &Value| {
            merge::plan(
                Cursor::new(package(
                    rows,
                    |manifest| manifest["projects"] = scope.clone(),
                    None,
                )),
                owner,
                |_, _| Ok(None),
            )
        };
        let (_, valid) = check(&rows).unwrap();
        assert_eq!(valid.data().views[0].filter(), query);
        let mut invalid = rows.clone();
        invalid["fields"][0]["fieldType"] = json!("text");
        assert!(matches!(check(&invalid), Err(PreviewError::Data)));
        invalid["fields"] = json!([]);
        assert!(matches!(check(&invalid), Err(PreviewError::Data)));
    }
}

#[test]
fn visible_fields_restore_once_and_require_exported_local_ids() {
    let mut rows = merge_rows();
    let at = "2024-02-01T00:00:00Z";
    rows["fields"] = json!([{
        "id":key(21),"projectId":key(1),"createdAt":at,"updatedAt":at,"revision":"1",
        "title":"Cost","fieldType":"number","sortOrder":0,"unit":null,"autoDurationDays":null,"autoBreakDays":null
    }]);
    let selection = json!({"projectId":key(1), "viewId":key(3), "fieldId":key(21)});
    rows["viewVisibleFields"] = json!([selection]);
    for scope in [Value::Null, json!([key(1)])] {
        let archive =
            |data: &Value| package(data, |manifest| manifest["projects"] = scope.clone(), None);
        let bytes = archive(&rows);
        let (_, plan) = merge::plan(Cursor::new(bytes), Uuid::now_v7(), |_, _| Ok(None)).unwrap();
        assert_eq!(
            plan.data().views[0].visible_field_ids()[0].to_string(),
            key(21)
        );
        for (key_path, value) in [
            ("/viewVisibleFields/0/fieldId", json!(key(99))),
            ("/viewVisibleFields/0/viewId", json!(key(99))),
            ("/viewVisibleFields/0/projectId", json!(key(99))),
            ("/views/0/layout", json!("roadmap")),
            ("/viewVisibleFields", json!([selection, selection])),
        ] {
            let mut invalid = rows.clone();
            *invalid.pointer_mut(key_path).unwrap() = value;
            let bytes = archive(&invalid);
            assert_eq!(preview(Cursor::new(&bytes)), Err(PreviewError::Data));
            assert!(matches!(
                merge::plan(Cursor::new(bytes), Uuid::now_v7(), |_, _| Ok(None)),
                Err(PreviewError::Data)
            ));
        }
    }
}

#[test]
fn full_and_selected_archives_restore_board_swimlanes() {
    let owner = Uuid::now_v7();
    for scope in [Value::Null, json!([key(1)])] {
        for (layout, value, expected) in [
            ("table", "none", BoardSwimlane::None),
            ("board", "none", BoardSwimlane::None),
            ("board", "priority", BoardSwimlane::Priority),
            ("roadmap", "none", BoardSwimlane::None),
        ] {
            let mut rows = merge_rows();
            rows["views"][0]["layout"] = json!(layout);
            rows["views"][0]["boardSwimlane"] = json!(value);
            let bytes = package(&rows, |manifest| manifest["projects"] = scope.clone(), None);
            let summary = preview(Cursor::new(&bytes)).unwrap();
            let (merged, plan) = merge::plan(Cursor::new(bytes), owner, |_, _| Ok(None)).unwrap();
            assert_eq!(merged, summary);
            assert_eq!(plan.data().views[0].board_swimlane(), expected);
        }
    }
}

#[test]
fn archives_restore_table_grouping_and_default_missing_settings() {
    let owner = Uuid::now_v7();
    let mut rows = merge_rows();
    rows["views"][0]["tableGrouping"] = json!("status");
    let archive = |rows: &Value| package(rows, |_| {}, None);
    let (_, plan) = merge::plan(Cursor::new(archive(&rows)), owner, |_, _| Ok(None)).unwrap();
    assert_eq!(plan.data().views[0].table_grouping(), TableGrouping::Status);

    rows["views"][0]["layout"] = json!("roadmap");
    assert_eq!(
        preview(Cursor::new(archive(&rows))),
        Err(PreviewError::Data)
    );

    rows["views"][0]
        .as_object_mut()
        .unwrap()
        .remove("tableGrouping");
    let (_, plan) = merge::plan(Cursor::new(archive(&rows)), owner, |_, _| Ok(None)).unwrap();
    assert_eq!(plan.data().views[0].table_grouping(), TableGrouping::None);
}

#[test]
fn archives_restore_table_columns_and_widths_and_reject_invalid_settings() {
    let owner = Uuid::now_v7();
    let mut rows = merge_rows();
    let archive = |rows: &Value| package(rows, |_| {}, None);
    let (_, plan) = merge::plan(Cursor::new(archive(&rows)), owner, |_, _| Ok(None)).unwrap();
    assert!(plan.data().views[0].table_column_widths().is_empty());
    assert!(plan.data().views[0].table_columns().is_empty());

    rows["views"][0]["tableColumns"] = json!(["status", "title"]);
    rows["views"][0]["tableColumnWidths"] = json!({"title": 320, "status": 140});
    let (_, plan) = merge::plan(Cursor::new(archive(&rows)), owner, |_, _| Ok(None)).unwrap();
    assert_eq!(plan.data().views[0].table_column_widths()["title"], 320);
    assert_eq!(plan.data().views[0].table_columns(), ["status", "title"]);

    for widths in [
        json!({"title": 87}),
        json!({"status": 960.5}),
        json!({"unknown": 140}),
        Value::Null,
    ] {
        rows["views"][0]["tableColumnWidths"] = widths;
        assert_eq!(
            preview(Cursor::new(archive(&rows))),
            Err(PreviewError::Data)
        );
    }
    rows["views"][0]["tableColumnWidths"] = json!({});
    for columns in [
        json!(["status"]),
        json!(["title", "title"]),
        json!(["title", ["due"]]),
        Value::Null,
    ] {
        rows["views"][0]["tableColumns"] = columns;
        assert_eq!(
            preview(Cursor::new(archive(&rows))),
            Err(PreviewError::Data)
        );
    }
    rows["views"][0]["layout"] = json!("board");
    rows["views"][0]["tableColumns"] = json!(["title"]);
    assert_eq!(
        preview(Cursor::new(archive(&rows))),
        Err(PreviewError::Data)
    );
}

#[test]
fn board_swimlane_is_required_canonical_and_restricted_to_boards() {
    let reject = |rows: &Value| {
        for scope in [Value::Null, json!([key(1)])] {
            let bytes = package(rows, |manifest| manifest["projects"] = scope, None);
            assert_eq!(preview(Cursor::new(&bytes)), Err(PreviewError::Data));
            assert!(matches!(
                merge::plan(Cursor::new(bytes), Uuid::now_v7(), |_, _| Ok(None)),
                Err(PreviewError::Data)
            ));
        }
    };
    let mut rows = merge_rows();
    for layout in ["table", "roadmap"] {
        rows["views"][0]["layout"] = json!(layout);
        rows["views"][0]["boardSwimlane"] = json!("priority");
        reject(&rows);
    }
    rows["views"][0]["layout"] = json!("board");
    for invalid in [
        Value::Null,
        json!(false),
        json!("Priority"),
        json!("status"),
        json!(" none"),
    ] {
        rows["views"][0]["boardSwimlane"] = invalid;
        reject(&rows);
    }
    rows["views"][0]
        .as_object_mut()
        .unwrap()
        .remove("boardSwimlane");
    reject(&rows);
    rows["views"][0]["board_swimlane"] = json!("priority");
    reject(&rows);
}
