//! The engine of an encrypted account (`packages/client`) for the web app.
//!
//! `packages/wasm/ts/index.ts` is its typed wrapper. It runs in a worker, and structured values
//! cross as JSON.

mod host;
mod ways;

use std::cell::RefCell;
use std::collections::BTreeSet;

use js_sys::{Array, Error, Uint8Array};
use milestones_client::{BackupChoice, Call, Engine, Fault, Me, Seen};
use rsauth::vault::prf::{Setup, Target, request_options};
use rsauth::vault::{Header, Keys, RecoveryKey, Slot, VaultError, encoding, new_prf_salt};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use uuid::Uuid;
use wasm_bindgen::prelude::{JsValue, wasm_bindgen};

use crate::host::{Host, answer, body, payload};
use crate::ways::{Unlock, Way};

pub(crate) fn random(bytes: &mut [u8]) {
    // Without a generator nothing can be encrypted at all.
    getrandom::fill(bytes).expect("the browser has a secure random generator");
}

fn thrown(code: &str, message: &str) -> JsValue {
    let error = Error::new(message);
    error.set_name(code);
    error.into()
}

fn vault_code(error: &VaultError) -> &'static str {
    match error {
        VaultError::WrongSecret | VaultError::MissingSlot => "WRONG_SECRET",
        VaultError::StalePassword => "STALE_PASSWORD",
        VaultError::RecoveryTypo => "RECOVERY_KEY_TYPO",
        VaultError::WeakPassphrase(_) => "WEAK_PASSPHRASE",
        VaultError::NoPrf => "SECURITY_KEY_UNSUPPORTED",
        VaultError::Rollback => "ENCRYPTION_ROLLBACK",
        _ => "ENCRYPTION_FAILED",
    }
}

fn refused(error: VaultError) -> JsValue {
    thrown(vault_code(&error), &error.to_string())
}

#[derive(Default, Deserialize)]
struct Explained {
    error: String,
}

async fn failed(fault: Fault) -> JsValue {
    if let Fault::Vault(error) = fault {
        return refused(error);
    }
    let code = fault.code();
    let reply = fault.into_reply().await;
    let explained: Explained = serde_json::from_slice(&reply.body).unwrap_or_default();
    thrown(&code, &explained.error)
}

fn read<T: DeserializeOwned>(text: &str) -> Result<T, JsValue> {
    // The error can quote a secret, so it is not passed on.
    serde_json::from_str(text).map_err(|_| thrown("INVALID", "The value is invalid."))
}

fn write(value: &impl Serialize) -> Result<String, JsValue> {
    serde_json::to_string(value).map_err(|error| thrown("INVALID", &error.to_string()))
}

#[derive(Deserialize)]
struct Account {
    id: Uuid,
    name: String,
    username: String,
}

impl From<Account> for Me {
    fn from(Account { id, name, username }: Account) -> Self {
        Self { id, name, username }
    }
}

fn slots(keys: &Keys, ways: &str) -> Result<Vec<Slot>, JsValue> {
    let ways: Vec<Way> = read(ways)?;
    let slots = ways.iter().map(|way| way.slot(keys, None));
    slots.collect::<Result<_, _>>().map_err(refused)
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
    let account: Account = read(account)?;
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
    exported: RefCell<String>,
}

#[wasm_bindgen]
impl Device {
    /// Turns encryption on. `ways` need a recovery key.
    pub async fn start(host: Host, account: String, ways: String) -> Result<Device, JsValue> {
        let account: Account = read(&account)?;
        let keys = Keys::generate(&mut random);
        let slots = slots(&keys, &ways)?;
        let exported = keys.export().to_string();
        match Engine::start(host, account.into(), keys, slots).await {
            Ok(engine) => Ok(Self {
                engine,
                exported: RefCell::new(exported),
            }),
            Err(fault) => Err(failed(fault).await),
        }
    }

    /// Unlocks the vault. `seen` is what [`Device::seen`] answered last.
    pub async fn open(
        host: Host,
        account: String,
        header: String,
        secret: String,
        seen: Option<String>,
    ) -> Result<Device, JsValue> {
        let account: Account = read(&account)?;
        let header: Header = read(&header)?;
        let secret: Unlock = read(&secret)?;
        let seen: Option<Seen> = seen.as_deref().map(read).transpose()?;
        let epoch = seen.as_ref().map(|seen| seen.epoch);
        let keys = secret.open(&header, epoch).map_err(refused)?;
        let exported = keys.export().to_string();
        match Engine::open(host, account.into(), keys, seen).await {
            Ok(engine) => Ok(Self {
                engine,
                exported: RefCell::new(exported),
            }),
            Err(fault) => Err(failed(fault).await),
        }
    }

    /// The keys, for a device that stays unlocked. A secret.
    pub fn keys(&self) -> String {
        self.exported.borrow().clone()
    }

    #[wasm_bindgen(js_name = isEncrypted)]
    pub async fn is_encrypted(&self) -> Result<bool, JsValue> {
        done(self.engine.is_encrypted().await).await
    }

    /// What to keep for the next [`Device::open`].
    pub async fn seen(&self) -> Result<String, JsValue> {
        write(&done(self.engine.seen().await).await?)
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
        let file = done(self.engine.download(&path).await).await?;
        Ok(Array::of3(
            &file.file_name.into(),
            &file.media_type.into(),
            &Uint8Array::from(&file.bytes[..]).into(),
        ))
    }

    /// Writes a backup, as an encrypted age file if there is a `password`.
    #[wasm_bindgen(js_name = backUp)]
    pub async fn back_up(
        &self,
        choice: String,
        password: Option<String>,
    ) -> Result<Vec<u8>, JsValue> {
        let choice: Choice = read(&choice)?;
        let choice = BackupChoice {
            projects: choice.project_ids,
            include_attachments: choice.include_attachments,
        };
        done(self.engine.back_up(&choice, password).await).await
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
    ) -> Result<String, JsValue> {
        let restored = self.engine.restore_backup(file, password, replacement);
        write(&done(restored.await).await?)
    }

    pub async fn problems(&self) -> Result<String, JsValue> {
        write(&self.engine.problems().await)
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
        write(&done(self.engine.vault().await).await?)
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
        write(&done(change.await).await?)
    }

    #[wasm_bindgen(js_name = removeWay)]
    pub async fn remove_way(&self, slot: String) -> Result<String, JsValue> {
        let change = self
            .engine
            .change_vault(|changes, _| Ok(changes.remove(slot)));
        write(&done(change.await).await?)
    }

    /// Continues turning encryption on.
    pub async fn enable(&self) -> Result<(), JsValue> {
        done(self.engine.enable().await).await
    }

    pub async fn disable(&self) -> Result<(), JsValue> {
        done(self.engine.disable().await).await
    }

    /// Every device has to unlock again, with one of the new `ways`.
    #[wasm_bindgen(js_name = replaceKey)]
    pub async fn replace_key(&self, ways: String) -> Result<(), JsValue> {
        let keys = Keys::generate(&mut random);
        let slots = slots(&keys, &ways)?;
        let exported = keys.export().to_string();
        done(self.engine.replace_key(keys, slots).await).await?;
        self.exported.replace(exported);
        Ok(())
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
