//! Create the ignored developer/CI environment exactly once, without sending secrets to stdout.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
#[cfg(unix)]
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

use rsauth::opaque::generate_setup;
use rsauth::ports::{RandomTokens, TokenIssuer};
use uuid::Uuid;

fn main() -> io::Result<()> {
    initialize(Path::new(env!("CARGO_MANIFEST_DIR")), write_env)
}

fn write_env(file: &mut File) -> io::Result<()> {
    file.write_all(include_bytes!("../.env.sample"))?;
    writeln!(
        file,
        "\nAUTH_ENCRYPTION_KEY={}",
        RandomTokens.issue().0.expose()
    )?;
    writeln!(file, "AUTH_OPAQUE_SETUP={}", generate_setup())?;
    writeln!(file, "AUTH_SETUP_TOKEN={}", RandomTokens.issue().0.expose())
}

fn initialize(directory: &Path, write: impl FnOnce(&mut File) -> io::Result<()>) -> io::Result<()> {
    let target = directory.join(".env.local");
    let exists = || target.symlink_metadata().is_ok_and(|entry| entry.is_file());
    if exists() {
        return Ok(());
    }

    // Both Git and Docker ignore .env*.local, even if the process is interrupted.
    let temporary = directory.join(format!(".env.{}.local", Uuid::new_v4()));
    let mut options = OpenOptions::new();
    options.create_new(true).write(true);
    #[cfg(unix)]
    options.mode(0o600);
    let mut file = options.open(&temporary)?;
    let result = write(&mut file).and_then(|_| file.sync_all());
    drop(file);

    // A hard link publishes the complete file without overwriting a concurrent winner.
    let result = result.and_then(|_| match fs::hard_link(&temporary, &target) {
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists && exists() => Ok(()),
        result => result,
    });
    result.and(fs::remove_file(temporary))
}

#[cfg(test)]
mod tests {
    use std::thread;

    use super::*;

    fn in_directory(test: impl FnOnce(&Path) -> io::Result<()>) -> io::Result<()> {
        let directory = std::env::temp_dir().join(Uuid::new_v4().to_string());
        fs::create_dir(&directory)?;
        let result = test(&directory);
        result.and(fs::remove_dir_all(directory))
    }

    #[test]
    fn preserves_existing_file() -> io::Result<()> {
        in_directory(|directory| {
            let target = directory.join(".env.local");
            fs::write(&target, "custom settings")?;
            initialize(directory, |_| panic!("must skip existing files"))?;
            assert_eq!(fs::read_to_string(target)?, "custom settings");
            Ok(())
        })
    }

    #[test]
    fn cleans_up_failed_write() -> io::Result<()> {
        in_directory(|directory| {
            let error = initialize(directory, |file| {
                file.write_all(b"incomplete")?;
                Err(io::Error::other("write failed"))
            })
            .expect_err("initialization should fail");
            assert_eq!(error.kind(), io::ErrorKind::Other);
            assert_eq!(fs::read_dir(directory)?.count(), 0);
            Ok(())
        })
    }

    #[test]
    fn publishes_one_complete_file() -> io::Result<()> {
        in_directory(|directory| {
            let target = directory.join(".env.local");
            initialize(directory, |file| {
                file.write_all(b"incomplete")?;
                assert!(!target.exists());
                thread::scope(|scope| {
                    scope
                        .spawn(|| initialize(directory, |other| other.write_all(b"winner")))
                        .join()
                        .expect("concurrent initializer")
                })?;
                file.write_all(b" complete")
            })?;
            assert_eq!(fs::read_to_string(&target)?, "winner");
            assert_eq!(fs::read_dir(directory)?.count(), 1);
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                assert_eq!(target.metadata()?.permissions().mode() & 0o777, 0o600);
            }
            Ok(())
        })
    }
}
