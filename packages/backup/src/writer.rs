use std::collections::BTreeMap;
use std::io::{self, BufWriter, Read, Seek, Write};

use jiff::Timestamp;
use milestones_core::BoxError;
use milestones_core::domains::sealed::RecordKind;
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

fn item(row: &str) -> Result<Value, BoxError> {
    let mut item: Value = serde_json::from_str(row)?;
    for key in ["createdAt", "updatedAt", "deletedAt", "occurredAt"] {
        if let Some(time) = item.get_mut(key) {
            let micros = time.as_i64().ok_or("invalid timestamp")?;
            *time = Value::String(Timestamp::from_microsecond(micros)?.to_string());
        }
    }
    Ok(item)
}

// Keep one record per line. Indenting every property in a long activity history
// can by itself take the file over the import limit.
fn write_data(
    mut out: impl Write,
    rows: impl Iterator<Item = Result<(&'static str, String), BoxError>>,
) -> Result<BTreeMap<&'static str, usize>, BoxError> {
    let mut counts: BTreeMap<_, _> = COLLECTIONS.iter().map(|&(name, _)| (name, 0)).collect();
    let mut previous = None;
    out.write_all(b"{")?;
    for row in rows {
        let (name, row) = row?;
        let count = counts.get_mut(name).ok_or("unknown collection")?;
        if previous != Some(name) {
            if *count != 0 {
                return Err("repeated collection".into());
            }
            if previous.is_some() {
                out.write_all(b"\n  ],")?;
            }
            write!(out, "\n  \"{name}\": [\n    ")?;
            previous = Some(name);
        } else {
            out.write_all(b",\n    ")?;
        }
        serde_json::to_writer(&mut out, &item(&row)?)?;
        *count += 1;
    }
    if previous.is_some() {
        out.write_all(b"\n  ]")?;
    }
    let mut started = previous.is_some();
    for (name, count) in &counts {
        if *count == 0 {
            if started {
                out.write_all(b",")?;
            }
            write!(out, "\n  \"{name}\": []")?;
            started = true;
        }
    }
    out.write_all(b"\n}")?;
    out.flush()?;
    Ok(counts)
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
        self,
        mut data: Collections,
        projects: Option<Vec<String>>,
        include_attachments: bool,
    ) -> Result<W, BoxError> {
        data.remove("attachments");
        let rows = data
            .into_iter()
            .flat_map(|(name, rows)| rows.into_iter().map(move |row| Ok((name, row))));
        self.finish_rows(rows, projects, include_attachments)
    }

    /// Like `finish` for a staged snapshot. Rows of a collection must be consecutive.
    /// Attachment metadata always comes from `attach`.
    pub fn finish_rows(
        mut self,
        rows: impl Iterator<Item = Result<(&'static str, String), BoxError>>,
        projects: Option<Vec<String>>,
        include_attachments: bool,
    ) -> Result<W, BoxError> {
        if !include_attachments && !self.rows.is_empty() {
            return Err("inconsistent backup attachments".into());
        }
        let attachments = self.rows.into_iter().map(|row| Ok(("attachments", row)));
        self.zip.start_file("data.json", stored())?;
        let mut writer = DigestWriter {
            inner: &mut self.zip,
            size: 0,
            hash: Sha256::new(),
        };
        let counts = write_data(
            BufWriter::with_capacity(64 * 1024, &mut writer),
            rows.chain(attachments),
        )?;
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
        writer.omit(RecordKind::Work, Uuid::now_v7());
        writer.omit(RecordKind::Work, first);
        let bytes = writer.finish(Collections::new(), None, true)?;
        let preview = crate::preview(bytes).expect("a readable partial backup");
        assert_eq!(preview.full_digest, None);
        assert_eq!(
            preview.omissions,
            Some(vec![
                format!("2 missing (project), first ID {first}"),
                format!("2 work items with missing data, first ID {first}"),
            ])
        );
        Ok(())
    }

    #[test]
    fn staged_rows_keep_a_line_per_record_and_escape_user_text() -> Result<(), BoxError> {
        let title = "Garden \"notes\"\n菜園";
        let row = json!({"title":title,"createdAt":0}).to_string();
        let rows = [Ok(("goals", row.clone())), Ok(("goals", row))];
        let mut bytes = Vec::new();
        let counts = write_data(&mut bytes, rows.into_iter())?;
        assert_eq!(counts["goals"], 2);
        assert_eq!(counts["attachments"], 0);
        let text = String::from_utf8(bytes)?;
        assert!(text.starts_with("{\n  \"goals\": [\n"));
        assert_eq!(
            text.lines()
                .filter(|line| line.starts_with("    {"))
                .count(),
            2
        );
        let data: Value = serde_json::from_str(&text)?;
        assert_eq!(data["goals"][0]["title"], title);
        assert_eq!(data["goals"][1]["createdAt"], "1970-01-01T00:00:00Z");
        Ok(())
    }

    #[test]
    fn incomplete_or_out_of_order_staging_fails_the_export() {
        let row = |name| Ok((name, "{}".to_owned()));
        for rows in [
            vec![row("goals"), Err("scratch read failed".into())],
            vec![row("goals"), row("tasks"), row("goals")],
            vec![row("unknown")],
        ] {
            let result =
                Writer::new(Cursor::new(Vec::new())).finish_rows(rows.into_iter(), None, true);
            assert!(result.is_err());
        }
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
