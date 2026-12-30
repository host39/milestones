//! An account always has sealed records. The vault controls who can open them.

use std::collections::BTreeMap;

use rsauth::vault::{
    Access, Caller, Current, DeviceKey, GroupPage, GroupState, Header, Identity, KeyRing, Keys,
    Memory, RetiredKey, Slot, Standing, Trust, VaultError, standing,
};
use serde::Deserialize;
use serde_json::json;
use uuid::Uuid;

use crate::engine::{Engine, require_recovery};
use crate::fault::Fault;
use crate::keys::{GROUPS, VAULT};
use crate::random;
use crate::server::{Api, Server};
use crate::state::State;

const ATTEMPTS: usize = 3;

#[derive(Deserialize)]
struct Next {
    epoch: i64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ServerPublic {
    public_key: String,
}

#[derive(Deserialize)]
struct HandOver {
    kid: String,
    sealed: String,
}

pub(crate) async fn server_public<S: Server>(api: &Api<'_, S>) -> Result<String, Fault> {
    let answer: ServerPublic = api.get(format!("{VAULT}/server")).await?;
    Ok(answer.public_key)
}

pub(crate) async fn read<S: Server>(
    api: &Api<'_, S>,
) -> Result<(Option<Header>, Vec<RetiredKey>), Fault> {
    let header = match api.get(VAULT).await {
        Ok(header) => Some(header),
        Err(fault) if fault.code() == "VAULT_MISSING" => None,
        Err(fault) => return Err(fault),
    };
    let mut retired = Vec::new();
    let mut after = None;
    loop {
        let path = match after {
            Some(epoch) => format!("{VAULT}/retired?after={epoch}"),
            None => format!("{VAULT}/retired"),
        };
        let page: Vec<RetiredKey> = api.list(path).await?;
        if page.windows(2).any(|pair| pair[0].epoch >= pair[1].epoch)
            || after.is_some_and(|epoch| page.first().is_some_and(|key| key.epoch <= epoch))
        {
            return Err(VaultError::Seal.into());
        }
        let done = page.len() < rsauth::RETIRED_KEYS_PAGE as usize;
        after = page.last().map(|key| key.epoch);
        retired.extend(page);
        if done {
            return Ok((header, retired));
        }
    }
}

/// Reads a complete sharing round, keeping unsuccessful individual reads queued in the key ring.
pub(crate) async fn read_group_round<S: Server>(
    api: &Api<'_, S>,
    caller: Caller<'_>,
    revision: i64,
    ring: &mut KeyRing,
    trust: &mut Trust,
) -> Result<BTreeMap<String, Fault>, Fault> {
    // A failed page or fatal retry must leave the caller able to repeat this round.
    let mut next = ring.clone();
    let mut checked_trust = trust.clone();
    let mut round = next.begin(caller.access, &checked_trust);
    loop {
        let page: GroupPage = api.get(format!("{GROUPS}?{}", round.query())).await?;
        if caller.access == Access::EndToEnd && !page.more && page.position < trust.position() {
            return Err(VaultError::Restored.into());
        }
        if !round.add(caller.keys, page)? {
            break;
        }
    }
    if round.revision() != revision {
        return Err(Fault::rule(
            "Sharing changed while reading your groups. Try again.",
            "SHARING_CONFLICT",
        ));
    }

    let waiting = next.apply(caller, &mut checked_trust, round)?;
    let mut problems = BTreeMap::new();
    let mut answers = Vec::new();
    for (id, from) in waiting {
        match read_group(api, &id, from).await {
            Ok(group) => answers.push((id, group)),
            Err(fault) if fault.is_temporary_read() => {
                problems.insert(id, fault);
            }
            Err(fault) => return Err(fault),
        }
    }
    if !answers.is_empty() {
        problems.extend(
            next.retry(caller, &mut checked_trust, answers)?
                .into_iter()
                .map(|(id, fault)| (id, fault.into())),
        );
    }
    *ring = next;
    *trust = checked_trust;
    Ok(problems)
}

async fn read_group<S: Server>(
    api: &Api<'_, S>,
    id: &str,
    mut from: i64,
) -> Result<Option<GroupState>, Fault> {
    let mut whole: Option<GroupState> = None;
    let mut past = None;
    loop {
        let mut path = format!("{GROUPS}/{id}?from={from}");
        if let Some(past) = past {
            path.push_str(&format!("&past={past}"));
        }
        let Some(page) = api.find::<GroupState>(path).await? else {
            return Ok(None);
        };
        if page.id != id {
            return Err(VaultError::Seal.into());
        }
        let rest = page.rest;
        match &mut whole {
            Some(group) => group.extend(page),
            None => whole = Some(page),
        }
        let Some(rest) = rest else {
            return Ok(whole);
        };
        if rest.from < from
            || rest.past < past.unwrap_or(0)
            || (rest.from == from && rest.past == past.unwrap_or(0))
        {
            return Err(VaultError::Seal.into());
        }
        from = rest.from;
        past = Some(rest.past);
    }
}

pub(crate) fn locked() -> Fault {
    Fault::rule("Your data is locked.", "ENCRYPTION_LOCKED")
}

pub(crate) fn ready(
    keys: &Keys,
    memory: &Memory,
    header: Option<&Header>,
    retired: &[RetiredKey],
) -> Result<Memory, Fault> {
    match standing(Some(keys), memory, header, retired)? {
        Standing::Ready(memory) => Ok(memory),
        Standing::Locked | Standing::AskServer => Err(locked()),
        Standing::Create => Err(VaultError::Unproven.into()),
    }
}

pub(crate) fn review_private_header(
    keys: &Keys,
    memory: &Memory,
    reviewed: &Header,
    live: Option<&Header>,
) -> Result<Memory, Fault> {
    if memory.access() != Some(Access::EndToEnd)
        || reviewed.access() != Access::EndToEnd
        || reviewed.epoch > memory.epoch()
        || live != Some(reviewed)
    {
        return Err(VaultError::Rollback.into());
    }
    // Only the explicit review operation may replace the device's remembered vault.
    ready(keys, &Memory::new(), live, &[])
}

pub(crate) async fn connect<S: Server>(
    api: &Api<'_, S>,
    account: Uuid,
    mut keys: Option<Keys>,
    memory: &Memory,
) -> Result<(Keys, Memory, Vec<RetiredKey>), Fault> {
    let account = account.to_string();
    for _ in 0..ATTEMPTS {
        let (header, retired) = read(api).await?;
        match standing(keys.as_ref(), memory, header.as_ref(), &retired)? {
            Standing::Ready(next) => {
                return Ok((keys.ok_or_else(locked)?, next, retired));
            }
            Standing::Locked => return Err(locked()),
            Standing::Create => {
                let key = keys.get_or_insert_with(|| Keys::generate(&mut random));
                let identity = Identity::generate(&mut random, &account)?;
                let server = server_public(api).await?;
                let Next { epoch } = api.get(format!("{VAULT}/next")).await?;
                let minimum = memory.epoch().checked_add(1).ok_or(VaultError::Rollback)?;
                let request = key.create(
                    &mut random,
                    &identity,
                    Vec::new(),
                    Some(&server),
                    epoch.max(minimum),
                )?;
                match api.send("POST", VAULT, &request).await {
                    Err(fault) if fault.code() == "VAULT_EXISTS" => continue,
                    result => result?,
                };
            }
            Standing::AskServer => {
                let header = header.ok_or_else(locked)?;
                let device = DeviceKey::generate(&mut random);
                let reply = match api
                    .send(
                        "POST",
                        format!("{VAULT}/open"),
                        &json!({ "deviceKey": device.public() }),
                    )
                    .await
                {
                    Err(fault) if fault.code() == "VAULT_CLOSED" => continue,
                    result => result?,
                };
                let answer: serde_json::Value = serde_json::from_slice(&reply.body)?;
                let opened: HandOver = serde_json::from_value(answer["data"].clone())?;
                if opened.kid != header.kid {
                    continue;
                }
                keys = Some(device.open(memory, &header, &account, &opened.sealed)?);
            }
        }
    }
    Err(Fault::rule(
        "Your vault changed while it was opening. Try again.",
        "VAULT_CONFLICT",
    ))
}

impl<S: Server> Engine<S> {
    /// Whether this device still needs to finish renewing owned data or shared spaces.
    pub async fn key_renewal_pending(&self) -> bool {
        self.lock().await.renewal_pending()
    }

