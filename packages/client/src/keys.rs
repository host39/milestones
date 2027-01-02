//! The keys of the account and of the people it shares with.

use std::collections::{HashMap, HashSet};

use milestones_contracts::SharedKindDto;

use rsauth::vault::{
    Access, Envelope, Familiarity, Identity, Keys, Memory, People, PublicKey, RetiredKey, Sharing,
    Trust, VaultError,
};
use uuid::Uuid;

use crate::fault::Fault;
use crate::random;
use crate::server::{Api, Server};

const RECORD: &str = "milestones/record/v1";
pub(crate) const VAULT: &str = "/api/auth/vault";
const SHARING: &str = "/api/auth/sharing";
pub(crate) const GROUPS: &str = "/api/auth/sharing/groups";

pub(crate) fn retain_earlier_ring(rings: &mut Vec<String>, sealed: &str) {
    const EARLIER_RING_BUDGET: usize = 2 * 1024 * 1024;
    let used: usize = rings.iter().map(String::len).sum();
    if used.saturating_add(sealed.len()) <= EARLIER_RING_BUDGET
        && !rings.iter().any(|ring| ring == sealed)
    {
        rings.push(sealed.to_owned());
    }
}

/// Someone's key as the server gives it out, for two people to compare.
#[derive(Clone, Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct KeyCheck {
    pub account: Uuid,
    /// The digits that the other person sees as their own.
    pub code: String,
    /// The digits of this account.
    pub own: String,
    /// `new`, `changed`, `accepted` or `verified`.
    pub standing: &'static str,
    /// The name being confirmed and what this account previously called this key.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) contact: Option<Box<ContactName>>,
}

#[derive(Clone, Debug, serde::Serialize)]
pub(crate) struct ContactName {
    pub name: String,
    pub saved: Option<String>,
}

impl KeyCheck {
    pub(crate) fn is_accepted(&self) -> bool {
        matches!(self.standing, "accepted" | "verified")
    }
}

/// What a device remembers between starts, so that the server cannot serve an older state of the
/// account. Nothing in it is secret.
#[derive(Clone, Debug, Default, Eq, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Seen {
    pub memory: Memory,
    pub sharing: Option<SeenSharing>,
    /// RSAuth seals the group keys and their read positions under the account key.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sealed_groups: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub account_history: Option<Uuid>,
    /// Sealed record evidence and its local feed boundary, stored with the group ring.
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub record_snapshots: HashMap<Uuid, SpaceSnapshot>,
    /// Earlier RSAuth rings retained for authenticated on-device copies after a restore.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub earlier_group_rings: Vec<String>,
    #[serde(default, skip_serializing_if = "HashSet::is_empty")]
    pub lost_copies: HashSet<Uuid>,
    /// Identifies the new cache after a vault restore. The earlier cache stays untouched.
    pub restored_at: Option<String>,
    /// The key that all records of the account are sealed with. The ones it replaced then open
    /// nothing any more.
    pub settled: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq, serde::Deserialize, serde::Serialize)]
pub struct SpaceSnapshot {
    pub(crate) history: Uuid,
    pub(crate) seq: i64,
    pub(crate) goal_id: Option<Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) owned_kind: Option<SharedKindDto>,
    pub(crate) sealed: String,
}

impl Seen {
    pub(crate) fn reviewed_restore(&mut self, memory: Memory, keys: &Keys) {
        let changed_key = self.memory.epoch() != memory.epoch()
            || self
                .sharing
                .as_ref()
                .is_some_and(|seen| seen.kid != keys.kid().to_string());
        if changed_key {
            // A different vault key cannot open the previously kept cache.
            self.restored_at = Some(milestones_core::clock::identifier().to_string());
            self.sealed_groups = None;
            self.account_history = None;
            self.record_snapshots.clear();
            self.earlier_group_rings.clear();
            self.lost_copies.clear();
        } else if let Some(sealed) = self.sealed_groups.take()
            && !self.record_snapshots.is_empty()
        {
            retain_earlier_ring(&mut self.earlier_group_rings, &sealed);
        }
        self.memory = memory;
        self.sharing = None;
    }

