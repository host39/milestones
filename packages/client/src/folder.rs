use std::collections::HashMap;
use std::fs::{File, OpenOptions, create_dir_all, remove_dir_all, remove_file};
use std::io::{Error, ErrorKind, Read, Result, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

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

fn last_record(file: &mut File) -> Result<SealedRecordDto> {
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
    Ok(serde_json::from_reader(file.take(delimiter - start))?)
}

fn read_records(path: &Path) -> Result<(Vec<SealedRecordDto>, usize)> {
    let file = match File::open(path) {
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok((Vec::new(), 0)),
        open => open?,
    };
    read_log(file)
}

fn read_log(mut file: File) -> Result<(Vec<SealedRecordDto>, usize)> {
    let mut text = String::new();
    file.read_to_string(&mut text)?;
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
    Ok((records, lines))
}

fn matches_checkpoint(record: &SealedRecordDto, history: Uuid, seq: i64) -> bool {
    record.cached_history == Some(history) && record.seq == seq
}

fn remove_cache_file(path: PathBuf) {
    if let Err(error) = remove_file(path)
        && error.kind() != ErrorKind::NotFound
    {
        tracing::warn!(%error, "client.folder.remove.failed");
    }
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

    fn checkpoint(&self, space: Uuid) -> PathBuf {
        self.path.join(format!("{space}.checkpoint.jsonl"))
    }

    fn pending_checkpoint(&self, space: Uuid) -> PathBuf {
        self.path.join(format!("{space}.checkpoint.new"))
    }

    fn read(&self, space: Uuid) -> Result<Vec<SealedRecordDto>> {
        let (records, lines) = read_records(&self.file(space))?;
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
            remove_cache_file(self.file(space));
            Vec::new()
        })
    }

    /// Reads a preserved checkpoint without rewriting it or the current cache.
    pub fn kept_checkpoint(&self, space: Uuid, history: Uuid, seq: i64) -> Vec<SealedRecordDto> {
        let Ok((records, _)) = read_records(&self.checkpoint(space)) else {
            return Vec::new();
        };
        if records
            .last()
            .is_some_and(|last| matches_checkpoint(last, history, seq))
        {
            records
        } else {
            Vec::new()
        }
    }

    /// Preserve the exact durable checkpoint before the next page may displace it.
    pub fn keep_checkpoint(
        &self,
        space: Uuid,
        after: i64,
        records: &[SealedRecordDto],
        checkpoint: Option<(Uuid, i64)>,
    ) -> Result<()> {
        if let Some((history, seq)) = checkpoint {
            self.preserve_checkpoint(space, history, seq)?;
        }
        self.keep(space, after, records)
    }

    fn preserve_checkpoint(&self, space: Uuid, history: Uuid, seq: i64) -> Result<()> {
        let shadow = self.checkpoint(space);
        if File::open(&shadow)
            .and_then(|mut file| last_record(&mut file))
            .is_ok_and(|last| matches_checkpoint(&last, history, seq))
        {
            return Ok(());
        }
        let mut file = match File::open(self.file(space)) {
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
            opened => opened?,
        };
        // If the current log has already advanced, leave the existing shadow alone.
        match last_record(&mut file) {
            Ok(last) if matches_checkpoint(&last, history, seq) => {}
            Ok(_) => return Ok(()),
            Err(error)
                if matches!(
                    error.kind(),
                    ErrorKind::InvalidData | ErrorKind::UnexpectedEof
                ) =>
            {
                return Ok(());
            }
            Err(error) => return Err(error),
        }
        file.seek(SeekFrom::Start(0))?;
        let (records, _) = read_log(file)?;
        let pending = self.pending_checkpoint(space);
        let saved = (|| {
            write(File::create(&pending)?, &records)?;
            std::fs::rename(&pending, shadow)?;
            self.sync_directories()
        })();
        if saved.is_err() {
            remove_cache_file(pending);
        }
        saved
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
            if last_record(&mut file)?.seq != after {
                return Err(Error::new(
                    ErrorKind::InvalidData,
                    "Expected cached record position has changed",
                ));
            }
            write(file, records)?;
        }
        self.sync_directories()
    }

    fn sync_directories(&self) -> Result<()> {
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
        remove_cache_file(self.file(space));
        remove_cache_file(self.checkpoint(space));
        remove_cache_file(self.pending_checkpoint(space));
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
    use std::fs::read_to_string;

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
    fn a_checkpoint_survives_restart_and_an_interrupted_current_page() {
        let space = Uuid::now_v7();
        let history = Uuid::now_v7();
        let root = std::env::temp_dir();
        let path = root.join(format!("milestones-folder-{space}"));
        let folder = Folder::new(path.clone(), root.clone());
        let id = Uuid::now_v7();
        let mut old = record(id, 1);
        old.cached_history = Some(history);
        folder
            .keep(space, 0, std::slice::from_ref(&old))
            .expect("initial cache");
        let mut newer = record(id, 2);
        newer.cached_history = Some(history);
        folder
            .keep_checkpoint(space, 1, std::slice::from_ref(&newer), Some((history, 1)))
            .expect("extend the cache");
        let current = folder.file(space);
        let size = std::fs::metadata(&current).expect("size").len();
        OpenOptions::new()
            .write(true)
            .open(current)
            .expect("current cache")
            .set_len(size - 1)
            .expect("interrupt the current page");

        let reopened = Folder::new(path, root);
        assert!(reopened.kept(space).is_empty());
        assert!(
            reopened
                .kept_checkpoint(space, Uuid::now_v7(), 1)
                .is_empty()
        );
        assert!(reopened.kept_checkpoint(space, history, 2).is_empty());
        assert!(
            reopened
                .kept_checkpoint(Uuid::now_v7(), history, 1)
                .is_empty()
        );
        assert_eq!(reopened.kept_checkpoint(space, history, 1), [old]);
        reopened.drop_kept(space);
        assert!(reopened.kept_checkpoint(space, history, 1).is_empty());
        reopened.clear().expect("clear fixture");
    }

    #[test]
    fn a_failed_replacement_keeps_the_existing_shadow() {
        let space = Uuid::now_v7();
        let history = Uuid::now_v7();
        let root = std::env::temp_dir();
        let folder = Folder::new(root.join(format!("milestones-folder-{space}")), root);
        let id = Uuid::now_v7();
        let row = |seq| SealedRecordDto {
            cached_history: Some(history),
            ..record(id, seq)
        };
        folder.keep(space, 0, &[row(1)]).expect("initial cache");
        folder
            .keep_checkpoint(space, 1, &[row(2)], Some((history, 1)))
            .expect("preserve the durable prefix");
        let pending = folder.pending_checkpoint(space);
        create_dir_all(&pending).expect("prevent staging a newer shadow");
        assert!(
            folder
                .keep_checkpoint(space, 0, &[row(3)], Some((history, 2)))
                .is_err()
        );
        assert_eq!(folder.kept(space), [row(2)]);
        assert_eq!(folder.kept_checkpoint(space, history, 1), [row(1)]);
        assert!(folder.kept_checkpoint(space, history, 2).is_empty());

        remove_dir_all(pending).expect("unblock a retry");
        folder
            .keep_checkpoint(space, 0, &[row(3)], Some((history, 2)))
            .expect("replace the previous checkpoint");
        assert_eq!(folder.kept(space), [row(3)]);
        assert_eq!(folder.kept_checkpoint(space, history, 2), [row(2)]);
        assert!(folder.kept_checkpoint(space, history, 1).is_empty());
        folder.clear().expect("clear fixture");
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
