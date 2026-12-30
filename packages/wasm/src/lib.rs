//! The engine of an encrypted account (`packages/client`) for the web app.
//!
//! `packages/wasm/ts/index.ts` is its typed wrapper. It runs in a worker, and structured values
//! cross as JSON.

mod host;

use std::collections::BTreeSet;

use js_sys::{Array, Error, Uint8Array};
use milestones_client::{
    BackupChoice, Call, Download, Engine, Fault, Me, Seen, Unlock, Way, check_backup_size,
    vault_code,
};
use rsauth::vault::prf::{Setup, Target, request_options};
use rsauth::vault::{Header, Keys, Memory, RecoveryKey, Slot, VaultError, encoding, new_prf_salt};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use uuid::Uuid;
use wasm_bindgen::prelude::{JsValue, wasm_bindgen};

use crate::host::{Host, answer, body, payload};

pub(crate) fn random(bytes: &mut [u8]) {
    // Without a generator nothing can be encrypted at all.
    getrandom::fill(bytes).expect("the browser has a secure random generator");
}

fn downloaded(file: Download) -> Array {
    Array::of3(
        &file.file_name.into(),
        &file.media_type.into(),
        &Uint8Array::from(&file.bytes[..]).into(),
    )
}

fn thrown(code: &str, message: &str) -> JsValue {
    let error = Error::new(message);
    error.set_name(code);
    error.into()
}

fn refused(error: VaultError) -> JsValue {
    thrown(vault_code(&error), &error.to_string())
}

async fn failed(fault: Fault) -> JsValue {
    let (code, message) = fault.explain().await;
    thrown(&code, &message)
}

fn read<T: DeserializeOwned>(text: &str) -> Result<T, JsValue> {
    // The error can quote a secret, so it is not passed on.
    serde_json::from_str(text).map_err(|_| thrown("INVALID", "The value is invalid."))
}

fn write(value: &impl Serialize) -> Result<String, JsValue> {
    serde_json::to_string(value).map_err(|error| thrown("INVALID", &error.to_string()))
}

/// Browser settings also need RSAuth's read-only slot hints.
#[derive(Serialize)]
struct VaultForBrowser<'a> {
    scheme: &'a str,
    kid: &'a str,
    epoch: i64,
    verifier: &'a str,
    seal: &'a str,
    slots: Vec<SlotForBrowser<'a>>,
}

#[derive(Serialize)]
struct SlotForBrowser<'a> {
    #[serde(flatten)]
    slot: &'a Slot,
    #[serde(skip_serializing_if = "Option::is_none")]
    stale: Option<bool>,
}

impl<'a> From<&'a Header> for VaultForBrowser<'a> {
    fn from(header: &'a Header) -> Self {
        Self {
            scheme: &header.scheme,
            kid: &header.kid,
            epoch: header.epoch,
            verifier: &header.verifier,
            seal: &header.seal,
            slots: header
                .slots
                .iter()
                .map(|slot| SlotForBrowser {
                    slot,
                    stale: slot.stale.then_some(true),
                })
                .collect(),
        }
    }
}

fn slots(keys: &Keys, ways: &str) -> Result<Vec<Slot>, JsValue> {
    let ways: Vec<Way> = read(ways)?;
    let slots = ways.iter().map(|way| way.slot(keys, None));
    slots.collect::<Result<_, _>>().map_err(refused)
}

/// Checks the size of a backup before the worker buffers it.
#[wasm_bindgen(js_name = checkBackupSize)]
pub async fn check_backup_file_size(size: u64) -> Result<(), JsValue> {
    done(check_backup_size(size)).await
}

/// Location of the nonsecret vault memory, normalized by RSAuth.
#[wasm_bindgen(js_name = memoryPlace)]
pub fn memory_place(server: &str, username: &str) -> String {
    Memory::place(server, username)
}

/// A new recovery key, to show once.
#[wasm_bindgen(js_name = newRecoveryKey)]
pub fn new_recovery_key() -> String {
    RecoveryKey::generate(&mut random).format().to_string()
}

/// The WebAuthn options that unlock with any security key of the vault.
#[wasm_bindgen(js_name = unlockOptions)]
pub fn unlock_options(header: &str, rp_id: &str) -> Result<String, JsValue> {
    let header: Header = read(header)?;
    let targets = Target::slots(rp_id, &header.slots).map_err(refused)?;
    write(&request_options(&mut random, rp_id, &targets).map_err(refused)?)
}