    /// Called only after RSAuth has accepted the current header and key.
    pub(crate) fn checked_vault(&mut self, memory: Memory, keys: &Keys) {
        // A server-open account can return to an older key without a prompt. That
        // key cannot open the later copy. Keep same-key forks available for export.
        if self.memory.access() == Some(Access::Server)
            && memory.access() == Some(Access::Server)
            && memory.epoch() < self.memory.epoch()
            && self
                .sharing
                .as_ref()
                .is_some_and(|seen| seen.kid != keys.kid().to_string())
        {
            self.restored_at = Some(milestones_core::clock::identifier().to_string());
            self.sealed_groups = None;
            self.account_history = None;
            self.record_snapshots.clear();
            self.earlier_group_rings.clear();
            self.lost_copies.clear();
        }
        self.memory = memory;
    }
}

/// The highest revision of the sharing state, and the vault key it was sealed with.
#[derive(Clone, Debug, Eq, PartialEq, serde::Deserialize, serde::Serialize)]
pub struct SeenSharing {
    kid: String,
    revision: i64,
}

/// The current key of the vault and the ones it replaced.
pub(crate) struct Ring {
    pub current: Keys,
    past: HashMap<String, Keys>,
    /// The first key of this vault. Replacing the key keeps it. Starting over does not.
    origin: String,
}

impl Ring {
    pub fn new(current: Keys, retired: &[RetiredKey]) -> Result<Self, VaultError> {
        let mut past: HashMap<String, Keys> = HashMap::new();
        let mut next = current.clone();
        // Every step goes back by one key.
        for _ in retired {
            let kid = next.kid().to_string();
            let Some(end) = retired
                .iter()
                .find(|end| end.next_kid.as_deref() == Some(kid.as_str()))
            else {
                break;
            };
            let keys = next.open_retired(end)?;
            past.insert(end.kid.clone(), keys.clone());
            next = keys;
        }
        Ok(Self {
            current,
            past,
            origin: next.kid().to_string(),
        })
    }

    /// Makes `keys` current. The key before it still opens the records it sealed.
    pub fn replace(&mut self, keys: Keys) {
        let old = std::mem::replace(&mut self.current, keys);
        self.past.insert(old.kid().to_string(), old);
    }

    /// Everything is sealed with the current key. Whoever has a replaced one, such as the finder of
    /// a lost device, cannot make records that this device believes.
    pub fn retire(&mut self) {
        self.past.clear();
    }

    pub fn origin(&self) -> &str {
        &self.origin
    }

    pub fn key(&self, kid: &str) -> Result<&Keys, VaultError> {
        if self.current.kid().to_string() == kid {
            return Ok(&self.current);
        }
        self.past.get(kid).ok_or(VaultError::OtherKey)
    }

    pub(crate) fn cached_groups(
        &self,
        account: Uuid,
        sealed: Option<&str>,
    ) -> rsauth::vault::KeyRing {
        sealed
            .and_then(|sealed| self.checked_groups(account, sealed).ok())
            .unwrap_or_default()
    }

    pub(crate) fn checked_groups(
        &self,
        account: Uuid,
        sealed: &str,
    ) -> Result<rsauth::vault::KeyRing, VaultError> {
        let account = account.to_string();
        for key in std::iter::once(&self.current).chain(self.past.values()) {
            match rsauth::vault::KeyRing::unseal(key, &account, sealed) {
                Err(VaultError::OtherKey) => {}
                result => return result,
            }
        }
        Err(VaultError::OtherKey)
    }
}

/// The sharing key of the account and whom it trusts, as the server has them.
pub(crate) struct Circle {
    pub identity: Identity,
    pub trust: Trust,
    saved: Trust,
    revision: i64,
}

#[derive(serde::Deserialize)]
struct Revision {
    revision: i64,
}

impl Circle {
    #[cfg(test)]
    pub(crate) fn new(account: &str) -> Result<Self, VaultError> {
        Ok(Self {
            identity: Identity::generate(&mut random, account)?,
            trust: Trust::new(),
            saved: Trust::new(),
            revision: 0,
        })
    }

    pub async fn open<S: Server>(
        api: &Api<'_, S>,
        ring: &Ring,
        account: Uuid,
        seen: Option<&SeenSharing>,
        access: Access,
    ) -> Result<Self, Fault> {
        let name = account.to_string();
        let seen = seen.filter(|seen| access == Access::EndToEnd || ring.key(&seen.kid).is_ok());
        // The vault and its first sharing state are created together.
        let stored: Sharing = api.get(SHARING).await?;
        let revision = seen.map_or(0, |seen| seen.revision);
        let (identity, mut trust) = stored.open(&ring.current, &name, revision, access)?;
        if access == Access::EndToEnd {
            trust.stop_on_change(true);
        }
        Ok(Self {
            identity,
            saved: trust.clone(),
            trust,
            revision: stored.revision,
        })
    }

