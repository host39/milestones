use std::io::Cursor;

use jiff::Timestamp;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::data::COLLECTIONS;
use crate::tests::{key, merge_rows, scoped_fields};
use crate::{Collections, PreviewError, Writer, merge, preview};

fn archive(mut rows: Value) -> Vec<u8> {
    let mut data = Collections::new();
    for &(name, _) in COLLECTIONS {
        for row in rows[name].as_array_mut().unwrap() {
            for key in ["createdAt", "updatedAt", "occurredAt"] {
                if let Some(time) = row.get_mut(key) {
                    let at = time.as_str().unwrap().parse::<Timestamp>().unwrap();
                    *time = json!(at.as_microsecond());
                }
            }
            data.entry(name).or_default().push(row.to_string());
        }
    }
    Writer::new(Cursor::new(Vec::new()))
        .finish(data, None, true)
        .unwrap()
        .into_inner()
}

fn reused_choices() -> Value {
    let mut rows = scoped_fields();
    let planning = merge_rows();
    rows["activity"] = planning["activity"].clone();
    rows["views"] = planning["views"].clone();
    rows["views"][0]["id"] = json!(key(20));
    rows["views"][0]["layout"] = json!("board");
    // Both select fields contain option 7. Both calendars contain cycle 9.
    rows["fieldOptions"][2]["id"] = json!(key(7));
    let mut another = rows["fields"][2].clone();
    another["id"] = json!(key(11));
    another["sortOrder"] = json!(11);
    rows["fields"].as_array_mut().unwrap().push(another);
    let mut cycle = rows["fieldIterations"][0].clone();
    cycle["fieldId"] = json!(key(11));
    rows["fieldIterations"].as_array_mut().unwrap().push(cycle);
    rows
}

#[test]
fn field_local_choices_round_trip_with_values_and_board_limits() {
    for (field, kind, lane) in [(3, "single_select", 7), (5, "iteration", 9)] {
        let mut rows = reused_choices();
        rows["views"][0]["boardColumnFieldId"] = json!(key(field));
        rows["viewWipLimits"] = json!([{
            "projectId":key(1), "viewId":key(20), "laneKind":kind, "laneId":key(lane), "maxItems":2
        }]);
        let zip = archive(rows);
        let summary = preview(Cursor::new(&zip)).unwrap();
        let (imported, plan) =
            merge::plan(Cursor::new(zip), Uuid::now_v7(), |_, _| Ok(None)).unwrap();
        assert_eq!(summary, imported);
        assert_eq!(plan.data().fields.len(), 4);
        assert_eq!(
            plan.data().fields[&Uuid::parse_str(&key(field)).unwrap()]
                .values
                .len(),
            1
        );
        assert_eq!(plan.data().wip_limits.len(), 1);
    }
}

#[test]
fn duplicate_choices_within_a_field_and_duplicate_records_still_fail() {
    for (path, duplicate) in [
        ("/fieldOptions/1/id", 6),
        ("/fieldIterations/1/id", 9),
        ("/views/0/id", 1),
    ] {
        let mut rows = reused_choices();
        *rows.pointer_mut(path).unwrap() = json!(key(duplicate));
        assert_eq!(
            preview(Cursor::new(archive(rows))),
            Err(PreviewError::Data),
            "{path}"
        );
    }
}
