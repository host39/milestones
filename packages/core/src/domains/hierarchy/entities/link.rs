use serde::{Deserialize, Serialize};
use std::str::FromStr;

use url::Url;

use crate::{DomainError, DomainResult, Edit, Record};

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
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
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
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

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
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
mod tests;
