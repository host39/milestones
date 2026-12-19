use serde_json::Value;
use uuid::Uuid;

use crate::domains::taskies::{Fields, PullPage, PullRecord};
use crate::{AppLink, AppLinks, LinkApp, LinkChange};

pub const MAX_PUSH: usize = 20;

#[derive(Debug)]
pub struct ReferencePush {
    pub kind: String,
    pub id: String,
    pub base: Option<i64>,
    pub data: Value,
}

impl ReferencePush {
    /// The wire form is a complete current snapshot with one added or removed
    /// Taskies reference. Other projections and local fields stay untouched.
    pub fn change(&self, current: &PullRecord) -> Option<LinkChange> {
        let Some(Fields::Task { links, .. }) = &current.fields else {
            return None;
        };
        let Value::Object(mut desired) = self.data.clone() else {
            return None;
        };
        let Value::Object(mut projected) = current.data()? else {
            return None;
        };
        let desired_links = desired.remove("links")?;
        projected.remove("links");
        desired.remove("updatedAt");
        projected.remove("updatedAt");
        if desired != projected {
            return None;
        }
        delta(links, parse_links(desired_links)?)
    }
}

fn parse_links(value: Value) -> Option<AppLinks> {
    let Value::Array(values) = value else {
        return None;
    };
    if values.len() > 32 {
        return None;
    }
    let mut links = AppLinks::default();
    for value in values {
        if value.as_object()?.len() != 3 {
            return None;
        }
        let app = value.get("app")?.as_str()?.parse().ok()?;
        let server = value.get("server")?.as_str()?.to_owned();
        let id = value.get("id")?.as_str()?.to_owned();
        links.insert(AppLink::new(app, server, id).ok()?).ok()?;
    }
    Some(links)
}

fn delta(current: &AppLinks, desired: AppLinks) -> Option<LinkChange> {
    let old = current.as_slice();
    let new = desired.as_slice();
    let added = new.iter().find(|link| !old.contains(link));
    let removed = old.iter().find(|link| !new.contains(link));
    match (added, removed) {
        (Some(link), None)
            if link.app() == LinkApp::Taskies && new.split_last() == Some((link, old)) =>
        {
            Some(LinkChange::Add(link.clone()))
        }
        (None, Some(link)) if link.app() == LinkApp::Taskies => {
            let mut current = current.clone();
            current.unlink(link);
            (current == desired).then(|| LinkChange::Remove(link.clone()))
        }
        _ => None,
    }
}

#[derive(Debug)]
pub struct Accepted {
    pub id: Uuid,
    pub sequence: i64,
}

#[derive(Debug)]
pub enum Rejected {
    Invalid { kind: String, id: String },
    Conflict(Box<PullRecord>),
}

#[derive(Debug)]
pub struct SyncPage {
    pub page: PullPage,
    pub accepted: Vec<Accepted>,
    pub rejected: Vec<Rejected>,
}
