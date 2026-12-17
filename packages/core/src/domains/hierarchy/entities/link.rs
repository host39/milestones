use std::str::FromStr;

use url::Url;

use crate::{DomainError, DomainResult, Edit, Record};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LinkApp {
    Taskies,
    Habits,
    Milestones,
}

impl FromStr for LinkApp {
    type Err = DomainError;

    fn from_str(value: &str) -> DomainResult<Self> {
        match value {
            "taskies" => Ok(Self::Taskies),
            "habits" => Ok(Self::Habits),
            "milestones" => Ok(Self::Milestones),
            _ => Err(invalid("Choose Taskies, Habits or Milestones.")),
        }
    }
}

impl LinkApp {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Taskies => "taskies",
            Self::Habits => "habits",
            Self::Milestones => "milestones",
        }
    }
}

/// A reference identifies a record. It grants no access to the peer.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AppLink {
    app: LinkApp,
    server: String,
    id: String,
}

impl AppLink {
    pub fn new(app: LinkApp, server: String, id: String) -> DomainResult<Self> {
        if id.trim().is_empty() || id.chars().count() > 200 || id.chars().any(char::is_control) {
            return Err(invalid(
                "Use a nonblank record ID of up to 200 characters without controls.",
            ));
        }
        if !valid_server(&server) {
            return Err(invalid(
                "Use a canonical HTTPS server URL without credentials, query, fragment or trailing slash. HTTP is allowed for loopback development.",
            ));
        }
        Ok(Self { app, server, id })
    }

    pub fn app(&self) -> LinkApp {
        self.app
    }

    pub fn server(&self) -> &str {
        &self.server
    }

    pub fn id(&self) -> &str {
        &self.id
    }
}

// Keep identity byte-for-byte stable across devices, including a deployment path.
fn valid_server(server: &str) -> bool {
    if server.len() > 2048 || server.ends_with('/') {
        return false;
    }
    let Ok(url) = Url::parse(server) else {
        return false;
    };
    let local = matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"));
    (url.scheme() == "https" || (url.scheme() == "http" && local))
        && url.username().is_empty()
        && url.password().is_none()
        && url.query().is_none()
        && url.fragment().is_none()
        && url.as_str().trim_end_matches('/') == server
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct AppLinks(Vec<AppLink>);

#[derive(Clone, Debug)]
pub enum LinkChange {
    Add(AppLink),
    Remove(AppLink),
}

impl AppLinks {
    /// Even an already absent reference requires the current work revision.
    pub fn apply(
        mut self,
        record: Record,
        edit: Edit,
        change: LinkChange,
    ) -> DomainResult<(Record, Self)> {
        record.checked(edit, false)?;
        match change {
            LinkChange::Add(link) => self.insert(link)?,
            LinkChange::Remove(link) => {
                if !self.unlink(&link) {
                    return Ok((record, self));
                }
            }
        }
        Ok((record.checked(edit, true)?, self))
    }

    pub fn as_slice(&self) -> &[AppLink] {
        &self.0
    }

    pub fn insert(&mut self, link: AppLink) -> DomainResult<()> {
        if self.0.len() >= 32 {
            return Err(invalid("Use at most 32 app links."));
        }
        if self.0.contains(&link) {
            return Err(invalid("Each linked record may appear only once."));
        }
        self.0.push(link);
        Ok(())
    }

    /// Preserve unrelated references and their order. A replay is a no-op.
    pub fn unlink(&mut self, link: &AppLink) -> bool {
        let Some(index) = self.0.iter().position(|item| item == link) else {
            return false;
        };
        self.0.remove(index);
        true
    }
}

fn invalid(message: &'static str) -> DomainError {
    DomainError::validation(message).with_field("links")
}

#[cfg(test)]
mod tests {
    use super::*;

    const BASE: &str = "https://example.org/suite/taskies";

    fn link(server: &str, id: &str) -> DomainResult<AppLink> {
        AppLink::new(LinkApp::Taskies, server.to_owned(), id.to_owned())
    }

    #[test]
    fn preserves_exact_app_path_and_remote_identity() -> DomainResult<()> {
        for name in ["taskies", "habits", "milestones"] {
            let app = name.parse::<LinkApp>()?;
            let item = AppLink::new(app, BASE.into(), " ID/履歴 ".into())?;
            assert_eq!(item.app().as_str(), name);
            assert_eq!(item.server(), BASE);
            assert_eq!(item.id(), " ID/履歴 ");
        }
        for name in ["Taskies", "habits ", "", "other"] {
            assert!(name.parse::<LinkApp>().is_err());
        }
        Ok(())
    }

    #[test]
    fn accepts_only_canonical_peer_bases() {
        for server in [
            "https://example.org",
            "https://example.org:8443/base%20path",
            "http://localhost:3000",
            "http://127.0.0.1/api",
            "http://[::1]",
        ] {
            assert!(link(server, "a").is_ok(), "{server}");
        }
        for server in [
            "http://example.org",
            "http://localhost.example.org",
            "http://127.0.0.2",
            "https://user:private@example.org",
            "https://example.org?key=private",
            "https://example.org#private",
            "https://example.org/",
            "https://example.org/base/",
            "https://EXAMPLE.org",
            "https://example.org:443",
            "https://example.org/path/../base",
            "file:///path",
            "invalid",
        ] {
            let error = link(server, "a").unwrap_err();
            assert_eq!(error.code(), "VALIDATION_ERROR");
            assert!(!format!("{error:?}").contains("private"));
        }
        let longest = format!("{BASE}/{}", "a".repeat(2048 - BASE.len() - 1));
        assert!(link(&longest, "a").is_ok());
        assert!(link(&format!("{longest}b"), "a").is_err());
    }

    #[test]
    fn ids_count_characters_and_reject_controls() {
        assert!(link(BASE, &"履".repeat(200)).is_ok());
        assert!(link(BASE, &"履".repeat(201)).is_err());
        for id in ["", "  ", "\u{2003}", "a\nb", "a\0b", "a\u{85}"] {
            assert!(link(BASE, id).is_err());
        }
    }

    #[test]
    fn unlink_matches_only_the_exact_triple() -> DomainResult<()> {
        let mut links = AppLinks::default();
        let first = link(BASE, "a")?;
        let other = [
            link(BASE, "A")?,
            link("https://example.org/other", "a")?,
            AppLink::new(LinkApp::Habits, BASE.into(), "a".into())?,
        ];
        links.insert(first.clone())?;
        for item in &other {
            links.insert(item.clone())?;
        }
        assert!(links.insert(first.clone()).is_err());
        assert!(links.unlink(&first));
        assert!(!links.unlink(&first));
        assert_eq!(links.as_slice(), &other);
        Ok(())
    }

    #[test]
    fn refuses_overflow_without_discarding_existing_references() -> DomainResult<()> {
        let mut links = AppLinks::default();
        for n in 0..32 {
            links.insert(link(BASE, &n.to_string())?)?;
        }
        let before = links.clone();
        assert!(links.insert(link(BASE, "next")?).is_err());
        assert_eq!(links, before);
        assert!(links.unlink(&link(BASE, "0")?));
        links.insert(link(BASE, "next")?)?;
        assert_eq!(links.as_slice().len(), 32);
        Ok(())
    }
}
