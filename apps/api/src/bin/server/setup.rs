//! One-time Docker setup. Keep operator settings and secrets out of command output.

use std::collections::HashSet;
use std::fs::OpenOptions;
use std::io::{self, Read, Write};
#[cfg(unix)]
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::Path;

use rsauth::opaque::generate_setup;
use rsauth::ports::{RandomTokens, TokenIssuer};

pub fn generate(path: &Path) -> io::Result<()> {
    let mut options = OpenOptions::new();
    options.read(true).append(true).create(true);
    #[cfg(unix)]
    options
        .mode(0o600)
        .custom_flags(rustix::fs::OFlags::NOFOLLOW.bits() as i32);
    let mut file = options.open(path)?;
    file.lock()?;
    #[cfg(unix)]
    if file.metadata()?.permissions().mode() & 0o077 != 0 {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "set .env permissions to 0600",
        ));
    }

    let mut contents = String::new();
    file.read_to_string(&mut contents)?;
    let mut keys = HashSet::new();
    for entry in dotenvy::from_read_iter(contents.as_bytes()) {
        let (key, _) =
            entry.map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "invalid .env entry"))?;
        keys.insert(key);
    }

    let mut additions = Vec::new();
    for key in [
        "DB_PASSWORD",
        "POSTGRES_ADMIN_PASSWORD",
        "AUTH_ENCRYPTION_KEY",
        "AUTH_SETUP_TOKEN",
    ] {
        if !keys.contains(key) {
            writeln!(additions, "{key}={}", RandomTokens.issue().0.expose())?;
        }
    }
    if !keys.contains("AUTH_OPAQUE_SETUP") {
        writeln!(additions, "AUTH_OPAQUE_SETUP={}", generate_setup())?;
    }
    if additions.is_empty() {
        return Ok(());
    }
    if !contents.is_empty() && !contents.ends_with('\n') {
        writeln!(file)?;
    }
    file.write_all(&additions)?;
    file.sync_all()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use uuid::Uuid;

    #[test]
    fn setup_preserves_existing_values_and_is_repeatable() -> io::Result<()> {
        let directory = std::env::temp_dir().join(Uuid::now_v7().to_string());
        fs::create_dir(&directory)?;
        let path = directory.join(".env");
        generate(&path)?;
        #[cfg(unix)]
        assert_eq!(fs::metadata(&path)?.permissions().mode() & 0o777, 0o600);
        let full = fs::read_to_string(&path)?;
        assert_eq!(full.lines().count(), 5);
        assert!(full.contains("AUTH_OPAQUE_SETUP=opaque-v1:"));
        assert!(full.contains("AUTH_ENCRYPTION_KEY="));
        assert!(full.contains("AUTH_SETUP_TOKEN="));
        assert!(full.contains("DB_PASSWORD="));
        assert!(full.contains("POSTGRES_ADMIN_PASSWORD="));
        let existing = "WEB_ORIGIN=https://example.com\nDB_PASSWORD='my password'";
        fs::write(&path, existing)?;
        generate(&path)?;
        let partial = fs::read_to_string(&path)?;
        assert!(partial.starts_with(existing));
        assert_eq!(partial.matches("DB_PASSWORD=").count(), 1);
        assert_eq!(partial.lines().count(), 6);
        generate(&path)?;
        assert!(partial == fs::read_to_string(&path)?);
        fs::remove_dir_all(directory)
    }
}
