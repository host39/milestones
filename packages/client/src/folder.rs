use std::collections::HashMap;
use std::fs::{File, OpenOptions, create_dir_all, read_to_string, remove_dir_all, remove_file};
use std::io::{Error, ErrorKind, Read, Result, Seek, SeekFrom, Write};
use std::path::PathBuf;

use milestones_contracts::sealed::SealedRecordDto;
use uuid::Uuid;

/// The sealed records that a device keeps, one file for each space and one line for each change.
#[derive(Clone, Debug)]
pub struct Folder {
    path: PathBuf,
    #[cfg(unix)]
    root: PathBuf,
}

fn write(mut file: File, records: &[SealedRecordDto]) -> Result<()> {
    let mut lines = Vec::new();
    for record in records {
        serde_json::to_writer(&mut lines, record)?;
        lines.push(b'\n');
    }
    file.write_all(&lines)?;
    file.sync_all()
}

fn last_position(file: &mut File) -> Result<i64> {
    let end = file.seek(SeekFrom::End(0))?;
    let incorrect = || Error::new(ErrorKind::InvalidData, "Cached record page is incomplete");
    let delimiter = end.checked_sub(1).ok_or_else(incorrect)?;
    file.seek(SeekFrom::Start(delimiter))?;
    let mut newline = [0];
    file.read_exact(&mut newline)?;
    if newline[0] != b'\n' {
        return Err(incorrect());
    }

    let mut block = [0; 4096];
    let mut start = delimiter;
    while start != 0 {
        let length = start.min(block.len() as u64) as usize;
        start -= length as u64;
        file.seek(SeekFrom::Start(start))?;
        file.read_exact(&mut block[..length])?;
        if let Some(line) = block[..length].iter().rposition(|byte| *byte == b'\n') {
            start += line as u64 + 1;
            break;
        }
    }
    file.seek(SeekFrom::Start(start))?;
    let record: SealedRecordDto = serde_json::from_reader(file.take(delimiter - start))?;
    Ok(record.seq)
}

impl Folder {
    /// The root already exists. A write syncs each cache directory through that root.
    pub fn new(path: PathBuf, root: PathBuf) -> Self {
        assert!(
            path.starts_with(&root),
            "cache path must be inside its root"
        );
        Self {
            path,
            #[cfg(unix)]
            root,
        }
    }

    fn file(&self, space: Uuid) -> PathBuf {
        self.path.join(format!("{space}.jsonl"))
    }

    fn read(&self, space: Uuid) -> Result<Vec<SealedRecordDto>> {
        let text = match read_to_string(self.file(space)) {
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
            text => text?,
        };
        if !text.is_empty() && !text.ends_with('\n') {
            return Err(Error::new(
                ErrorKind::InvalidData,
                "Cached record page is incomplete",
            ));
        }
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
            let shorter = self.path.join(format!("{space}.new"));
            write(File::create(&shorter)?, &records)?;
            std::fs::rename(shorter, self.file(space))?;
            #[cfg(unix)]
            File::open(&self.path)?.sync_all()?;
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

    /// Saves a fresh complete prefix or extends an existing prefix at `after`.
    pub fn keep(&self, space: Uuid, after: i64, records: &[SealedRecordDto]) -> Result<()> {
        if records.first().is_none_or(|record| record.seq <= after) {
            return Err(Error::new(
                ErrorKind::InvalidData,
                "Cached record page did not advance",
            ));
        }
        if after == 0 {
            create_dir_all(&self.path)?;
            let fresh = self.path.join(format!("{space}.new"));
            write(File::create(&fresh)?, records)?;
            std::fs::rename(fresh, self.file(space))?;
        } else {
            let mut file = OpenOptions::new()
                .read(true)
                .append(true)
                .open(self.file(space))?;
            if last_position(&mut file)? != after {
                return Err(Error::new(
                    ErrorKind::InvalidData,
                    "Expected cached record position has changed",
                ));
            }
            write(file, records)?;
        }
        #[cfg(unix)]
        for directory in self.path.ancestors() {
            File::open(directory)?.sync_all()?;
            if directory == self.root {
                break;
            }
        }
        Ok(())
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
        match remove_dir_all(&self.path) {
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
        let folder = Folder::new(path, std::env::temp_dir());
        let (space, one, two) = (
            milestones_core::clock::identifier(),
            milestones_core::clock::identifier(),
            milestones_core::clock::identifier(),
        );
        assert_eq!(folder.kept(space), []);
        folder
            .keep(space, 0, &[record(one, 1), record(two, 2)])
            .expect("keeps");
        folder.keep(space, 2, &[record(one, 3)]).expect("keeps");
        let newest = [record(two, 2), record(one, 3)];
        assert_eq!(folder.kept(space), newest);

        for seq in 4..9 {
            folder
                .keep(space, seq - 1, &[record(one, seq)])
                .expect("keeps");
        }
        assert_eq!(folder.kept(space), [record(two, 2), record(one, 8)]);
        let text = read_to_string(folder.file(space)).expect("file");
        assert_eq!(text.lines().count(), 2);
        assert_eq!(folder.kept(milestones_core::clock::identifier()), []);

        std::fs::write(folder.file(space), &text[..text.len() - 9]).expect("cut off");
        assert_eq!(folder.kept(space), []);
        assert!(!folder.file(space).exists());
        assert!(folder.keep(space, 8, &[record(one, 9)]).is_err());
        assert!(!folder.file(space).exists());
        folder.keep(space, 0, &newest).expect("keeps");
        assert!(folder.keep(space, 4, &[record(one, 5)]).is_err());
        assert_eq!(folder.kept(space), newest);
        folder.clear().expect("clears");
        assert_eq!(folder.kept(space), []);
        folder.clear().expect("nothing is left");
    }

    #[test]
    fn a_replaced_copy_can_extend_a_position_after_a_large_tail_record() {
        let space = Uuid::now_v7();
        let root = std::env::temp_dir();
        let folder = Folder::new(root.join(format!("milestones-folder-{space}")), root);
        let id = Uuid::now_v7();
        folder
            .keep(space, 0, &[record(id, 2)])
            .expect("original copy");
        let mut large = record(id, 6);
        large.content.sealed = "A".repeat(10_000);
        folder
            .keep(space, 0, &[large])
            .expect("replace original copy");
        let latest = record(id, 7);
        folder
            .keep(space, 6, std::slice::from_ref(&latest))
            .expect("append after the large record");
        assert_eq!(folder.kept(space), [latest]);
        let file = folder.file(space);
        let size = std::fs::metadata(&file).expect("size").len();
        OpenOptions::new()
            .write(true)
            .open(&file)
            .expect("open cache")
            .set_len(size - 1)
            .expect("interrupt the last line");
        assert_eq!(folder.kept(space), []);
        folder.clear().expect("clear fixture");
    }
}