    pub fn vault_state(&self) -> rsauth::vault::State<'_> {
        rsauth::vault::State {
            identity: &self.identity,
            trust: &self.trust,
            revision: self.revision,
        }
    }

    pub fn renewed(&self, identity: Identity, trust: Trust) -> Self {
        Self {
            identity,
            saved: trust.clone(),
            trust,
            revision: self.revision + 1,
        }
    }

    async fn store<S: Server>(&mut self, api: &Api<'_, S>, ring: &Ring) -> Result<(), Fault> {
        let body = self
            .identity
            .save(&mut random, &ring.current, &self.trust, self.revision)?;
        let reply = api.send("PUT", SHARING, &body).await?;
        let body: serde_json::Value = serde_json::from_slice(&reply.body)?;
        let Revision { revision } = serde_json::from_value(body["data"].clone())?;
        self.revision = revision;
        self.saved = self.trust.clone();
        Ok(())
    }

    pub fn seen(&self, ring: &Ring) -> SeenSharing {
        SeenSharing {
            kid: ring.current.kid().to_string(),
            revision: self.revision,
        }
    }

    /// After a conflict, [`Circle::open`] again and repeat what changed the trust.
    pub async fn save<S: Server>(&mut self, api: &Api<'_, S>, ring: &Ring) -> Result<(), Fault> {
        if !self.trust.worth_saving(&self.saved) {
            return Ok(());
        }
        self.store(api, ring).await
    }

    pub async fn check<S: Server>(
        &self,
        api: &Api<'_, S>,
        account: Uuid,
    ) -> Result<Option<(PublicKey, KeyCheck)>, Fault> {
        let name = account.to_string();
        let Some(Some(key)) = people(api, std::slice::from_ref(&name))
            .await?
            .remove(&name)
        else {
            return Ok(None);
        };
        let check = KeyCheck {
            account,
            contact: None,
            code: key.code(&name)?,
            own: self.identity.public().code(self.identity.account())?,
            standing: match self.trust.familiarity(&name, &key)? {
                Familiarity::New => "new",
                Familiarity::Changed => "changed",
                Familiarity::Accepted => "accepted",
                Familiarity::Verified => "verified",
            },
        };
        Ok(Some((key, check)))
    }

    pub fn committed(&mut self, revision: i64) {
        self.saved = self.trust.clone();
        self.revision = revision;
    }
}

pub(crate) async fn people<S: Server>(
    api: &Api<'_, S>,
    accounts: &[String],
) -> Result<People, Fault> {
    #[derive(serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Person {
        account: String,
        public_key: PublicKey,
    }
    let mut found = People::new();
    for page in accounts.chunks(100) {
        let reply = api
            .send(
                "POST",
                format!("{SHARING}/people"),
                &serde_json::json!({"accounts": page}),
            )
            .await?;
        let rows: milestones_contracts::ListResponse<Person> = serde_json::from_slice(&reply.body)?;
        found.extend(page.iter().map(|account| (account.clone(), None)));
        for person in rows.items {
            if !page.contains(&person.account)
                || found
                    .insert(person.account, Some(person.public_key))
                    .flatten()
                    .is_some()
            {
                return Err(VaultError::Seal.into());
            }
        }
    }
    Ok(found)
}

/// The space and the version are part of the ID, so a record does not open as another copy.
fn record_id(space: Uuid, id: Uuid, version: i64) -> String {
    format!("{space}/{id}/{version}")
}

pub(crate) fn seal(
    keys: &Keys,
    space: Uuid,
    kind: &str,
    id: Uuid,
    version: i64,
    content: &str,
) -> Result<Envelope, VaultError> {
    let id = record_id(space, id, version);
    keys.seal_json(&mut random, RECORD, kind, &id, content)
}

pub(crate) fn open(
    keys: &Keys,
    space: Uuid,
    kind: &str,
    id: Uuid,
    version: i64,
    envelope: &Envelope,
) -> Result<String, VaultError> {
    let id = record_id(space, id, version);
    let content = keys.open_json(RECORD, kind, &id, envelope)?;
    Ok(content.to_string())
}
