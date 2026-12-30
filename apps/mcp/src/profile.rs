use std::collections::BTreeMap;
#[cfg(unix)]
use std::fs::File;
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};

use milestones_client::Seen;
use rsauth::vault::{Keys, Memory};
use serde::{Deserialize, Serialize};
use uuid::Uuid;
use zeroize::{Zeroize, Zeroizing};

use crate::{Error, Result};

const SERVICE: &str = "milestones-mcp";
/// No profile can have this name.
const DEVICES: &str = "sign-in.devices";

/// What AI clients may do with an encrypted account.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Access {
    pub write: bool,
    pub destructive: bool,
    /// `None` is every project, including later ones.
    pub projects: Option<Vec<Uuid>>,
}

/// Some secret stores hold little more than 2 KB.
pub const MAX_PROJECTS: usize = 20;

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Account {
    pub id: Uuid,
    pub name: String,
}

#[derive(Clone, Copy, Deserialize, Eq, PartialEq, Serialize)]
pub struct BackupRef {
    pub generation: Uuid,
    pub protected: bool,
}

/// The account that this computer is signed in to, and what it knows about its encryption. The
/// second part outlives signing out, so that a server cannot pass the account off as another kind.
#[derive(Clone, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Profile {
    pub server: String,
    /// As the person typed it.
    pub username: String,
    /// What the engine wants to know at the next start.
    pub seen: Option<Seen>,
    pub account: Option<Account>,
    pub token: Option<String>,
    pub keys: Option<String>,
    pub access: Access,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backups: Option<BackupRef>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub backup_cleanup: Vec<BackupRef>,
}

impl Profile {
    pub fn is_for(&self, server: &str, username: &str) -> bool {
        self.server == server && self.username.to_lowercase() == username.to_lowercase()
    }

    pub fn unlocked(&self) -> Result<Keys> {
        let keys = self.keys.as_deref().ok_or(Error::Locked)?;
        Keys::import(keys).map_err(|_| Error::Locked)
    }
}

impl Drop for Profile {
    fn drop(&mut self) {
        self.token.zeroize();
        self.keys.zeroize();
    }
}

/// Where a profile is kept.
#[derive(Clone)]
pub enum Location {
    SecretStore(String),
    File(PathBuf),
}

impl Location {
    /// The place that `MILESTONES_MCP_STORE` selects.
    pub fn new(name: &str) -> Result<Self> {
        match std::env::var("MILESTONES_MCP_STORE").as_deref() {
            Ok("file") => Ok(Self::File(folder()?.join(format!("{name}.json")))),
            Ok("system") | Err(_) => Ok(Self::SecretStore(name.to_owned())),
            Ok(_) => Err(Error::refused(
                "MILESTONES_MCP_STORE can be `system` or `file`.",
            )),
        }
    }

    pub(crate) fn entry(name: &str) -> Result<keyring::Entry> {
        keyring::Entry::new(SERVICE, name).map_err(|error| Error::Store(error.to_string()))
    }

    /// Keep a second login or logout from replacing credentials during this login.
    pub fn lock_login(&self) -> Result<std::fs::File> {
        let path = match self {
            Self::SecretStore(name) => folder()?.join(format!("{name}.login.lock")),
            Self::File(path) => path.with_extension("login.lock"),
        };
        if let Some(folder) = path.parent() {
            private_folder(folder)?;
        }
        let lock = std::fs::File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(path)?;
        lock.try_lock()
            .map_err(|error| Error::refused(format!("Could not lock this profile. {error}")))?;
        Ok(lock)
    }

    fn read(&self) -> Result<Option<Zeroizing<String>>> {
        let text = match self {
            Self::SecretStore(name) => match Self::entry(name)?.get_password() {
                Err(keyring::Error::NoEntry) => return Ok(None),
                text => text.map_err(|error| Error::Store(error.to_string()))?,
            },
            Self::File(path) => match std::fs::read_to_string(path) {
                Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
                text => text?,
            },
        };
        Ok(Some(Zeroizing::new(text)))
    }

    fn write(&self, value: &impl Serialize) -> Result<()> {
        let text = serde_json::to_string(value).map_err(|_| Error::Answer)?;
        let text = Zeroizing::new(text);
        match self {
            Self::SecretStore(name) => Self::entry(name)?
                .set_password(&text)
                .map_err(|error| Error::Store(error.to_string())),
            Self::File(path) => write_private(path, text.as_bytes()),
        }
    }

