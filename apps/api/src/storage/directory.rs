use std::fs::File;
use std::io::{self, ErrorKind, Read, Write};
use std::os::unix::fs::MetadataExt;
use std::path::Path;

use rustix::fs::{AtFlags, Dir, Mode, OFlags, linkat, mkdirat, openat, unlinkat};
use rustix::io::Errno;
use uuid::Uuid;

const IDENTITY: &str = ".milestones";
const DIRECTORY: OFlags = OFlags::RDONLY
    .union(OFlags::DIRECTORY)
    .union(OFlags::CLOEXEC);

pub fn lock(root: &Path, identity: Uuid) -> io::Result<File> {
    if !root.is_absolute() {
        return Err(ErrorKind::InvalidInput.into());
    }
    let parent = root.parent().ok_or(ErrorKind::InvalidInput)?;
    let name = root.file_name().ok_or(ErrorKind::InvalidInput)?;
    let parent = File::from(rustix::fs::open(parent, DIRECTORY, Mode::empty())?);
    match mkdirat(&parent, name, Mode::RWXU) {
        Ok(()) => parent.sync_all()?,
        Err(Errno::EXIST) => (),
        Err(error) => return Err(error.into()),
    }
    let directory = File::from(openat(
        &parent,
        name,
        DIRECTORY | OFlags::NOFOLLOW,
        Mode::empty(),
    )?);
    if directory.metadata()?.mode() & 0o077 != 0 {
        return Err(ErrorKind::PermissionDenied.into());
    }
    directory.try_lock()?;
    bind(&directory, identity)?;
    // Detect a read-only mount even if the directory's mode bits permit writing.
    let probe = format!(".probe-{}", Uuid::now_v7());
    create(&directory, &probe)?;
    remove(&directory, &probe)?;
    Ok(directory)
}

fn bind(directory: &File, identity: Uuid) -> io::Result<()> {
    match open(directory, IDENTITY) {
        Ok(mut marker) => {
            let mut bytes = [0; 16];
            marker.read_exact(&mut bytes)?;
            if marker.metadata()?.len() != 16 || bytes != *identity.as_bytes() {
                return Err(ErrorKind::InvalidData.into());
            }
        }
        Err(error) if error.kind() == ErrorKind::NotFound => {
            for entry in Dir::read_from(directory)? {
                if !matches!(entry?.file_name().to_bytes(), b"." | b"..") {
                    return Err(ErrorKind::DirectoryNotEmpty.into());
                }
            }
            let mut marker = create(directory, IDENTITY)?;
            marker.write_all(identity.as_bytes())?;
            marker.sync_all()?;
            directory.sync_all()?;
        }
        Err(error) => return Err(error),
    }
    Ok(())
}

pub fn create(directory: &File, name: &str) -> io::Result<File> {
    let flags = OFlags::WRONLY | OFlags::CLOEXEC | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW;
    Ok(openat(directory, name, flags, Mode::RUSR | Mode::WUSR)?.into())
}

pub fn open(directory: &File, name: &str) -> io::Result<File> {
    let flags = OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW | OFlags::NONBLOCK;
    let file = File::from(openat(directory, name, flags, Mode::empty())?);
    if !file.metadata()?.is_file() {
        return Err(ErrorKind::InvalidData.into());
    }
    Ok(file)
}

pub fn remove(directory: &File, name: &str) -> io::Result<()> {
    match unlinkat(directory, name, AtFlags::empty()) {
        Ok(()) | Err(Errno::NOENT) => Ok(()),
        Err(error) => Err(error.into()),
    }
}

pub fn link_pending(directory: &File, source: &str, name: &str) -> io::Result<()> {
    match open(directory, name) {
        Ok(_) => return Err(ErrorKind::AlreadyExists.into()),
        Err(error) if error.kind() == ErrorKind::NotFound => (),
        Err(error) => return Err(error),
    }
    let pending = format!("{name}.pending");
    linkat(
        directory,
        source,
        directory,
        pending.as_str(),
        AtFlags::empty(),
    )?;
    Ok(())
}

pub fn publish(directory: &File, name: &str) -> io::Result<()> {
    let pending = format!("{name}.pending");
    let original = open(directory, &pending)?.metadata()?;
    match linkat(
        directory,
        pending.as_str(),
        directory,
        name,
        AtFlags::empty(),
    ) {
        Ok(()) => (),
        Err(Errno::EXIST) => {
            // A crash can leave both names. Never drop the only copy on a collision.
            let existing = open(directory, name)?.metadata()?;
            if (original.dev(), original.ino()) != (existing.dev(), existing.ino()) {
                return Err(ErrorKind::AlreadyExists.into());
            }
        }
        Err(error) => return Err(error.into()),
    }
    directory.sync_all()?;
    remove(directory, &pending)?;
    directory.sync_all()
}

pub fn entries(
    directory: &File,
) -> io::Result<impl Iterator<Item = io::Result<String>> + Send + use<>> {
    Ok(Dir::read_from(directory)?
        .map(|entry| Ok(entry?.file_name().to_string_lossy().into_owned())))
}
