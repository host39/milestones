use std::collections::{BTreeMap, HashSet};
use std::fmt;

use jiff::Timestamp;
use milestones_core::MAX_BACKUP_ROWS;
use serde::de::{Error as _, MapAccess, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer};
use serde_json::{Value, value::RawValue};
use uuid::{Uuid, Variant, Version};

use crate::fields::FieldIndex;
use crate::selection::Selection;
use crate::tombstones::Tombstones;
use crate::{AttachmentEntry, Manifest, Preview, PreviewError};

pub(super) fn id(value: &str) -> Option<Uuid> {
    Uuid::parse_str(value).ok().filter(|id| {
        id.get_variant() == Variant::RFC4122
            && id.get_version() == Some(Version::SortRand)
            && id.to_string() == value
    })
}

const RECORD: &[&str] = &["id", "revision", "createdAt", "updatedAt"];
pub(super) const COLLECTIONS: &[(&str, &[&str])] = &[
    (
        "goals",
        &["title", "description", "icon", "color", "sortOrder"],
    ),
    (
        "projects",
        &[
            "title",
            "goalId",
            "shortDescription",
            "readme",
            "icon",
            "color",
            "startDate",
            "endDate",
            "archived",
            "status",
        ],
    ),
    (
        "fields",
        &[
            "projectId",
            "title",
            "fieldType",
            "sortOrder",
            "unit",
            "autoDurationDays",
            "autoBreakDays",
        ],
    ),
    (
        "fieldOptions",
        &[
            "id",
            "projectId",
            "fieldId",
            "fieldType",
            "sortOrder",
            "name",
            "color",
            "description",
        ],
    ),
    (
        "fieldIterations",
        &[
            "id",
            "projectId",
            "fieldId",
            "fieldType",
            "ordinal",
            "firstDate",
            "lastDate",
            "durationDays",
            "name",
        ],
    ),
    (
        "views",
        &[
            "projectId",
            "title",
            "layout",
            "boardColumnFieldId",
            "boardSwimlane",
            "roadmapStartFieldId",
            "roadmapEndFieldId",
            "taskFilter",
            "sortOrder",
            "sortField",
            "sortDirection",
            "thenField",
            "thenDirection",
        ],
    ),
    ("viewVisibleFields", &["projectId", "viewId", "fieldId"]),
    (
        "viewWipLimits",
        &["projectId", "viewId", "laneKind", "laneId", "maxItems"],
    ),
    (
        "tasks",
        &[
            "projectId",
            "parentId",
            "title",
            "description",
            "status",
            "priority",
            "sortOrder",
            "startDate",
            "dueDate",
            "estimatePoints",
            "trackedMinutes",
        ],
    ),
    (
        "workLinks",
        &[
            "projectId",
            "workId",
            "workKind",
            "position",
            "app",
            "server",
            "remoteId",
        ],
    ),
    ("labels", &["projectId", "name", "description", "color"]),
    (
        "labelAssignments",
        &["projectId", "workId", "workKind", "labelId"],
    ),
    (
        "dependencies",
        &["blockerId", "blockerKind", "blockedId", "blockedKind"],
    ),
    (
        "attachments",
        &[
            "goalId",
            "projectId",
            "workId",
            "workKind",
            "name",
            "mimeType",
            "size",
            "path",
            "sha256",
        ],
    ),
    (
        "fieldValues",
        &[
            "projectId",
            "taskId",
            "fieldId",
            "fieldType",
            "textValue",
            "dateValue",
            "numberValue",
            "optionId",
            "iterationId",
        ],
    ),
    ("viewTaskOrder", &["projectId", "viewId", "taskId", "rank"]),
    (
        "tombstones",
        &["kind", "deletedAt", "projectId", "parentId"],
    ),
    (
        "activity",
        &[
            "recordId",
            "kind",
            "revision",
            "occurredAt",
            "title",
            "description",
            "icon",
            "color",
            "sortOrder",
            "goalLink",
            "readme",
            "startDate",
            "endDate",
            "archived",
            "status",
            "progress",
            "views",
            "deleted",
            "priority",
            "estimate",
            "trackedMinutes",
            "fields",
            "customFields",
            "links",
            "assignees",
            "project",
        ],
    ),
];

