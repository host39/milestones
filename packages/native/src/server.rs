//! The HTTPS origin of the server the app is connected to, kept in the app's configuration folder.

use std::io::ErrorKind;
use std::path::Path;

use tauri::Url;

const FILE: &str = "server";
const MESSAGE: &str =
    "Set the server to an HTTPS origin with no path, query, fragment or credentials";

/// # Errors
///
/// When the address is not an HTTPS origin.
pub fn parse(value: &str) -> Result<Url, &'static str> {
    let url = Url::parse(value.trim()).map_err(|_| MESSAGE)?;
    if url.scheme() != "https"
        || url.host().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.path() != "/"
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(MESSAGE);
    }
    Ok(url)
}

/// # Errors
///
/// When the saved address cannot be read or is not an HTTPS origin.
pub fn read(directory: &Path) -> std::io::Result<Option<Url>> {
    match std::fs::read_to_string(directory.join(FILE)) {
        Ok(value) => parse(&value)
            .map(Some)
            .map_err(|message| std::io::Error::new(ErrorKind::InvalidData, message)),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

/// # Errors
///
/// When the configuration folder cannot be written.
pub fn save(directory: &Path, server: &Url) -> std::io::Result<()> {
    std::fs::create_dir_all(directory)?;
    std::fs::write(directory.join(FILE), server.as_str())
}

#[cfg(test)]
mod tests {
    use crate::server::{parse, read, save};

    #[test]
    fn reads_what_it_saved() {
        let directory = std::env::temp_dir().join(format!("milestones-{}", std::process::id()));
        let server = parse("https://example.com").expect("HTTPS origin");
        assert_eq!(read(&directory).expect("no server yet"), None);
        save(&directory, &server).expect("save");
        assert_eq!(read(&directory).expect("saved server"), Some(server));
        std::fs::remove_dir_all(&directory).expect("clean up");
    }

    #[test]
    fn accepts_an_https_origin_with_an_optional_port() {
        let url = parse("  https://example.com:8443\n").expect("HTTPS origin");
        assert_eq!(url.as_str(), "https://example.com:8443/");
    }

    #[test]
    fn rejects_cleartext_and_addresses_with_extra_components() {
        for value in [
            "http://example.com",
            "file:///tmp/example",
            "https://example.com:fixture@example.com",
            "https://example.com/api",
            "https://example.com/?private",
            "https://example.com/#private",
        ] {
            assert!(parse(value).is_err(), "accepted {value}");
        }
    }
}
