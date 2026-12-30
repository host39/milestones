use std::fs::File;
#[cfg(not(unix))]
use std::io::{self, ErrorKind};
#[cfg(not(unix))]
use std::path::Path;

#[cfg(unix)]
pub struct Directory(File);
#[cfg(not(unix))]
pub struct Directory;

#[cfg(unix)]
mod platform {
    use std::fs::File;
    use std::io::{self, ErrorKind};
    use std::os::unix::fs::MetadataExt;
    use std::path::{Component, Path};

    use rustix::fs::{AtFlags, Dir, Mode, OFlags, linkat, mkdirat, open, openat, unlinkat};
    use rustix::io::Errno;
    use uuid::Uuid;

    use crate::backups::directory::Directory;

    const FLAGS: OFlags = OFlags::RDONLY
        .union(OFlags::DIRECTORY)
        .union(OFlags::CLOEXEC)
        .union(OFlags::NOFOLLOW);

    impl Directory {
        pub fn open(path: &Path, create: bool) -> io::Result<Self> {
            let mut pieces = path.components().peekable();
            if pieces.next() != Some(Component::RootDir) || pieces.peek().is_none() {
                return Err(ErrorKind::InvalidInput.into());
            }
            let mut directory = File::from(open("/", FLAGS, Mode::empty())?);
            while let Some(piece) = pieces.next() {
                let Component::Normal(name) = piece else {
                    return Err(ErrorKind::InvalidInput.into());
                };
                if create && pieces.peek().is_none() {
                    match mkdirat(&directory, name, Mode::RWXU) {
                        Ok(()) => directory.sync_all()?,
                        Err(Errno::EXIST) => (),
                        Err(error) => return Err(error.into()),
                    }
                }
                directory = File::from(openat(&directory, name, FLAGS, Mode::empty())?);
            }
            let metadata = directory.metadata()?;
            if !private(&metadata) {
                return Err(ErrorKind::PermissionDenied.into());
            }
            directory.try_lock()?;
            Ok(Self(directory))
        }

        pub fn check_identity(&self, identity: (u64, u64)) -> io::Result<()> {
            if self.identity()? != identity {
                return Err(ErrorKind::PermissionDenied.into());
            }
            Ok(())
        }

        pub fn identity(&self) -> io::Result<(u64, u64)> {
            let metadata = self.0.metadata()?;
            Ok((metadata.dev(), metadata.ino()))
        }

        pub fn file_identity(file: &File) -> io::Result<(u64, u64)> {
            let metadata = file.metadata()?;
            Ok((metadata.dev(), metadata.ino()))
        }

        pub fn sync(&self) -> io::Result<()> {
            self.0.sync_all()
        }

        pub fn create_pending(&self, name: &str) -> io::Result<File> {
            let flags =
                OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::CLOEXEC | OFlags::NOFOLLOW;
            Ok(openat(&self.0, name, flags, Mode::RUSR | Mode::WUSR)?.into())
        }

        pub fn open_archive(&self, name: &str) -> io::Result<File> {
            let flags = OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW | OFlags::NONBLOCK;
            let file = File::from(openat(&self.0, name, flags, Mode::empty())?);
            let metadata = file.metadata()?;
            if !metadata.is_file() || !private(&metadata) {
                return Err(ErrorKind::PermissionDenied.into());
            }
            Ok(file)
        }

        pub fn remove(&self, name: &str) -> io::Result<()> {
            match unlinkat(&self.0, name, AtFlags::empty()) {
                Ok(()) | Err(Errno::NOENT) => Ok(()),
                Err(error) => Err(error.into()),
            }
        }

        pub fn publish(&self, pending: &str, name: &str, reopened: &File) -> io::Result<()> {
            let file = self.open_archive(pending)?.metadata()?;
            let verified = reopened.metadata()?;
            if file.dev() != verified.dev() || file.ino() != verified.ino() {
                return Err(ErrorKind::InvalidData.into());
            }
            // Both names are in the same directory. The final name is acquired without replacing it.
            linkat(&self.0, pending, &self.0, name, AtFlags::empty())?;
            self.0.sync_all()?;
            self.remove(pending)?;
            self.0.sync_all()
        }

