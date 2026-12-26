use std::io::{self, Read, Seek, SeekFrom};

use milestones_core::{MAX_BACKUP_ATTACHMENTS, MAX_BACKUP_DATA_BYTES};
use sha2::{Digest, Sha256};
use zip::read::ZipFile;
use zip::{CompressionMethod, ZipArchive};

use crate::{MAX_BYTES, PreviewError as Error};

const MANIFEST_LIMIT: u64 = 1024 * 1024;
const DATA_PATH: &str = "data.json";

pub(super) struct Archive<R>(ZipArchive<R>);

// Bound central directory allocation before the ZIP library indexes it.
// v1 writes a single disk with no comment and does not need ZIP64.
fn directory(reader: &mut (impl Read + Seek)) -> Result<usize, Error> {
    let size = reader.seek(SeekFrom::End(0)).map_err(|_| Error::Archive)?;
    if size > MAX_BYTES {
        return Err(Error::Limit);
    }
    let mut footer = [0u8; 22];
    reader
        .seek(SeekFrom::End(-22))
        .map_err(|_| Error::Archive)?;
    reader.read_exact(&mut footer).map_err(|_| Error::Archive)?;
    if &footer[..8] != b"PK\x05\x06\0\0\0\0"
        || footer[20..] != [0, 0]
        || footer[8..10] != footer[10..12]
    {
        return Err(Error::Archive);
    }
    let entries = u16::from_le_bytes([footer[10], footer[11]]);
    let length = u32::from_le_bytes(footer[12..16].try_into().expect("directory length"));
    let start = u32::from_le_bytes(footer[16..20].try_into().expect("directory offset"));
    if usize::from(entries) > MAX_BACKUP_ATTACHMENTS + 2 || length > 64 * 1024 {
        return Err(Error::Limit);
    }
    if entries < 2 || u64::from(start) + u64::from(length) + 22 != size {
        return Err(Error::Archive);
    }
    // Do not allow a ZIP64 locator to override the bounded catalog.
    reader
        .seek(SeekFrom::End(-42))
        .map_err(|_| Error::Archive)?;
    let mut signature = [0; 4];
    reader
        .read_exact(&mut signature)
        .map_err(|_| Error::Archive)?;
    if signature == *b"PK\x06\x07" {
        return Err(Error::Archive);
    }
    Ok(usize::from(entries))
}

impl<R: Read + Seek> Archive<R> {
    pub(super) fn open(mut reader: R) -> Result<Self, Error> {
        let count = directory(&mut reader)?;
        let mut zip = ZipArchive::new(reader).map_err(|_| Error::Archive)?;
        if zip.len() != count || zip.offset() != 0 || zip.has_duplicate_names() {
            return Err(Error::Archive);
        }
        zip.validate_header_consistency()
            .map_err(|_| Error::Archive)?;
        let mut remaining = MAX_BYTES;
        for index in 0..count {
            let file = zip.by_index(index).map_err(|_| Error::Archive)?;
            if !file.is_file()
                || file.encrypted()
                || file.compression() != CompressionMethod::Stored
                || file.size() != file.compressed_size()
                || file
                    .unix_mode()
                    .is_some_and(|mode| !matches!(mode & 0o170000, 0 | 0o100000))
                || file.name_raw().len() > 64
                || !file.name_raw().is_ascii()
                || file.name().map_err(|_| Error::Archive)?.as_bytes() != file.name_raw()
            {
                return Err(Error::Archive);
            }
            remaining = remaining.checked_sub(file.size()).ok_or(Error::Limit)?;
        }
        Ok(Self(zip))
    }

    pub(super) fn len(&self) -> usize {
        self.0.len()
    }

    pub(super) fn manifest(&mut self) -> Result<Vec<u8>, Error> {
        let file = self.0.by_name("manifest.json");
        let size = file.map_err(|_| Error::Manifest)?.size();
        if size > MANIFEST_LIMIT {
            return Err(Error::Limit);
        }
        self.content("manifest.json", size)
    }

    /// Without a checksum: for what was checked before, or has none.
    pub(super) fn content(&mut self, path: &str, size: u64) -> Result<Vec<u8>, Error> {
        let file = self.0.by_name(path).map_err(|_| Error::Archive)?;
        let mut bytes = Vec::with_capacity(size.min(file.size()) as usize);
        file.take(size + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| Error::Integrity)?;
        if bytes.len() as u64 != size {
            return Err(Error::Integrity);
        }
        Ok(bytes)
    }

    pub(super) fn data<T>(
        &mut self,
        size: u64,
        digest: &str,
        index: impl FnOnce(&mut dyn Read) -> T,
    ) -> Result<(impl Read + Seek + '_, T), Error> {
        if size > MAX_BACKUP_DATA_BYTES as u64 {
            return Err(Error::Limit);
        }
        let mut bytes = self.entry(DATA_PATH, size)?;
        let ranges = index(&mut bytes);
        // A parser can stop early. Finish reading and checking the entry before
        // reporting any JSON errors or revisiting its stored collection ranges.
        io::copy(&mut bytes, &mut io::sink()).map_err(|_| Error::Integrity)?;
        bytes.verify(digest)?;
        let reader = self.0.by_name_seek(DATA_PATH).map_err(|_| Error::Archive)?;
        Ok((reader, ranges))
    }

    pub(super) fn read(
        &mut self,
        path: &str,
        size: u64,
        digest: &str,
        mut output: Option<&mut dyn std::io::Write>,
    ) -> Result<(), Error> {
        let mut file = self.entry(path, size)?;
        let mut buffer = [0; 64 * 1024];
        loop {
            let n = file.read(&mut buffer).map_err(|_| Error::Integrity)?;
            if n == 0 {
                break;
            }
            if let Some(bytes) = &mut output {
                bytes.write_all(&buffer[..n]).map_err(|_| Error::Storage)?;
            }
        }
        file.verify(digest)
    }

    fn entry(&mut self, path: &str, size: u64) -> Result<CheckedEntry<ZipFile<'_, R>>, Error> {
        let file = self.0.by_name(path).map_err(|_| Error::Archive)?;
        if file.size() != size || file.name_raw() != path.as_bytes() {
            return Err(Error::Integrity);
        }
        Ok(CheckedEntry {
            reader: file,
            remaining: size,
            hash: Sha256::new(),
            failed: false,
        })
    }
}

struct CheckedEntry<R> {
    reader: R,
    remaining: u64,
    hash: Sha256,
    failed: bool,
}

impl<R: Read> Read for CheckedEntry<R> {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        let read = self.reader.read(bytes).and_then(|read| {
            self.remaining = self.remaining.checked_sub(read as u64).ok_or_else(|| {
                io::Error::new(io::ErrorKind::InvalidData, "archive entry exceeds its size")
            })?;
            self.hash.update(&bytes[..read]);
            Ok(read)
        });
        if let Err(error) = &read {
            self.failed |= error.kind() != io::ErrorKind::Interrupted;
        }
        read
    }
}

impl<R> CheckedEntry<R> {
    fn verify(self, digest: &str) -> Result<(), Error> {
        if self.failed || self.remaining != 0 || hex::encode(self.hash.finalize()) != digest {
            return Err(Error::Integrity);
        }
        Ok(())
    }
}
