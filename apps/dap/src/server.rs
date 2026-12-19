//! The operator's local HTTPS origin for the installed Linux client.

use std::io::ErrorKind;
use std::path::Path;

use tauri::Url;

const MESSAGE: &str =
    "Set the desktop server to an HTTPS origin with no path, query, fragment or credentials";

fn parse(value: &str) -> Result<Url, &'static str> {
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

pub fn read(directory: &Path) -> std::io::Result<Option<Url>> {
    match std::fs::read_to_string(directory.join("server")) {
        Ok(value) => parse(&value)
            .map(Some)
            .map_err(|message| std::io::Error::new(ErrorKind::InvalidData, message)),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

#[cfg(test)]
mod tests {
    use crate::server::parse;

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