// Reject duplicate keys before collecting a row. The nested settings and
// label links have explicit shapes and size limits.
pub(super) struct Fields(pub(super) BTreeMap<String, Value>);

impl<'de> Deserialize<'de> for Fields {
    fn deserialize<D: Deserializer<'de>>(input: D) -> Result<Self, D::Error> {
        input.deserialize_map(Flat)
    }
}

struct Flat;

impl<'de> Visitor<'de> for Flat {
    type Value = Fields;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a flat record")
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Fields, A::Error> {
        let mut values = BTreeMap::new();
        while let Some(key) = map.next_key::<String>()? {
            let raw = map.next_value::<&RawValue>()?.get();
            if values.len() >= 32 || key.len() > 64 {
                return Err(A::Error::custom("invalid field"));
            }
            let value = if key == "tableColumnWidths" && raw.len() <= 16_384 {
                serde_json::Deserializer::from_str(raw)
                    .deserialize_map(ColumnWidths)
                    .map_err(A::Error::custom)?
            } else if key == "tableColumns" && raw.len() <= 8192 {
                let columns = serde_json::from_str::<Vec<String>>(raw).map_err(A::Error::custom)?;
                Value::Array(columns.into_iter().map(Value::String).collect())
            } else if key == "labelLinks" && raw.len() <= 160_000 {
                let links =
                    serde_json::from_str::<Vec<[String; 3]>>(raw).map_err(A::Error::custom)?;
                Value::Array(
                    links
                        .into_iter()
                        .map(|link| Value::from(Vec::from(link)))
                        .collect(),
                )
            } else {
                if raw.starts_with(['[', '{']) {
                    return Err(A::Error::custom("invalid field"));
                }
                serde_json::from_str(raw).map_err(A::Error::custom)?
            };
            if values.insert(key, value).is_some() {
                return Err(A::Error::custom("duplicate field"));
            }
        }
        Ok(Fields(values))
    }
}

struct ColumnWidths;

impl<'de> Visitor<'de> for ColumnWidths {
    type Value = Value;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a map of column widths")
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Value, A::Error> {
        let mut widths = serde_json::Map::new();
        while let Some(column) = map.next_key::<String>()? {
            if widths.len() >= 104 || column.len() > 36 {
                return Err(A::Error::custom("invalid column width"));
            }
            let width = map.next_value::<u16>()?;
            if widths.insert(column, Value::from(width)).is_some() {
                return Err(A::Error::custom("duplicate column width"));
            }
        }
        Ok(Value::Object(widths))
    }
}

fn valid_field(collection: &str, key: &str, value: &Value) -> bool {
    if key == "revision" {
        return value
            .as_str()
            .and_then(|s| s.parse::<i64>().ok())
            .is_some_and(|n| n > 0);
    }
    if collection == "activity" && key != "kind" {
        return if key == "source" {
            value == "taskies"
        } else {
            value.is_boolean()
        };
    }
    match key {
        "name" if collection == "fieldIterations" => value.is_null() || value.is_string(),
        "title" | "name" => value.as_str().is_some_and(|s| !s.trim().is_empty()),
        "archived" => value.is_boolean(),
        "tableColumnWidths" if collection == "views" => value.is_object(),
        "tableColumns" if collection == "views" => value.is_array(),
        "labelLinks" if collection == "labels" => crate::fields::parse_label_links(value).is_some(),
        // Bound allocations before copying into AppLink. A 200-scalar ID can
        // occupy up to 800 UTF-8 bytes. Core checks the actual character count.
        "server" => value.as_str().is_some_and(|s| s.len() <= 2048),
        "remoteId" => value.as_str().is_some_and(|s| s.len() <= 800),
        "position" | "maxItems" | "size" | "sortOrder" | "ordinal" | "durationDays" => {
            value.as_u64().is_some()
        }
        "rank" => value.as_str().is_some_and(|s| s.parse::<i64>().is_ok()),
        "color" | "trackedMinutes" | "autoDurationDays" | "autoBreakDays" => {
            value.is_null() || value.as_u64().is_some()
        }
        "estimatePoints" | "numberValue" => value.is_null() || value.is_number(),
        "startDate" | "endDate" | "dueDate" | "dateValue" | "firstDate" | "lastDate" => {
            value.is_null()
                || value.as_str().is_some_and(|s| {
                    s.parse::<jiff::civil::Date>()
                        .is_ok_and(|d| d.to_string() == s)
                })
        }
        "unit" | "textValue" | "sortField" | "sortDirection" | "thenField" | "thenDirection" => {
            value.is_null() || value.is_string()
        }
        _ => value.is_string(),
    }
}

