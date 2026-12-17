use std::io::{Cursor, Write};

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
    let mut counts = json!({});
    for &(name, _) in data::COLLECTIONS {
        counts[name] = json!(data[name].as_array().map_or(0, Vec::len));
    }
    let mut manifest = json!({
        "format":"milestones-backup", "version":1, "app":"0.0.0",
        "createdAt":"2026-06-01T00:00:00Z", "projects":null,
        "data":{"path":"data.json","size":bytes.len(),"sha256":hex::encode(Sha256::digest(&bytes))},
        "counts":counts, "attachments":[],
    });
    change(&mut manifest);
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    let options = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
    zip.start_file("manifest.json", options).unwrap();
    serde_json::to_writer_pretty(&mut zip, &manifest).unwrap();
    zip.start_file("data.json", options).unwrap();
    zip.write_all(&bytes).unwrap();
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