/// The WebAuthn options that make a security key, and the `salt` for its slot.
#[wasm_bindgen(js_name = createOptions)]
pub fn create_options(header: &str, rp_id: &str, account: &str) -> Result<String, JsValue> {
    let header: Header = read(header)?;
    let account: Me = read(account)?;
    let salt = new_prf_salt(&mut random);
    let options = Setup::new(
        rp_id,
        "Milestones",
        account.id.to_string(),
        account.username,
    )
    .display(account.name)
    .exclude(&header.slots)
    .options(&mut random, &salt)
    .map_err(refused)?;
    write(&serde_json::json!({ "options": options, "salt": encoding::encode(&salt) }))
}

/// The WebAuthn options that use a new security key once more.
#[wasm_bindgen(js_name = confirmOptions)]
pub fn confirm_options(rp_id: &str, credential: &str, salt: &str) -> Result<String, JsValue> {
    let decode = |text, field| encoding::decode(text, field).map_err(refused);
    let target = Target::new(&decode(credential, "id")?, &decode(salt, "salt")?);
    let targets = [target.map_err(refused)?];
    write(&request_options(&mut random, rp_id, &targets).map_err(refused)?)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Choice {
    project_ids: Option<BTreeSet<Uuid>>,
    include_attachments: bool,
}

/// An unlocked account.
#[wasm_bindgen]
pub struct Device {
    engine: Engine<Host>,
}

#[wasm_bindgen]
impl Device {
    /// Opens an account silently when its server can open it. A private account supplies a slot
    /// secret or the key from the still-active browser session.
    pub async fn open(
        host: Host,
        account: String,
        header: Option<String>,
        secret: Option<String>,
        seen: Option<String>,
        review_restore: bool,
    ) -> Result<Device, JsValue> {
        let account: Me = read(&account)?;
        let header: Option<Header> = header.as_deref().map(read).transpose()?;
        let secret: Option<Unlock> = secret.as_deref().map(read).transpose()?;
        let seen: Option<Seen> = seen.as_deref().map(read).transpose()?;
        let held = match secret {
            Some(Unlock::Kept { keys }) => Some(Keys::import(&keys).map_err(refused)?),
            Some(secret) => {
                let header = header
                    .as_ref()
                    .ok_or_else(|| refused(VaultError::MissingSlot))?;
                let epoch = if review_restore {
                    None
                } else {
                    seen.as_ref().and_then(|seen| seen.memory.seen())
                };
                Some(secret.open(header, epoch).map_err(refused)?)
            }
            None => None,
        };
        let engine = if review_restore {
            let (Some(keys), Some(seen), Some(header)) = (held, seen, header) else {
                return Err(refused(VaultError::Unproven));
            };
            done(Engine::review_private_restore(host, account, keys, seen, &header).await).await?
        } else {
            done(Engine::connect(host, account, held, seen).await).await?
        };
        Ok(Self { engine })
    }

    #[wasm_bindgen(js_name = startOver)]
    pub async fn start_over(host: Host, kid: String) -> Result<(), JsValue> {
        done(Engine::start_over(&host, &kid).await).await
    }

    /// The keys of this browser session. A secret.
    pub async fn keys(&self) -> String {
        self.engine.keys().await.export().to_string()
    }

    /// What to keep for the next [`Device::open`].
    pub async fn seen(&self) -> Result<String, JsValue> {
        write(&self.engine.seen().await)
    }

    pub async fn sync(&self) -> Result<(), JsValue> {
        done(self.engine.sync().await).await
    }

    /// Answers a planning request with `[status, headers, body]`.
    pub async fn request(
        &self,
        method: String,
        path: String,
        headers: String,
        input: JsValue,
    ) -> Result<Array, JsValue> {
        let call = Call {
            method,
            path,
            headers: read(&headers)?,
            payload: payload(input),
        };
        Ok(answer(&self.engine.request(call).await))
    }

    /// The path and body of the request that asks the assistant, or the answer that refuses it.
    pub async fn chat(&self, path: String, input: JsValue) -> Array {
        let call = Call {
            method: "POST".to_owned(),
            path,
            headers: Vec::new(),
            payload: payload(input),
        };
        match self.engine.chat(&call).await {
            Ok(call) => Array::of2(&call.path.into(), &body(call.payload)),
            Err(reply) => answer(&reply),
        }
    }

    pub async fn upload(
        &self,
        path: String,
        name: String,
        media_type: String,
        bytes: Vec<u8>,
    ) -> Array {
        answer(&self.engine.upload(&path, &name, &media_type, &bytes).await)
    }

    /// `[name, type, bytes]`.
    pub async fn download(&self, path: String) -> Result<Array, JsValue> {
        Ok(downloaded(done(self.engine.download(&path).await).await?))
    }

    #[wasm_bindgen(js_name = retainedGoalAttachments)]
    pub async fn retained_goal_attachments(&self) -> Result<String, JsValue> {
        write(&done(self.engine.retained_goal_attachments().await).await?)
    }

    #[wasm_bindgen(js_name = downloadRetainedGoalAttachment)]
    pub async fn download_retained_goal_attachment(
        &self,
        attachment: String,
    ) -> Result<Array, JsValue> {
        let attachment = id(&attachment)?;
        let file = done(
            self.engine
                .download_retained_goal_attachment(attachment)
                .await,
        )
        .await?;
        Ok(downloaded(file))
    }

    #[wasm_bindgen(js_name = removeRetainedGoalAttachment)]
    pub async fn remove_retained_goal_attachment(
        &self,
        attachment: String,
        revision: String,
        history: String,
    ) -> Result<(), JsValue> {
        let attachment = id(&attachment)?;
        let revision = revision
            .parse()
            .map_err(|_| thrown("INVALID", "The attachment revision is invalid."))?;
        let history = id(&history)?;
        done(
            self.engine
                .remove_retained_goal_attachment(attachment, revision, history)
                .await,
        )
        .await
    }

    #[wasm_bindgen(js_name = backUp)]
    pub async fn back_up(
        &self,
        choice: String,
        password: Option<String>,
    ) -> Result<Array, JsValue> {
        let choice: Choice = read(&choice)?;
        let choice = BackupChoice {
            projects: choice.project_ids,
            include_attachments: choice.include_attachments,
        };
        let (bytes, omissions) =
            done(self.engine.back_up_with_omissions(&choice, password).await).await?;
        Ok(Array::of2(
            &Uint8Array::from(&bytes[..]).into(),
            &write(&omissions)?.into(),
        ))
    }

    #[wasm_bindgen(js_name = previewBackup)]
    pub async fn preview_backup(
        &self,
        file: Vec<u8>,
        password: Option<String>,
    ) -> Result<String, JsValue> {
        write(&done(self.engine.preview_backup(file, password).await).await?)
    }

    /// Adds a backup to the account, or replaces everything with the `replacement` of its preview.
    #[wasm_bindgen(js_name = restoreBackup)]
    pub async fn restore_backup(
        &self,
        file: Vec<u8>,
        password: Option<String>,
        replacement: Option<String>,
        transfer: Option<String>,
    ) -> Result<String, JsValue> {
        let restored = if let Some(token) = transfer {
            self.engine.transfer_backup(file, password, token).await
        } else {
            self.engine
                .restore_backup(file, password, replacement)
                .await
        };
        write(&done(restored).await?)
    }

    pub async fn problems(&self) -> Result<String, JsValue> {
        write(&self.engine.problems().await)
    }

    /// A local planning ZIP and the receipt for this exact private snapshot.
    #[wasm_bindgen(js_name = previousBackup)]
    pub async fn previous_backup(&self) -> Result<Array, JsValue> {
        let (bytes, receipt) = done(self.engine.previous_backup().await).await?;
        Ok(Array::of2(
            &Uint8Array::from(&bytes[..]).into(),
            &receipt.into(),
        ))
    }

    #[wasm_bindgen(js_name = acceptServerCopy)]
    pub async fn accept_server_copy(&self, receipt: String) -> Result<(), JsValue> {
        done(self.engine.accept_server_copy(&receipt).await).await
    }

    #[wasm_bindgen(js_name = keyOf)]
    pub async fn key_of(&self, account: String) -> Result<String, JsValue> {
        write(&done(self.engine.key_of(id(&account)?).await).await?)
    }

    #[wasm_bindgen(js_name = acceptKey)]
    pub async fn accept_key(
        &self,
        account: String,
        code: String,
        verified: bool,
    ) -> Result<(), JsValue> {
        done(self.engine.accept_key(id(&account)?, &code, verified).await).await
    }

    pub async fn admit(
        &self,
        target: String,
        account: String,
        code: String,
        verified: bool,
    ) -> Result<(), JsValue> {
        let (target, account) = (id(&target)?, id(&account)?);
        done(self.engine.admit(target, account, &code, verified).await).await
    }

    pub async fn vault(&self) -> Result<String, JsValue> {
        let header = done(self.engine.vault().await).await?;
        write(&VaultForBrowser::from(&header))
    }

    /// Adds a way to unlock, or makes the one of the slot `replaced` again.
    #[wasm_bindgen(js_name = addWay)]
    pub async fn add_way(&self, way: String, replaced: Option<String>) -> Result<String, JsValue> {
        let way: Way = read(&way)?;
        let change = self.engine.change_vault(|changes, keys| {
            let is_new = replaced.is_none();
            let slot = way.slot(keys, replaced)?;
            Ok(if is_new {
                changes.insert(slot)
            } else {
                changes.replace(slot)
            })
        });
        let header = done(change.await).await?;
        write(&VaultForBrowser::from(&header))
    }

    #[wasm_bindgen(js_name = removeWay)]
    pub async fn remove_way(&self, slot: String) -> Result<String, JsValue> {
        let change = self
            .engine
            .change_vault(|changes, _| Ok(changes.remove(slot)));
        let header = done(change.await).await?;
        write(&VaultForBrowser::from(&header))
    }

    #[wasm_bindgen(js_name = onlyMyDevices)]
    pub async fn only_my_devices(&self, ways: String) -> Result<(), JsValue> {
        let keys = Keys::generate(&mut random);
        let slots = slots(&keys, &ways)?;
        done(self.engine.only_my_devices(keys, slots).await).await?;
        Ok(())
    }

    #[wasm_bindgen(js_name = openToServer)]
    pub async fn open_to_server(&self) -> Result<(), JsValue> {
        done(self.engine.open_to_server().await).await?;
        Ok(())
    }

    #[wasm_bindgen(js_name = restoreServerKey)]
    pub async fn restore_server_key(&self) -> Result<(), JsValue> {
        done(self.engine.restore_server_key().await).await
    }

    /// Every device has to unlock again, with one of the new `ways`.
    #[wasm_bindgen(js_name = replaceKey)]
    pub async fn replace_key(&self, ways: String) -> Result<(), JsValue> {
        let keys = Keys::generate(&mut random);
        let slots = slots(&keys, &ways)?;
        done(self.engine.replace_key(keys, slots).await).await
    }
}

fn id(text: &str) -> Result<Uuid, JsValue> {
    text.parse()
        .map_err(|_| thrown("INVALID", "The account ID is invalid."))
}

async fn done<T>(result: Result<T, Fault>) -> Result<T, JsValue> {
    match result {
        Ok(done) => Ok(done),
        Err(fault) => Err(failed(fault).await),
    }
}

#[cfg(test)]
mod tests {
    use rsauth::vault::Header;
    use serde_json::json;

    use crate::VaultForBrowser;

    #[test]
    fn browser_vault_preserves_read_only_slot_hints() {
        let response = json!({
            "scheme": "rsauth/v1",
            "kid": "account-key",
            "epoch": 2,
            "verifier": "verifier",
            "seal": "seal",
            "slots": [
                {"id": "password", "kind": "password", "scheme": "password/v1", "label": "", "stale": true},
                {"id": "recovery", "kind": "recovery_key", "scheme": "recovery/v1", "label": "", "wrap": "wrap"},
                {"id": "server", "kind": "server", "scheme": "server/v1", "label": "", "stale": true}
            ]
        });
        let header: Header = serde_json::from_value(response.clone()).expect("read vault response");
        let browser =
            serde_json::to_value(VaultForBrowser::from(&header)).expect("write browser vault");
        assert_eq!(browser, response);

        let provider = serde_json::to_value(&header).expect("write provider header");
        assert!(provider["slots"][0].get("stale").is_none());
        assert!(provider["slots"][2].get("stale").is_none());
    }
}