    /// Allows the server to open current records. Everything keeps the same data key.
    pub async fn open_to_server(&self) -> Result<Header, Fault> {
        let mut state = self.lock().await;
        let header = self.read_vault(&mut state).await?;
        if header.access() == Access::Server {
            return Ok(header);
        }
        let api = self.api();
        let server = server_public(&api).await?;
        let keys = &state.ring.current;
        let (request, next) = keys
            .change(&header, state.memory.seen())
            .open_to_server(&mut random, &server, &self.account().to_string())?
            .finish()?;
        api.send("PATCH", VAULT, &request).await?;
        let memory = ready(keys, &state.memory, Some(&next), &[])?;
        state.remember(&api, memory).await?;
        self.read_vault(&mut state).await
    }

    /// Deletes the data and vault under the confirmed key id. Callers must also clear their
    /// held key and memory after the person confirms the start-over on this device.
    pub async fn start_over(server: &S, kid: &str) -> Result<(), Fault> {
        Api(server)
            .send(
                "POST",
                format!("{VAULT}/start-over"),
                &json!({ "kid": kid }),
            )
            .await?;
        Ok(())
    }

    /// Repairs a lost server key from a device that can still open the account.
    pub async fn restore_server_key(&self) -> Result<(), Fault> {
        let mut state = self.lock().await;
        let header = self.read_vault(&mut state).await?;
        let api = self.api();
        let server = server_public(&api).await?;
        let request = state.ring.current.repair(
            &mut random,
            &header,
            &server,
            &self.account().to_string(),
        )?;
        api.send("PUT", format!("{VAULT}/server"), &request).await?;
        Ok(())
    }