struct State<'a> {
    files: BTreeMap<&'a str, &'a AttachmentEntry>,
    ids: HashSet<Uuid>,
    subtasks: u32,
    fields: FieldIndex,
    tombstones: Tombstones,
    selection: Option<Selection>,
}

impl State<'_> {
    fn validate_values(
        &mut self,
        name: &str,
        row: &BTreeMap<String, Value>,
        record: bool,
    ) -> Option<()> {
        let goal_file = name == "attachments" && !row["goalId"].is_null();
        for (key, value) in row {
            if goal_file && matches!(key.as_str(), "projectId" | "workId" | "workKind") {
                value.is_null().then_some(())?;
                continue;
            }
            // A remote ID is opaque text, never a local record identity.
            if key == "id" || (key.ends_with("Id") && key != "remoteId") {
                if value.is_null()
                    && (matches!(
                        key.as_str(),
                        "parentId"
                            | "goalId"
                            | "laneId"
                            | "optionId"
                            | "iterationId"
                            | "boardColumnFieldId"
                            | "roadmapStartFieldId"
                            | "roadmapEndFieldId"
                    ) || (matches!(name, "labels" | "tombstones") && key == "projectId"))
                {
                    continue;
                }
                let uuid = id(value.as_str()?)?;
                // Options and iterations belong to one field. FieldIndex checks their
                // composite keys separately from account-wide record identities.
                if record && key == "id" && !self.ids.insert(uuid) {
                    return None;
                }
            } else if key.ends_with("At") {
                value.as_str()?.parse::<Timestamp>().ok()?;
            } else if !valid_field(name, key, value) {
                return None;
            }
        }
        Some(())
    }

    fn validate(&mut self, name: &str, keys: &[&str], Fields(row): &Fields) -> Option<()> {
        let record = !matches!(
            name,
            "fieldOptions"
                | "fieldIterations"
                | "fieldValues"
                | "viewTaskOrder"
                | "viewVisibleFields"
                | "viewWipLimits"
                | "workLinks"
                | "activity"
        );
        let common = if record { RECORD } else { &[] };
        let optional_fields = if name == "views" {
            ["tableGrouping", "tableColumnWidths", "tableColumns"]
                .iter()
                .filter(|&&key| row.contains_key(key))
                .count()
        } else if name == "activity" {
            usize::from(row.contains_key("source"))
        } else if name == "labels" {
            usize::from(row.contains_key("labelLinks"))
        } else {
            0
        };
        if row.len() != common.len() + keys.len() + optional_fields
            || !common.iter().chain(keys).all(|key| row.contains_key(*key))
        {
            return None;
        }
        self.validate_values(name, row, record)?;
        if name == "activity" && row["links"] == true {
            let task = matches!(row["kind"].as_str()?, "task" | "subtask");
            let created_from_taskies = row.get("source").is_some_and(|source| source == "taskies")
                && row["revision"] == "1"
                && row["deleted"] != true;
            let links_only = !row
                .iter()
                .any(|(key, value)| key != "links" && value.as_bool() == Some(true));
            if !task || !(created_from_taskies || links_only) {
                return None;
            }
        }
        if let Some(selection) = &mut self.selection {
            selection.record(name, row)?;
        }
        self.fields.record(name, row)?;
        self.tombstones.record(name, row)?;
        if name == "tasks" && !row["parentId"].is_null() {
            self.subtasks += 1;
        }
        if name == "attachments" {
            let file = self.files.remove(row["id"].as_str()?)?;
            if row["path"] != file.path
                || row["name"] != file.name
                || row["mimeType"] != file.mime_type
                || row["sha256"] != file.sha256
                || row["size"].as_u64()? != file.size
            {
                return None;
            }
        }
        Some(())
    }
}