    /// Where every profile finds the device tokens. They outlive signing out.
    fn devices(&self) -> Self {
        match self {
            Self::SecretStore(_) => Self::SecretStore(DEVICES.to_owned()),
            Self::File(path) => Self::File(path.with_file_name(format!("{DEVICES}.json"))),
        }
    }

    fn known_devices(&self) -> BTreeMap<String, String> {
        let text = self.devices().read().ok().flatten();
        text.and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default()
    }

    /// What the last sign-in of `username` on `server` gave this computer.
    pub fn device(&self, server: &str, username: &str) -> Option<String> {
        self.known_devices().remove(&sign_in(server, username))
    }

    pub fn keep_device(&self, server: &str, username: &str, device: &str) -> Result<()> {
        let mut known = self.known_devices();
        known.insert(sign_in(server, username), device.to_owned());
        self.devices().write(&known)
    }

    pub(crate) fn vault_memory(&self, server: &str, username: &str) -> Self {
        let name = format!("vault.{}", Memory::place(server, username));
        match self {
            Self::SecretStore(_) => Self::SecretStore(name),
            Self::File(path) => Self::File(path.with_file_name(format!("{name}.json"))),
        }
    }

    pub(crate) fn load_memory(&self) -> Result<Option<Seen>> {
        self.read()?
            .map(|text| serde_json::from_str(&text).map_err(|_| Error::Answer))
            .transpose()
    }

    pub(crate) fn remember(&self, before: Option<&Seen>, after: &Seen) -> Result<()> {
        let _lock = self.lock_login()?;
        let saved = self.load_memory()?;
        if saved.as_ref() == Some(after) {
            return Ok(());
        }
        if saved.as_ref() != before {
            return Err(Error::refused(
                "The vault changed in another process. Try again.",
            ));
        }
        self.write(after)
    }

    pub fn load(&self) -> Result<Option<Profile>> {
        let Some(text) = self.read()? else {
            return Ok(None);
        };
        // Forgetting a damaged profile silently would also forget that the account is encrypted.
        serde_json::from_str(&text)
            .map(Some)
            .map_err(|_| Error::refused("The saved sign-in is damaged. Remove it first."))
    }

    /// Keeps what a running program saw. Leaves a profile alone that changed in the meantime, so
    /// that it does not bring back a key that the person just removed.
    pub fn save_seen(&self, profile: &mut Profile, seen: Seen) -> Result<()> {
        let _lock = self.lock_login()?;
        let known = Some(seen);
        if profile.seen == known || self.load()?.as_ref() != Some(&*profile) {
            return Ok(());
        }
        profile.seen = known;
        self.save(profile)
    }

    pub fn save(&self, profile: &Profile) -> Result<()> {
        self.write(profile)
    }

    pub(crate) fn save_backup_state(&self, profile: &Profile) -> Result<()> {
        self.save(profile)?;
        if let Self::File(path) = self {
            sync_parent(path)?;
        }
        Ok(())
    }

    pub(crate) fn backup_path(&self, id: Uuid, extension: &str) -> Result<PathBuf> {
        let home = match self {
            Self::SecretStore(_) => folder()?,
            Self::File(path) => path.parent().ok_or(Error::Answer)?.to_path_buf(),
        };
        Ok(home.join(format!("backups-{id}.{extension}")))
    }
}

fn sign_in(server: &str, username: &str) -> String {
    format!("{server} {}", username.to_lowercase())
}

pub(crate) fn folder() -> Result<PathBuf> {
    let base = dirs::data_local_dir();
    base.map(|base| base.join(SERVICE))
        .ok_or_else(|| Error::refused("This computer has no folder for the data of programs."))
}

pub(crate) fn private_folder(folder: &Path) -> Result<()> {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    Ok(builder.create(folder)?)
}

/// Replaces the file as a whole. Only this user can read it.
pub(crate) fn write_private(path: &Path, content: &[u8]) -> Result<()> {
    if let Some(folder) = path.parent() {
        private_folder(folder)?;
    }
    let temporary = path.with_extension(format!("{}.tmp", Uuid::now_v7()));
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let written = options.open(&temporary).and_then(|mut file| {
        file.write_all(content)?;
        file.sync_all()?;
        std::fs::rename(&temporary, path)
    });
    if written.is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
    Ok(written?)
}

pub(crate) fn sync_parent(path: &Path) -> Result<()> {
    #[cfg(unix)]
    File::open(path.parent().ok_or(Error::Answer)?)?.sync_all()?;
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}
