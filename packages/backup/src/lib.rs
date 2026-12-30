//! The backup archive: a stored ZIP, for the server and for a device with an encrypted account.
//! Preview never extracts files. Merge streams bytes to files that the caller chose.

mod data;
mod fields;
pub mod merge;
pub mod protected;
mod reader;
mod selection;
#[cfg(test)]
mod tests;
mod tombstones;
mod writer;

use std::collections::BTreeMap;
use std::io::{Read, Seek};

use jiff::Timestamp;
use milestones_core::Attachment;
use milestones_core::domains::sealed::RecordKind;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::data::Fields;
use crate::reader::Archive;
pub use crate::writer::{Collections, Writer};

pub const MAX_BYTES: u64 = 1024 * 1024 * 1024;

#[derive(Debug, PartialEq, Eq)]
pub enum PreviewError {
    Storage,
    Archive,
    Limit,
    Unsupported,
    Manifest,
    Version,
    Integrity,
    Data,
    /// The password is wrong, or the encrypted file is damaged.
    Password,
}

impl PreviewError {
    /// The HTTP status, the code and what to tell a person. `None` when it is not about the backup.
    pub fn explain(&self) -> Option<(u16, &'static str, &'static str)> {
        Some(match self {
            Self::Storage => return None,
            Self::Archive => (
                400,
                "INVALID_ARCHIVE",
                "The backup must contain a valid Milestones ZIP archive.",
            ),
            Self::Manifest => (
                400,
                "INVALID_MANIFEST",
                "The backup manifest is missing or invalid.",
            ),
            Self::Version => (
                400,
                "UNSUPPORTED_BACKUP_VERSION",
                "This backup version is not supported.",
            ),
            Self::Integrity => (
                400,
                "BACKUP_INTEGRITY",
                "A backup file is incomplete or its checksum does not match.",
            ),
            Self::Data => (
                400,
                "INVALID_BACKUP_DATA",
                "The backup records do not match the expected format or counts.",
            ),
            Self::Password => (
                400,
                "BACKUP_DECRYPTION_FAILED",
                "The password is incorrect or the encrypted backup is damaged.",
            ),
            Self::Unsupported => (
                422,
                "UNSUPPORTED_BACKUP_CONTENT",
                "The backup contains unsupported records or settings. No records were imported.",
            ),
            Self::Limit => (
                413,
                "PAYLOAD_TOO_LARGE",
                "The backup exceeds the upload or processing limits.",
            ),
        })
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct Preview {
    pub version: u32,
    pub created_at: String,
    pub projects: u32,
    pub goals: u32,
    pub tasks: u32,
    pub subtasks: u32,
    pub attachments: u32,
    /// Omitted records by kind, with one example ID from each.
    pub omissions: Option<Vec<String>>,
    /// Of a full account with its files, which can replace another one.
    pub full_digest: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Manifest {
    format: String,
    version: u32,
    app: String,
    created_at: String,
    #[serde(deserialize_with = "selection::projects")]
    projects: Option<milestones_core::BackupProjects>,
    include_attachments: bool,
    counts: Fields,
    #[serde(deserialize_with = "milestones_contracts::object::deserialize")]
    data: Entry,
    attachments: Vec<AttachmentObject>,
    #[serde(default)]
    omissions: Vec<Omission>,
}

/// Bound the manifest and the preview even when an entire space cannot be read.
#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Omission {
    kind: String,
    count: u32,
    first_id: Uuid,
}

impl Manifest {
    fn omissions(&self) -> Option<Vec<String>> {
        if self.omissions.is_empty() {
            return None;
        }
        let summaries = self.omissions.iter().map(|item| {
            if item.kind == RecordKind::Work.as_str() {
                let work = if item.count == 1 {
                    "work item"
                } else {
                    "work items"
                };
                return format!(
                    "{} {work} with missing data, first ID {}",
                    item.count, item.first_id
                );
            }
            if item.kind == RecordKind::View.as_str() {
                let views = if item.count == 1 { "view" } else { "views" };
                return format!(
                    "Missing data from {} {views}, first ID {}",
                    item.count, item.first_id
                );
            }
            let kind = item.kind.replace('_', " ");
            format!(
                "{} missing ({kind}), first ID {}",
                item.count, item.first_id
            )
        });
        Some(summaries.collect())
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    path: String,
    size: u64,
    sha256: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct AttachmentEntry {
    id: String,
    path: String,
    size: u64,
    sha256: String,
    name: String,
    mime_type: String,
}

#[derive(Deserialize)]
#[serde(transparent)]
struct AttachmentObject(
    #[serde(deserialize_with = "milestones_contracts::object::deserialize")] AttachmentEntry,
);

fn attachment_path(id: Uuid, mime: &str) -> String {
    let extension = match mime {
        "image/png" => "png",
        "image/jpeg" => "jpg",
        "application/pdf" => "pdf",
        _ => "bin",
    };
    format!("attachments/{id}.{extension}")
}

impl AttachmentEntry {
    fn validate(&self) -> Result<(), PreviewError> {
        let id = data::id(&self.id).ok_or(PreviewError::Manifest)?;
        if self.path != attachment_path(id, &self.mime_type)
            || self.name.len() > 255
            || Attachment::validate_name(&self.name).is_err()
            || self.mime_type.trim().is_empty()
            || self.mime_type.chars().any(char::is_control)
        {
            return Err(PreviewError::Manifest);
        }
        Ok(())
    }
}

fn manifest(bytes: &[u8]) -> Result<Manifest, PreviewError> {
    let mut parser = serde_json::Deserializer::from_slice(bytes);
    let mut value: Manifest = milestones_contracts::object::deserialize(&mut parser)
        .map_err(|_| PreviewError::Manifest)?;
    parser.end().map_err(|_| PreviewError::Manifest)?;
    if value.format != "milestones-backup" || value.app.trim().is_empty() {
        return Err(PreviewError::Manifest);
    }
    if value.version != 1 {
        return Err(PreviewError::Version);
    }
    let mut seen = std::collections::BTreeSet::new();
    for item in &value.omissions {
        let kind = item
            .kind
            .parse::<RecordKind>()
            .map_err(|_| PreviewError::Manifest)?;
        if item.count == 0 || !seen.insert(kind) {
            return Err(PreviewError::Manifest);
        }
    }
    if value.data.path != "data.json"
        || (!value.include_attachments && !value.attachments.is_empty())
    {
        return Err(PreviewError::Manifest);
    }
    value.created_at = value
        .created_at
        .parse::<Timestamp>()
        .map_err(|_| PreviewError::Manifest)?
        .to_string();
    Ok(value)
}

/// The files of an archive that [`merge::plan`] accepted before.
pub struct Files<R>(Archive<R>);

impl<R: Read + Seek> Files<R> {
    pub fn open(input: R) -> Result<Self, PreviewError> {
        Archive::open(input).map(Self)
    }

    pub fn read(&mut self, item: &Attachment) -> Result<Vec<u8>, PreviewError> {
        self.read_as(item.id(), item)
    }

    /// Reads the original archive entry after a transfer has reassigned its record ID.
    pub fn read_as(&mut self, original: Uuid, item: &Attachment) -> Result<Vec<u8>, PreviewError> {
        let path = attachment_path(original, item.media_type());
        self.0.content(&path, item.byte_size())
    }
}

/// Preview an archive whose contents stay fixed for the duration of the read.
pub fn preview(input: impl Read + Seek) -> Result<Preview, PreviewError> {
    checked(input, |_, _| Ok(None), |_, _| true)
}

fn checked(
    input: impl Read + Seek,
    mut stage: impl FnMut(Uuid, u64) -> Result<Option<std::fs::File>, PreviewError>,
    mut collect: impl FnMut(&str, Fields) -> bool,
) -> Result<Preview, PreviewError> {
    let mut archive = Archive::open(input)?;
    let manifest = manifest(&archive.manifest()?)?;
    if archive.len() != manifest.attachments.len() + 2 {
        return Err(PreviewError::Archive);
    }
    let mut files = BTreeMap::new();
    for AttachmentObject(item) in &manifest.attachments {
        item.validate()?;
        if files.insert(item.id.as_str(), item).is_some() {
            return Err(PreviewError::Manifest);
        }
    }
    let summary = {
        let (reader, ranges) =
            archive.data(manifest.data.size, &manifest.data.sha256, data::index)?;
        data::check(reader, ranges, &manifest, files, &mut collect)?
    };
    for AttachmentObject(item) in &manifest.attachments {
        let id = data::id(&item.id).ok_or(PreviewError::Manifest)?;
        let mut file = stage(id, item.size)?;
        archive.read(
            &item.path,
            item.size,
            &item.sha256,
            file.as_mut().map(|f| f as &mut dyn std::io::Write),
        )?;
        if let Some(file) = file {
            file.sync_all().map_err(|_| PreviewError::Storage)?;
        }
    }
    Ok(summary)
}
