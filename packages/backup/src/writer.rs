use std::collections::BTreeMap;
use std::io::{self, Read, Seek, Write};

use jiff::Timestamp;
use milestones_core::BoxError;
use milestones_core::domains::sealed::RecordKind;
use serde::ser::{Error, Serialize, SerializeSeq, Serializer};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use uuid::Uuid;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

use crate::data::COLLECTIONS;
use crate::{Omission, attachment_path};

/// Rows by collection, each one as JSON. Times are in microseconds. A collection without rows can be
/// left out.
pub type Collections = BTreeMap<&'static str, Vec<String>>;

// Materialize only one record at a time when pretty-printing the compact rows.
struct Rows<'a>(&'a [String]);

impl Serialize for Rows<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut seq = serializer.serialize_seq(Some(self.0.len()))?;
        for row in self.0 {
            let mut item: Value = serde_json::from_str(row).map_err(S::Error::custom)?;
            for key in ["createdAt", "updatedAt", "deletedAt", "occurredAt"] {
                if let Some(time) = item.get_mut(key) {
                    let micros = time
                        .as_i64()
                        .ok_or_else(|| S::Error::custom("invalid timestamp"))?;
                    let timestamp =
                        Timestamp::from_microsecond(micros).map_err(S::Error::custom)?;
                    *time = Value::String(timestamp.to_string());
                }
            }
            seq.serialize_element(&item)?;
        }
        seq.end()
    }
}

struct DigestWriter<W> {
    inner: W,
    hash: Sha256,
    size: u64,
}

impl<W: Write> Write for DigestWriter<W> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let written = self.inner.write(bytes)?;
        self.hash.update(&bytes[..written]);
        self.size += written as u64;
        Ok(written)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

/// Writes one archive: first the files, then the records.
pub struct Writer<W: Write + Seek> {
    zip: ZipWriter<W>,
    rows: Vec<String>,
    entries: Vec<Value>,
    omissions: BTreeMap<RecordKind, Omission>,
}

fn stored() -> SimpleFileOptions {
    SimpleFileOptions::default().compression_method(CompressionMethod::Stored)
}

impl<W: Write + Seek> Writer<W> {
    pub fn new(output: W) -> Self {
        Self {
            zip: ZipWriter::new(output),
            rows: Vec::new(),
            entries: Vec::new(),
            omissions: BTreeMap::new(),
        }
    }

    /// The archive can be merged, but cannot stand in for all of the account.
    pub fn omit(&mut self, kind: RecordKind, id: Uuid) {
        let item = self.omissions.entry(kind).or_insert_with(|| Omission {
            kind: kind.to_string(),
            count: 0,
            first_id: id,
        });
        item.count = item.count.saturating_add(1);
        item.first_id = item.first_id.min(id);
    }

    /// Adds the file of an attachment with its row.
    pub fn attach(&mut self, row: &str, mut file: impl Read) -> Result<(), BoxError> {
        let mut item: Value = serde_json::from_str(row)?;
        let id = Uuid::parse_str(item["id"].as_str().ok_or("invalid id")?)?;
        let path = attachment_path(id, item["mimeType"].as_str().ok_or("invalid media type")?);
        self.zip.start_file(&path, stored())?;
        let mut hash = Sha256::new();
        let mut remaining = item["size"].as_u64().ok_or("invalid size")?;
        let mut buffer = [0u8; 64 * 1024];
        loop {
            let n = file.read(&mut buffer)?;
            if n == 0 {
                break;
            }
            remaining = remaining.checked_sub(n as u64).ok_or("file grew")?;
            hash.update(&buffer[..n]);
            self.zip.write_all(&buffer[..n])?;
        }
        if remaining != 0 {
            return Err("file truncated".into());
        }
        item["sha256"] = Value::String(hex::encode(hash.finalize()));
        item["path"] = Value::String(path);
        self.rows.push(serde_json::to_string(&item)?);
        self.entries.push(json!({
            "id":item["id"], "path":item["path"], "name":item["name"],
            "mimeType":item["mimeType"], "size":item["size"], "sha256":item["sha256"]
        }));
        Ok(())
    }

    /// Adds the rows of the other collections and returns the output. `projects` is the selection,
    /// or `None` for the whole account.
    pub fn finish(
        mut self,
        mut data: Collections,
        projects: Option<Vec<String>>,
        include_attachments: bool,
    ) -> Result<W, BoxError> {
        if !include_attachments && !self.rows.is_empty() {
            return Err("inconsistent backup attachments".into());
        }
        for (name, _) in COLLECTIONS {
            data.entry(name).or_default();
        }
        data.insert("attachments", self.rows);
        let counts: BTreeMap<_, _> = data.iter().map(|(name, rows)| (name, rows.len())).collect();
        let rows: BTreeMap<_, _> = data.iter().map(|(name, rows)| (name, Rows(rows))).collect();
        self.zip.start_file("data.json", stored())?;
        let mut writer = DigestWriter {
            inner: &mut self.zip,
            size: 0,
            hash: Sha256::new(),
        };
        serde_json::to_writer_pretty(&mut writer, &rows)?;
        let mut manifest = json!({
            "format":"milestones-backup", "version":1, "app":env!("CARGO_PKG_VERSION"),
            "createdAt":Timestamp::now().to_string(), "projects":projects, "counts":counts,
            "data":{"path":"data.json","size":writer.size,"sha256":hex::encode(writer.hash.finalize())},
            "includeAttachments":include_attachments, "attachments":self.entries,
        });
        if !self.omissions.is_empty() {
            manifest["omissions"] = json!(self.omissions.into_values().collect::<Vec<_>>());
        }
        self.zip.start_file("manifest.json", stored())?;
        serde_json::to_writer_pretty(&mut self.zip, &manifest)?;
        Ok(self.zip.finish()?)
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;

    #[test]
    fn omissions_are_grouped_and_never_qualify_for_replacement() -> Result<(), BoxError> {
        let mut writer = Writer::new(Cursor::new(Vec::new()));
        let first = Uuid::now_v7();
        writer.omit(RecordKind::Project, Uuid::now_v7());
        writer.omit(RecordKind::Project, first);
        let bytes = writer.finish(Collections::new(), None, true)?;
        let preview = crate::preview(bytes).expect("a readable partial backup");
        assert_eq!(preview.full_digest, None);
        assert_eq!(
            preview.omissions,
            Some(vec![format!("2 missing (project), first ID {first}")])
        );
        Ok(())
    }

    #[test]
    fn empty_attachment_lists_preserve_the_export_choice() -> Result<(), BoxError> {
        for include in [true, false] {
            let bytes =
                Writer::new(Cursor::new(Vec::new())).finish(Collections::new(), None, include)?;
            let mut zip = zip::ZipArchive::new(bytes)?;
            let manifest: Value = serde_json::from_reader(zip.by_name("manifest.json")?)?;
            assert_eq!(manifest["includeAttachments"], include);
            assert_eq!(manifest["attachments"], json!([]));
        }
        Ok(())
    }
}