struct Rows<'a, 'b> {
    name: &'a str,
    keys: &'a [&'a str],
    expected: u32,
    state: &'a mut State<'b>,
    collect: &'a mut dyn FnMut(&str, Fields) -> bool,
}

impl<'de> Visitor<'de> for Rows<'_, '_> {
    type Value = ();

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("an array of records")
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<(), A::Error> {
        let mut count = 0;
        while let Some(row) = seq.next_element::<Fields>()? {
            count += 1;
            if count > self.expected
                || self.state.validate(self.name, self.keys, &row).is_none()
                || !(self.collect)(self.name, row)
            {
                return Err(A::Error::custom("invalid row"));
            }
        }
        if count != self.expected {
            return Err(A::Error::custom("count mismatch"));
        }
        Ok(())
    }
}

struct Collections<'a, 'b> {
    expected: &'a BTreeMap<String, u32>,
    state: &'a mut State<'b>,
    collect: &'a mut dyn FnMut(&str, Fields) -> bool,
}

impl<'de> Visitor<'de> for Collections<'_, '_> {
    type Value = ();

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("the planning collections")
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<(), A::Error> {
        // Borrow collection slices and validate in dependency order regardless
        // of object key order. Do not retain a parsed copy of the whole account.
        let mut collections = BTreeMap::new();
        while let Some(name) = map.next_key::<String>()? {
            if !self.expected.contains_key(&name) {
                return Err(A::Error::custom("unknown collection"));
            }
            let raw = map.next_value::<&RawValue>()?;
            if collections.insert(name, raw).is_some() {
                return Err(A::Error::custom("duplicate collection"));
            }
        }
        for &(name, keys) in COLLECTIONS {
            let raw = collections
                .get(name)
                .ok_or_else(|| A::Error::custom("missing collection"))?;
            let mut parser = serde_json::Deserializer::from_str(raw.get());
            parser
                .deserialize_seq(Rows {
                    name,
                    keys,
                    expected: self.expected[name],
                    state: self.state,
                    collect: self.collect,
                })
                .map_err(A::Error::custom)?;
        }
        Ok(())
    }
}

pub(super) fn check<'a>(
    bytes: &[u8],
    manifest: &Manifest,
    files: BTreeMap<&'a str, &'a AttachmentEntry>,
    collect: &mut dyn FnMut(&str, Fields) -> bool,
) -> Result<Preview, PreviewError> {
    let mut counts = BTreeMap::new();
    let mut remaining = MAX_BACKUP_ROWS as u64;
    if manifest.counts.0.len() != COLLECTIONS.len() {
        return Err(PreviewError::Manifest);
    }
    for &(name, _) in COLLECTIONS {
        let value = manifest
            .counts
            .0
            .get(name)
            .and_then(Value::as_u64)
            .ok_or(PreviewError::Manifest)?;
        remaining = remaining.checked_sub(value).ok_or(PreviewError::Limit)?;
        counts.insert(name.to_owned(), value as u32);
    }
    let mut state = State {
        files,
        ids: HashSet::new(),
        subtasks: 0,
        fields: FieldIndex::default(),
        tombstones: Tombstones::default(),
        selection: manifest.projects.as_ref().map(Selection::new),
    };
    let mut parser = serde_json::Deserializer::from_slice(bytes);
    parser
        .deserialize_map(Collections {
            expected: &counts,
            state: &mut state,
            collect,
        })
        .map_err(|_| PreviewError::Data)?;
    parser.end().map_err(|_| PreviewError::Data)?;
    if !state.files.is_empty()
        || !state.fields.complete()
        || !state.tombstones.complete(&state.fields)
        || state
            .selection
            .is_some_and(|s| !s.complete(counts["projects"]))
    {
        return Err(PreviewError::Data);
    }
    Ok(Preview {
        version: manifest.version,
        created_at: manifest.created_at.clone(),
        projects: counts["projects"],
        goals: counts["goals"],
        tasks: counts["tasks"] - state.subtasks,
        subtasks: state.subtasks,
        attachments: counts["attachments"],
        omissions: manifest.omissions(),
        full_digest: (manifest.projects.is_none()
            && manifest.include_attachments
            && manifest.omissions.is_empty())
        .then(|| manifest.data.sha256.clone()),
    })
}