    /// Rotates both account keys to take access away from the server.
    pub async fn only_my_devices(&self, keys: Keys, slots: Vec<Slot>) -> Result<(), Fault> {
        require_recovery(&slots.iter().map(|slot| slot.kind).collect::<Vec<_>>())?;
        let mut state = self.lock().await;
        let header = self.prepare_rotation(&mut state).await?;
        if header.access() != Access::Server {
            return Err(VaultError::EndToEnd.into());
        }
        let closing = keys.enable_end_to_end(
            &mut random,
            current(&state, &header),
            slots,
            state.circle.vault_state(),
            &state.groups,
        )?;
        let sealed_groups = closing
            .ring
            .seal(&mut random, &keys, &self.account().to_string())?;
        let circle = state.circle.renewed(closing.identity, closing.trust);
        self.api()
            .send("POST", format!("{VAULT}/rotate"), &closing.rotation)
            .await?;
        let memory = ready(&keys, &state.memory, Some(&closing.header), &[])?;
        state.ring.replace(keys);
        state.circle = circle;
        state.groups = closing.ring;
        state.sealed_groups = Some(sealed_groups);
        state.remember(&self.api(), memory).await?;
        self.finish_rotation(&mut state).await;
        Ok(())
    }

    /// Replaces the vault and sharing keys without changing who can open the account.
    pub async fn replace_key(&self, keys: Keys, slots: Vec<Slot>) -> Result<(), Fault> {
        let mut state = self.lock().await;
        let header = self.prepare_rotation(&mut state).await?;
        let server = match header.access() {
            Access::Server => Some(server_public(&self.api()).await?),
            Access::EndToEnd => {
                require_recovery(&slots.iter().map(|slot| slot.kind).collect::<Vec<_>>())?;
                None
            }
        };
        let mut trust = state.circle.trust.clone();
        let identity = trust.replace(&mut random, &state.circle.identity)?;
        let circle = state.circle.renewed(identity, trust);
        let mut sharing = circle.vault_state();
        sharing.revision = state.circle.vault_state().revision;
        let (request, _) = keys.rotate(
            &mut random,
            current(&state, &header),
            slots,
            sharing,
            &state.groups,
            server.as_deref(),
        )?;
        let sealed_groups = state
            .groups
            .seal(&mut random, &keys, &self.account().to_string())?;
        self.api()
            .send("POST", format!("{VAULT}/rotate"), &request)
            .await?;
        state.ring.replace(keys);
        state.circle = circle;
        state.sealed_groups = Some(sealed_groups);
        self.finish_rotation(&mut state).await;
        Ok(())
    }

    async fn prepare_rotation(&self, state: &mut State) -> Result<Header, Fault> {
        self.update(state).await?;
        state.require_recovered()?;
        if !state.shut.is_empty()
            || !state.closed.is_empty()
            || !state
                .groups
                .chores(state.caller(), &state.circle.trust)?
                .is_empty()
        {
            return Err(Fault::rule(
                "Finish updating sharing before replacing your key.",
                "SHARING_UNAVAILABLE",
            ));
        }
        self.read_vault(state).await
    }

    async fn finish_rotation(&self, state: &mut State) {
        state.settled = None;
        state.behind = true;
        state.stale = true;
        let result = async {
            self.update(state).await?;
            state.reseal(&self.api(), &self.store).await?;
            self.api().0.remember(&state.seen()).await
        }
        .await;
        if let Err(fault) = result {
            // The new vault already exists. Return its key to the caller and retry later.
            tracing::warn!(code = fault.code(), "client.key.renewal_pending");
            state.note_unfinished();
        }
    }
}

fn current<'a>(state: &'a State, header: &'a Header) -> Current<'a> {
    Current {
        keys: &state.ring.current,
        header,
        seen: state.memory.seen(),
    }
}

#[cfg(test)]
mod tests;