        pub fn clean_and_count(&self) -> io::Result<usize> {
            let mut count = 0;
            let mut cleaned = false;
            for entry in Dir::read_from(&self.0)? {
                let entry = entry?;
                let Ok(name) = entry.file_name().to_str() else {
                    continue;
                };
                if name
                    .strip_prefix(".milestones-")
                    .and_then(|name| name.strip_suffix(".pending"))
                    .is_some_and(|id| Uuid::parse_str(id).is_ok())
                    && self.open_archive(name).is_ok()
                {
                    self.remove(name)?;
                    cleaned = true;
                } else if name.starts_with("milestones-")
                    && (name.ends_with(".zip") || name.ends_with(".zip.age"))
                {
                    count += 1;
                }
            }
            if cleaned {
                self.sync()?;
            }
            Ok(count)
        }
    }

    fn private(metadata: &std::fs::Metadata) -> bool {
        metadata.uid() == rustix::process::geteuid().as_raw() && metadata.mode() & 0o077 == 0
    }

    #[cfg(test)]
    mod tests {
        use std::io::{Read, Write};
        use std::os::unix::fs::symlink;

        use uuid::Uuid;

        use crate::backups::directory::Directory;

        #[test]
        fn refuses_symlinks_and_publishes_without_replacing_a_backup() {
            let parent = std::fs::canonicalize(std::env::temp_dir()).unwrap();
            let root = parent.join(format!("milestones-backup-{}", Uuid::now_v7()));
            let directory = Directory::open(&root, true).unwrap();
            let pending = format!(".milestones-{}.pending", Uuid::now_v7());
            let mut file = directory.create_pending(&pending).unwrap();
            file.write_all(b"first").unwrap();
            let verified = directory.open_archive(&pending).unwrap();
            let archive = "milestones-first.zip";
            directory.publish(&pending, archive, &verified).unwrap();

            let mut file = directory.create_pending(&pending).unwrap();
            file.write_all(b"second").unwrap();
            let verified = directory.open_archive(&pending).unwrap();
            assert!(directory.publish(&pending, archive, &verified).is_err());
            assert_eq!(directory.clean_and_count().unwrap(), 1);
            let mut kept = String::new();
            directory
                .open_archive(archive)
                .unwrap()
                .read_to_string(&mut kept)
                .unwrap();
            assert_eq!(kept, "first");
            symlink(root.join(archive), root.join("alias")).unwrap();
            assert!(directory.open_archive("alias").is_err());

            let alias = root.with_extension("alias");
            symlink(&root, &alias).unwrap();
            assert!(Directory::open(&alias, false).is_err());
            assert!(Directory::open(&alias.join("child"), true).is_err());
            std::fs::remove_file(alias).unwrap();
            std::fs::remove_dir_all(root).unwrap();
        }
    }
}

#[cfg(not(unix))]
impl Directory {
    pub fn open(_: &Path, _: bool) -> io::Result<Self> {
        Err(ErrorKind::Unsupported.into())
    }

    pub fn identity(&self) -> io::Result<(u64, u64)> {
        Err(ErrorKind::Unsupported.into())
    }

    pub fn check_identity(&self, _: (u64, u64)) -> io::Result<()> {
        Err(ErrorKind::Unsupported.into())
    }

    pub fn file_identity(_: &File) -> io::Result<(u64, u64)> {
        Err(ErrorKind::Unsupported.into())
    }

    pub fn sync(&self) -> io::Result<()> {
        Err(ErrorKind::Unsupported.into())
    }

    pub fn create_pending(&self, _: &str) -> io::Result<File> {
        Err(ErrorKind::Unsupported.into())
    }

    pub fn open_archive(&self, _: &str) -> io::Result<File> {
        Err(ErrorKind::Unsupported.into())
    }

    pub fn remove(&self, _: &str) -> io::Result<()> {
        Err(ErrorKind::Unsupported.into())
    }

    pub fn publish(&self, _: &str, _: &str, _: &File) -> io::Result<()> {
        Err(ErrorKind::Unsupported.into())
    }

    pub fn clean_and_count(&self) -> io::Result<usize> {
        Err(ErrorKind::Unsupported.into())
    }
}
