//! The ways to unlock an account, as an app passes them.

use rsauth::vault::prf::{Credential, Target};
use rsauth::vault::{Header, Keys, RecoveryKey, Secret, Slot, SlotKind, VaultError, new_id, prf};
use rsauth::vault::{encoding, unlock};
use serde::Deserialize;

use crate::random;

/// A new way to unlock.
#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Way {
    Passphrase {
        label: String,
        passphrase: String,
    },
    RecoveryKey {
        label: String,
        key: String,
    },
    /// The export key that OPAQUE gives for the sign-in password, base64url.
    #[serde(rename_all = "camelCase")]
    Password {
        label: String,
        export_key: String,
    },
    /// `created` comes from the new credential and `confirmed` from a use of it after that.
    #[serde(rename_all = "camelCase")]
    SecurityKey {
        label: String,
        rp_id: String,
        salt: String,
        created: Credential,
        confirmed: Vec<Credential>,
    },
}

fn export_key(text: &str) -> Result<Vec<u8>, VaultError> {
    encoding::decode(text, "exportKey")
}

impl Way {
    /// `id` is the slot that it replaces.
    pub fn slot(&self, keys: &Keys, id: Option<String>) -> Result<Slot, VaultError> {
        let id = id.unwrap_or_else(|| new_id(&mut random));
        match self {
            Self::Passphrase { label, passphrase } => {
                keys.passphrase(&mut random, &id, label.trim(), passphrase)
            }
            Self::RecoveryKey { label, key } => {
                keys.recovery(&mut random, &id, label.trim(), &RecoveryKey::parse(key)?)
            }
            Self::Password {
                label,
                export_key: key,
            } => keys.password(&mut random, &id, label.trim(), &export_key(key)?),
            Self::SecurityKey {
                label,
                rp_id,
                salt,
                created,
                confirmed,
            } => {
                let created = created.created()?;
                let mut uses = confirmed.iter().map(Credential::asserted);
                let output = match created.output {
                    Some(output) => output,
                    None => uses.next().ok_or(VaultError::NoPrf)??.output,
                };
                let salt = encoding::decode(salt, "salt")?;
                let target = Target::new(&created.credential_id, &salt)?;
                let slot = keys.security_key(
                    &mut random,
                    &id,
                    label.trim(),
                    &target,
                    output.bytes(),
                    rp_id,
                )?;
                // Some platforms give another output later than at creation.
                let again = uses.next().ok_or(VaultError::NoPrf)??;
                keys.confirm(&slot, &again.output.secret())?;
                Ok(slot)
            }
        }
    }
}

/// What the person has to unlock with.
#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Unlock {
    Passphrase {
        passphrase: String,
    },
    RecoveryKey {
        key: String,
    },
    #[serde(rename_all = "camelCase")]
    Password {
        export_key: String,
    },
    SecurityKey {
        credential: Credential,
    },
    /// The keys that this device kept.
    Kept {
        keys: String,
    },
}

/// Tries the vault slots of one kind using a borrowed secret.
pub fn unlock_slots(
    header: &Header,
    kind: SlotKind,
    secret: &Secret<'_>,
    seen: Option<i64>,
) -> Result<Keys, VaultError> {
    let mut result = Err(VaultError::MissingSlot);
    for slot in header.slots.iter().filter(|slot| slot.kind == kind) {
        result = unlock(header, &slot.id, secret, seen);
        if !matches!(
            result,
            Err(VaultError::WrongSecret | VaultError::StalePassword)
        ) {
            break;
        }
    }
    result
}

impl Unlock {
    pub fn open(&self, header: &Header, seen: Option<i64>) -> Result<Keys, VaultError> {
        match self {
            Self::Passphrase { passphrase } => unlock_slots(
                header,
                SlotKind::Passphrase,
                &Secret::Passphrase(passphrase),
                seen,
            ),
            Self::RecoveryKey { key } => unlock_slots(
                header,
                SlotKind::RecoveryKey,
                &Secret::RecoveryKey(&RecoveryKey::parse(key)?),
                seen,
            ),
            Self::Password { export_key: key } => unlock_slots(
                header,
                SlotKind::Password,
                &Secret::Password(&export_key(key)?),
                seen,
            ),
            Self::SecurityKey { credential } => {
                prf::open(header, credential, seen).map(|(keys, _)| keys)
            }
            Self::Kept { keys } => {
                let keys = Keys::import(keys)?;
                keys.verify(header, seen)?;
                Ok(keys)
            }
        }
    }
}
