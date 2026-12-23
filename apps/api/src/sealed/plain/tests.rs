use jiff::Timestamp;
use milestones_core::{FieldType, Goal, Presentation, Record};
use milestones_device::rows::{Concerned, Event, name};
use serde_json::json;

use super::*;

const OWNER: &str = "018d0000-0000-7000-8000-000000000001";
const OTHER: &str = "018d0000-0000-7000-8000-000000000002";
const RECORD: &str = "018d0000-0000-7000-8000-000000000003";

fn id(text: &str) -> Uuid {
    text.parse().expect("ID")
}

fn goal(title: &str) -> PlainRecord {
    let record =
        Record::new(id(OTHER), Some(id(RECORD)), Timestamp::UNIX_EPOCH).expect("valid record");
    let goal = Goal::restore(record, title, Presentation::default(), 3).expect("valid goal");
    PlainRecord {
        kind: RecordKind::Goal,
        id: id(RECORD),
        content: json!(goal),
    }
}

#[test]
fn names_follow_the_database() {
    assert_eq!(
        name(FieldType::SingleSelect).expect("name"),
        "single_select"
    );
    assert_eq!(
        parse::<FieldType>("single_select").expect("type"),
        FieldType::SingleSelect
    );
    assert!(parse::<FieldType>("other").is_err());
}

#[test]
fn records_belong_to_the_account_that_sends_them() {
    let tables = write(id(OWNER), &[goal("Grow")]).expect("tables");
    for table in ["records", "goals"] {
        assert_eq!(tables[table][0]["owner_id"], OWNER);
    }
    let records = read(&tables).expect("records");
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].content["title"], "Grow");
    let print = fingerprint(&records).expect("fingerprint");
    assert_eq!(fingerprint(&records).expect("fingerprint"), print);
    assert_ne!(fingerprint(&[goal("Other")]).expect("fingerprint"), print);
}

#[test]
fn records_follow_the_rules_of_the_domain() {
    let mut empty = goal("Grow");
    empty.content["title"] = json!("");
    let mut broken = goal("Grow");
    broken.content = json!({"title": "Grow"});
    let mut alone = goal("Grow");
    alone.kind = RecordKind::Activity;
    alone.content = json!(Event {
        record: id(OTHER),
        revision: 1,
        actor: id(OWNER),
        at: Timestamp::UNIX_EPOCH,
        source: None,
        fields: Vec::new(),
        concerned: Concerned::default(),
    });
    for record in [empty, broken, alone] {
        let error = write(id(OWNER), &[record]).expect_err("refused");
        assert_eq!(error.code(), "VALIDATION_ERROR");
    }
}
