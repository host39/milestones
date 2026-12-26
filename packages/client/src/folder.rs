use std::collections::HashMap;
use std::fs::{File, OpenOptions, create_dir_all, read_to_string, remove_dir_all, remove_file};
use std::io::{ErrorKind, Result, Write};
use std::path::PathBuf;

use milestones_contracts::sealed::SealedRecordDto;
use uuid::Uuid;

/// The sealed records that a device keeps, one file for each space and one line for each change.
#[derive(Clone, Debug)]
pub struct Folder(PathBuf);

fn write(mut file: File, records: &[SealedRecordDto]) -> Result<()> {
    let mut lines = Vec::new();
    for record in records {
        serde_json::to_writer(&mut lines, record)?;
        lines.push(b'\n');
    }
    file.write_all(&lines)?;
    file.sync_all()
}

impl Folder {
    pub fn new(path: PathBuf) -> Self {
        Self(path)
    }

    fn file(&self, space: Uuid) -> PathBuf {
        self.0.join(format!("{space}.jsonl"))
    }

    fn read(&self, space: Uuid) -> Result<Vec<SealedRecordDto>> {
        let text = match read_to_string(self.file(space)) {
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
            text => text?,
        };
        let mut newest = HashMap::new();
        let mut lines = 0;
        for line in text.lines() {
            let record: SealedRecordDto = serde_json::from_str(line)?;
            newest.insert((record.kind.clone(), record.id), record);
            lines += 1;
        }
        let mut records: Vec<_> = newest.into_values().collect();
        records.sort_by_key(|record| record.seq);
        if lines > 2 * records.len() {
            let shorter = self.0.join(format!("{space}.new"));
            write(File::create(&shorter)?, &records)?;
            std::fs::rename(shorter, self.file(space))?;
        }
        Ok(records)
    }

    /// The newest records of a space in the order of their positions, or nothing when a write was
    /// interrupted.
    pub fn kept(&self, space: Uuid) -> Vec<SealedRecordDto> {
        self.read(space).unwrap_or_else(|error| {
            tracing::warn!(%error, "client.folder.read.failed");
            self.drop_kept(space);
            Vec::new()
        })
    }

    /// Fails when the file has a gap now. Drop it then, and add nothing more.
    pub fn keep(&self, space: Uuid, records: &[SealedRecordDto]) -> Result<()> {
        create_dir_all(&self.0)?;
        let file = OpenOptions::new()
            .append(true)
            .create(true)
            .open(self.file(space))?;
        write(file, records)
    }

    pub fn drop_kept(&self, space: Uuid) {
        if let Err(error) = remove_file(self.file(space))
            && error.kind() != ErrorKind::NotFound
        {
            tracing::warn!(%error, "client.folder.remove.failed");
        }
    }

    /// Removes the records of every space.
    pub fn clear(&self) -> Result<()> {
        match remove_dir_all(&self.0) {
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
            done => done,
        }
    }
}

#[cfg(test)]
mod tests {
    use milestones_contracts::sealed::EnvelopeDto;

    use super::*;

    fn record(id: Uuid, seq: i64) -> SealedRecordDto {
        SealedRecordDto {
            cached_history: None,
            kind: "task".to_owned(),
            id,
            version: seq,
            seq,
            content: EnvelopeDto {
                kid: "key".to_owned(),
                sealed: "sealed".to_owned(),
            },
            removed: false,
            file_id: None,
        }
    }

    #[test]
    fn keeps_the_newest_records_and_drops_a_broken_file() {
        let path = std::env::temp_dir().join(format!(
            "milestones-folder-{}",
            milestones_core::clock::identifier()
        ));
        let folder = Folder::new(path);
        let (space, one, two) = (
            milestones_core::clock::identifier(),
            milestones_core::clock::identifier(),
            milestones_core::clock::identifier(),
        );
        assert_eq!(folder.kept(space), []);
        folder
            .keep(space, &[record(one, 1), record(two, 2)])
            .expect("keeps");
        folder.keep(space, &[record(one, 3)]).expect("keeps");
        let newest = [record(two, 2), record(one, 3)];
        assert_eq!(folder.kept(space), newest);

        for seq in 4..9 {
            folder.keep(space, &[record(one, seq)]).expect("keeps");
        }
        assert_eq!(folder.kept(space), [record(two, 2), record(one, 8)]);
        let text = read_to_string(folder.file(space)).expect("file");
        assert_eq!(text.lines().count(), 2);
        assert_eq!(folder.kept(milestones_core::clock::identifier()), []);

        std::fs::write(folder.file(space), &text[..text.len() - 9]).expect("cut off");
        assert_eq!(folder.kept(space), []);
        assert!(!folder.file(space).exists());
        folder.keep(space, &newest).expect("keeps");
        folder.clear().expect("clears");
        assert_eq!(folder.kept(space), []);
        folder.clear().expect("nothing is left");
    }
}
