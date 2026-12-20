//! Validation of the stored ZIP format emitted by the server.
//! Preview never extracts files. Merge streams bytes to server-chosen private files.

mod data;
mod fields;
pub(crate) mod merge;
mod reader;
mod selection;
#[cfg(test)]
mod tests;
mod tombstones;

use std::collections::BTreeMap;
use std::io::{Read, Seek};

use jiff::Timestamp;
use milestones_core::Attachment;
use serde::Deserialize;
use uuid::Uuid;

use crate::backup::data::Fields;
use crate::backup::reader::Archive;

pub(crate) const MAX_BYTES: u64 = 1024 * 1024 * 1024;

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
    pub(crate) full_digest: Option<String>,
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

pub(crate) fn attachment_path(id: Uuid, mime: &str) -> String {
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

pub fn preview(input: impl Read + Seek) -> Result<Preview, PreviewError> {
    checked(input, |_, _| Ok(None)).map(|(summary, _, _)| summary)
}

fn checked(
    input: impl Read + Seek,
    mut stage: impl FnMut(Uuid, u64) -> Result<Option<std::fs::File>, PreviewError>,
) -> Result<(Preview, Fields, Vec<u8>), PreviewError> {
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
    let bytes = archive.data(manifest.data.size, &manifest.data.sha256)?;
    let summary = data::check(&bytes, &manifest, files)?;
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
    Ok((summary, manifest.counts, bytes))
}
