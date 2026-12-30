mod directory;

use std::fs::File;
use std::io::{self, ErrorKind, Read, Write};
use std::path::{Path, PathBuf};

use jiff::Timestamp;
use milestones_client::{AssistantBackup, check_backup_size, check_saved_backup};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::Value;
use sha2::{Digest, Sha256};
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::backups::directory::Directory;
use crate::profile::{BackupRef, sync_parent, write_private};
use crate::{Error, Location, Profile, Result};

const MAX_BACKUPS: usize = 20;
const MAX_PASSWORD_BYTES: usize = 512;
const MAX_METADATA_BYTES: u64 = 5 * 1024 * 1024;
const FILE_ERROR: &str = "The backup could not be saved and verified. Check the configured folder and its available space.";
const PROFILE_CHANGED: &str = "Backup permission changed. Check the profile in a terminal.";
const READ_ERROR: &str = "The newest backup could not be verified.";

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Consent {
    folder: PathBuf,
    identity: (u64, u64),
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Summary {
    filename: String,
    created_at: Timestamp,
    size: u64,
    projects: u32,
    goals: u32,
    tasks: u32,
    subtasks: u32,
    attachments: u32,
    partial: bool,
    can_replace: bool,
    omissions: Vec<String>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Checked {
    owner: Uuid,
    projects: Vec<Uuid>,
    selected: bool,
    digest: [u8; 32],
    identity: (u64, u64),
    summary: Summary,
}

pub(crate) struct Pending {
    directory: Directory,
    name: String,
    verified: Option<(Checked, File)>,
}

impl Pending {
    pub fn matches_scope(&self, projects: &[Uuid], covers_account: bool) -> bool {
        self.verified.as_ref().is_some_and(|(checked, _)| {
            checked.projects == projects && (checked.selected || covers_account)
        })
    }
}

impl Drop for Pending {
    fn drop(&mut self) {
        let _ = self
            .directory
            .remove(&self.name)
            .and_then(|()| self.directory.sync());
    }
}

pub(crate) struct LocalBackups {
    location: Location,
    profile: Profile,
    owner: Uuid,
    reference: BackupRef,
}

fn read<T: DeserializeOwned>(path: &Path) -> Result<Option<T>> {
    let file = match File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    let mut bytes = Vec::new();
    file.take(MAX_METADATA_BYTES + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_METADATA_BYTES {
        return Err(Error::Answer);
    }
    serde_json::from_slice(&bytes)
        .map(Some)
        .map_err(|_| Error::Answer)
}

fn save(location: &Location, id: Uuid, extension: &str, value: &impl Serialize) -> Result<()> {
    let bytes = serde_json::to_vec(value).map_err(|_| Error::Answer)?;
    let path = location.backup_path(id, extension)?;
    write_private(&path, &bytes)?;
    sync_parent(&path)
}

fn secret_name(generation: Uuid) -> String {
    format!("backups.{generation}")
}

pub(crate) fn configure(
    location: &Location,
    profile: &mut Profile,
    folder: &Path,
    password: Option<&str>,
) -> Result<()> {
    if profile.token.is_none() || profile.account.is_none() {
        return Err(Error::SignedOut);
    }
    if password.is_some_and(|value| !(1..=MAX_PASSWORD_BYTES).contains(&value.len())) {
        return Err(Error::refused(format!(
            "Use a backup password between 1 and {MAX_PASSWORD_BYTES} bytes."
        )));
    }
    retry_cleanup(location, profile)?;
    let directory = Directory::open(folder, true)?;
    directory.clean_and_count()?;
    let reference = BackupRef {
        generation: Uuid::now_v7(),
        protected: password.is_some(),
    };
    let consent = Consent {
        folder: folder.to_path_buf(),
        identity: directory.identity()?,
    };
    drop(directory);
    profile.backup_cleanup.push(reference);
    location.save_backup_state(profile)?;
    save(location, reference.generation, "consent", &consent)?;
    if let Some(password) = password {
        Location::entry(&secret_name(reference.generation))?
            .set_password(password)
            .map_err(|_| {
                Error::refused("Could not save the backup password in the system secret store.")
            })?;
    }
    let previous = profile.backups.replace(reference);
    profile.backup_cleanup = previous.into_iter().collect();
    location.save_backup_state(profile)?;
    retry_cleanup(location, profile)
}

pub(crate) fn record_revocation(location: &Location, profile: &mut Profile) -> Result<()> {
    profile.backup_cleanup.extend(profile.backups.take());
    location.save_backup_state(profile)
}

pub(crate) fn retry_cleanup(location: &Location, profile: &mut Profile) -> Result<()> {
    retry_cleanup_with(location, profile, |reference| {
        forget(location, reference, delete_password)
    })
}

fn retry_cleanup_with(
    location: &Location,
    profile: &mut Profile,
    mut cleanup: impl FnMut(BackupRef) -> Result<()>,
) -> Result<()> {
    let count = profile.backup_cleanup.len();
    let mut error = None;
    profile
        .backup_cleanup
        .retain(|reference| match cleanup(*reference) {
            Ok(()) => false,
            Err(failure) => {
                error.get_or_insert(failure);
                true
            }
        });
    if profile.backup_cleanup.len() != count {
        location.save_backup_state(profile)?;
    }
    error.map_or(Ok(()), Err)
}

fn delete_password(generation: Uuid) -> Result<()> {
    password_deleted(Location::entry(&secret_name(generation))?.delete_credential())
}

fn password_deleted(deletion: std::result::Result<(), keyring::Error>) -> Result<()> {
    match deletion {
        Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
        Err(_) => Err(Error::refused(
            "Could not remove the backup password from the system secret store.",
        )),
    }
}

fn forget(
    location: &Location,
    reference: BackupRef,
    delete_secret: impl FnOnce(Uuid) -> Result<()>,
) -> Result<()> {
    let generation = reference.generation;
    if reference.protected {
        delete_secret(generation)?;
    }
    if let Some(consent) = read::<Consent>(&location.backup_path(generation, "consent")?)
        .ok()
        .flatten()
    {
        match Directory::open(&consent.folder, false) {
            Ok(directory) => {
                directory.check_identity(consent.identity)?;
                directory.clean_and_count()?;
            }
            Err(error) if error.kind() == ErrorKind::NotFound => (),
            Err(error) => return Err(error.into()),
        }
    }
    for extension in ["latest", "prepared", "consent"] {
        remove_metadata(location, generation, extension)?;
    }
    Ok(())
}

fn remove_metadata(location: &Location, generation: Uuid, extension: &str) -> Result<()> {
    let path = location.backup_path(generation, extension)?;
    match std::fs::remove_file(&path) {
        Ok(()) => sync_parent(&path),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
    }
}

impl LocalBackups {
    pub fn new(location: Location, profile: &Profile) -> Option<Self> {
        let reference = profile.backups?;
        let owner = profile.account.as_ref()?.id;
        let path = location.backup_path(reference.generation, "consent").ok()?;
        read::<Consent>(&path).ok().flatten()?;
        let backups = Self {
            location,
            profile: profile.clone(),
            owner,
            reference,
        };
        let _ = backups.recover();
        Some(backups)
    }

    fn consent(&self) -> Result<Consent> {
        read(
            &self
                .location
                .backup_path(self.reference.generation, "consent")?,
        )?
        .ok_or_else(|| Error::refused(PROFILE_CHANGED))
    }

    pub fn password(&self) -> std::result::Result<Option<Zeroizing<String>>, &'static str> {
        self.consent().map_err(|_| PROFILE_CHANGED)?;
        if !self.reference.protected {
            return Ok(None);
        }
        let password = Location::entry(&secret_name(self.reference.generation))
            .and_then(|entry| {
                entry
                    .get_password()
                    .map_err(|_| Error::refused("Cannot open the backup password."))
            })
            .map(Zeroizing::new)
            .map_err(|_| "Cannot open the backup password from the system secret store.")?;
        if !(1..=MAX_PASSWORD_BYTES).contains(&password.len()) {
            return Err("The backup password in the system secret store is invalid.");
        }
        Ok(Some(password))
    }

    pub fn access(&self) -> Option<&[Uuid]> {
        self.profile.access.projects.as_deref()
    }

    fn lock_current(&self) -> std::result::Result<File, &'static str> {
        let lock = self.location.lock_login().map_err(|_| PROFILE_CHANGED)?;
        let current = self.location.load().map_err(|_| PROFILE_CHANGED)?;
        if !current.is_some_and(|profile| {
            profile.backups == Some(self.reference)
                && profile.server == self.profile.server
                && profile
                    .account
                    .as_ref()
                    .is_some_and(|account| account.id == self.owner)
                && profile.token == self.profile.token
                && profile.keys == self.profile.keys
                && profile.access == self.profile.access
        }) {
            return Err(PROFILE_CHANGED);
        }
        Ok(lock)
    }

    fn open_directory(&self) -> Result<Directory> {
        let consent = self.consent()?;
        let directory = Directory::open(&consent.folder, false)?;
        directory.check_identity(consent.identity)?;
        Ok(directory)
    }

    fn recover(&self) -> std::result::Result<(), &'static str> {
        let directory = self.open_directory().map_err(|_| READ_ERROR)?;
        let _lock = self.lock_current()?;
        directory.clean_and_count().map_err(|_| READ_ERROR)?;
        self.reconcile(&directory).map_err(|_| READ_ERROR)?;
        Ok(())
    }

    fn reconcile(&self, directory: &Directory) -> Result<()> {
        reconcile(
            &self.location,
            self.reference.generation,
            self.owner,
            directory,
        )
    }

    pub fn prepare(
        &self,
        backup: AssistantBackup,
        password: Option<Zeroizing<String>>,
    ) -> std::result::Result<Pending, &'static str> {
        let directory = self.open_directory().map_err(|_| FILE_ERROR)?;
        {
            let _lock = self.lock_current()?;
            self.reconcile(&directory).map_err(|_| FILE_ERROR)?;
        }
        let count = directory.clean_and_count().map_err(|_| FILE_ERROR)?;
        if count >= MAX_BACKUPS {
            return Err(
                "There are already 20 backups. Remove one in the configured folder before trying again.",
            );
        }
        let nonce = Uuid::now_v7();
        let pending = format!(".milestones-{nonce}.pending");
        let at = Timestamp::now();
        let suffix = if password.is_some() {
            ".zip.age"
        } else {
            ".zip"
        };
        let date = at.strftime("%Y%m%dT%H%M%SZ");
        let filename = format!("milestones-{date}-{nonce}{suffix}");
        let mut pending = Pending {
            directory,
            name: pending,
            verified: None,
        };
        pending.verified = Some(self.verify_pending(&pending, filename, at, backup, password)?);
        Ok(pending)
    }

    fn verify_pending(
        &self,
        pending: &Pending,
        filename: String,
        at: Timestamp,
        backup: AssistantBackup,
        password: Option<Zeroizing<String>>,
    ) -> std::result::Result<(Checked, File), &'static str> {
        let directory = &pending.directory;
        let AssistantBackup {
            file,
            projects,
            selected,
            unavailable_records,
            include_attachments,
        } = backup;
        let size = file.len() as u64;
        check_backup_size(size).map_err(|_| FILE_ERROR)?;
        let digest: [u8; 32] = Sha256::digest(&file).into();
        let mut writer = directory
            .create_pending(&pending.name)
            .map_err(|_| FILE_ERROR)?;
        writer
            .write_all(&file)
            .and_then(|()| writer.sync_all())
            .map_err(|_| FILE_ERROR)?;
        drop(writer);
        drop(file);

        let mut reopened = directory
            .open_archive(&pending.name)
            .map_err(|_| FILE_ERROR)?;
        let mut bytes = Vec::new();
        (&mut reopened)
            .take(size + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| FILE_ERROR)?;
        if bytes.len() as u64 != size || <[u8; 32]>::from(Sha256::digest(&bytes)) != digest {
            return Err(FILE_ERROR);
        }
        let (preview, full) = check_saved_backup(
            bytes,
            password.as_ref().map(|value| value.to_string()),
            self.owner,
        )
        .map_err(|_| FILE_ERROR)?;
        let mut omissions: Vec<_> = preview
            .omissions
            .unwrap_or_default()
            .into_iter()
            .map(|entry| {
                entry
                    .split_once(", first ID ")
                    .map_or(entry.as_str(), |(text, _)| text)
                    .to_owned()
            })
            .collect();
        if unavailable_records {
            omissions.push("Some records could not be included.".to_owned());
        }
        if selected {
            omissions.push("This backup contains only a selection of account records.".to_owned());
        }
        if !include_attachments {
            omissions.push("Attachments were left out by request.".to_owned());
        }
        let summary = Summary {
            filename,
            created_at: at,
            size,
            projects: preview.projects,
            goals: preview.goals,
            tasks: preview.tasks,
            subtasks: preview.subtasks,
            attachments: preview.attachments,
            partial: !full,
            can_replace: full,
            omissions,
        };
        let checked = Checked {
            owner: self.owner,
            projects,
            selected,
            digest,
            identity: Directory::file_identity(&reopened).map_err(|_| FILE_ERROR)?,
            summary,
        };
        Ok((checked, reopened))
    }

    pub fn publish(&self, pending: Pending) -> std::result::Result<Value, &'static str> {
        let (checked, reopened) = pending.verified.as_ref().ok_or(FILE_ERROR)?;
        let _lock = self.lock_current()?;
        let generation = self.reference.generation;
        save(&self.location, generation, "prepared", &checked).map_err(|_| FILE_ERROR)?;
        pending
            .directory
            .publish(&pending.name, &checked.summary.filename, reopened)
            .map_err(|_| FILE_ERROR)?;
        save(&self.location, generation, "latest", &checked).map_err(|_| FILE_ERROR)?;
        remove_metadata(&self.location, generation, "prepared").map_err(|_| FILE_ERROR)?;
        serde_json::to_value(&checked.summary).map_err(|_| FILE_ERROR)
    }

    pub fn latest(
        &self,
        projects: &[Uuid],
        covers_account: bool,
    ) -> std::result::Result<Value, &'static str> {
        let directory = self.open_directory().map_err(|_| READ_ERROR)?;
        let _lock = self.lock_current()?;
        directory.clean_and_count().map_err(|_| READ_ERROR)?;
        self.reconcile(&directory).map_err(|_| READ_ERROR)?;
        let latest = self
            .location
            .backup_path(self.reference.generation, "latest")
            .map_err(|_| READ_ERROR)?;
        let Some(checked) = read::<Checked>(&latest).map_err(|_| READ_ERROR)? else {
            return Ok(Value::Null);
        };
        if checked.owner != self.owner
            || checked.projects != projects
            || (!checked.selected && !covers_account)
            || !plain_name(&checked.summary.filename)
        {
            return Ok(Value::Null);
        }
        let file = directory
            .open_archive(&checked.summary.filename)
            .map_err(|_| READ_ERROR)?;
        verify_receipt(file, &checked).map_err(|_| READ_ERROR)?;
        serde_json::to_value(checked.summary).map_err(|_| READ_ERROR)
    }
}

fn reconcile(
    location: &Location,
    generation: Uuid,
    owner: Uuid,
    directory: &Directory,
) -> Result<()> {
    let path = location.backup_path(generation, "prepared")?;
    let Some(checked) = read::<Checked>(&path)? else {
        return Ok(());
    };
    if checked.owner != owner || !plain_name(&checked.summary.filename) {
        return Err(Error::Answer);
    }
    match directory.open_archive(&checked.summary.filename) {
        Ok(file) => {
            verify_receipt(file, &checked)?;
            directory.sync()?;
            save(location, generation, "latest", &checked)?;
        }
        Err(error) if error.kind() == ErrorKind::NotFound => (),
        Err(error) => return Err(error.into()),
    }
    remove_metadata(location, generation, "prepared")
}

fn verify_receipt(mut file: File, checked: &Checked) -> Result<()> {
    check_backup_size(checked.summary.size).map_err(|_| Error::Answer)?;
    if Directory::file_identity(&file)? != checked.identity
        || file.metadata()?.len() != checked.summary.size
        || hash(&mut file, checked.summary.size)? != checked.digest
    {
        return Err(Error::Answer);
    }
    Ok(())
}

fn plain_name(name: &str) -> bool {
    name.starts_with("milestones-")
        && (name.ends_with(".zip") || name.ends_with(".zip.age"))
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.'))
}

fn hash(reader: &mut File, size: u64) -> io::Result<[u8; 32]> {
    let mut input = reader.take(size + 1);
    let mut hash = Sha256::new();
    let mut buffer = [0; 8192];
    let mut total = 0;
    loop {
        let count = input.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        hash.update(&buffer[..count]);
        total += count as u64;
    }
    if total != size {
        return Err(ErrorKind::InvalidData.into());
    }
    Ok(hash.finalize().into())
}

#[cfg(all(test, unix))]
mod tests {
    use std::io::Write;
    use std::path::PathBuf;

    use jiff::Timestamp;
    use sha2::{Digest, Sha256};
    use uuid::Uuid;

    use crate::backups::directory::Directory;
    use crate::backups::{
        Checked, Summary, delete_password, forget, password_deleted, read, reconcile,
        record_revocation, retry_cleanup_with, save,
    };
    use crate::profile::BackupRef;
    use crate::{Access, Error, Location, Profile};

    fn test_directory() -> PathBuf {
        std::fs::canonicalize(std::env::temp_dir())
            .unwrap()
            .join(format!("milestones-backup-{}", Uuid::now_v7()))
    }

    #[test]
    fn revocation_retries_the_password_for_a_missing_consent() {
        let root = test_directory();
        let location = Location::File(root.join("profile.json"));
        let reference = BackupRef {
            generation: Uuid::now_v7(),
            protected: true,
        };
        let mut profile = Profile {
            server: "http://127.0.0.1".to_owned(),
            username: "test".to_owned(),
            seen: None,
            account: None,
            token: None,
            keys: None,
            access: Access::default(),
            backups: Some(reference),
            backup_cleanup: Vec::new(),
        };

        record_revocation(&location, &mut profile).unwrap();
        assert!(
            retry_cleanup_with(&location, &mut profile, |candidate| {
                forget(&location, candidate, |generation| {
                    assert_eq!(generation, reference.generation);
                    Err(Error::Answer)
                })
            })
            .is_err()
        );
        let mut loaded = location.load().unwrap().unwrap();
        assert!(loaded.backups.is_none());
        assert_eq!(loaded.backup_cleanup.len(), 1);
        assert!(loaded.backup_cleanup[0] == reference);
        retry_cleanup_with(&location, &mut loaded, |candidate| {
            forget(&location, candidate, |generation| {
                assert_eq!(generation, reference.generation);
                assert!(
                    !location
                        .backup_path(generation, "consent")
                        .unwrap()
                        .exists()
                );
                password_deleted(Err(keyring::Error::NoEntry))
            })
        })
        .unwrap();
        assert!(location.load().unwrap().unwrap().backup_cleanup.is_empty());

        let plaintext = BackupRef {
            protected: false,
            ..reference
        };
        forget(&location, plaintext, delete_password).unwrap();
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn recovery_promotes_only_a_published_verified_inode() {
        let root = test_directory();
        let directory = Directory::open(&root, true).unwrap();
        let location = Location::File(root.join("profile.json"));
        let generation = Uuid::now_v7();
        let owner = Uuid::now_v7();
        let pending = format!(".milestones-{generation}.pending");
        let archive = "milestones-recover.zip";
        let bytes = b"previously verified backup";
        let mut file = directory.create_pending(&pending).unwrap();
        file.write_all(bytes).unwrap();
        file.sync_all().unwrap();
        let verified = directory.open_archive(&pending).unwrap();
        let checked = Checked {
            owner,
            projects: Vec::new(),
            selected: true,
            digest: Sha256::digest(bytes).into(),
            identity: Directory::file_identity(&verified).unwrap(),
            summary: Summary {
                filename: archive.to_owned(),
                created_at: Timestamp::now(),
                size: bytes.len() as u64,
                projects: 0,
                goals: 0,
                tasks: 0,
                subtasks: 0,
                attachments: 0,
                partial: true,
                can_replace: false,
                omissions: Vec::new(),
            },
        };
        let latest = location.backup_path(generation, "latest").unwrap();
        let prepared = location.backup_path(generation, "prepared").unwrap();

        save(&location, generation, "prepared", &checked).unwrap();
        reconcile(&location, generation, owner, &directory).unwrap();
        assert!(!latest.exists());
        assert!(!prepared.exists());

        save(&location, generation, "prepared", &checked).unwrap();
        directory.publish(&pending, archive, &verified).unwrap();
        let mut replacement = directory
            .create_pending("milestones-substitute.zip")
            .unwrap();
        replacement.write_all(bytes).unwrap();
        std::fs::rename(root.join(archive), root.join("original")).unwrap();
        std::fs::rename(root.join("milestones-substitute.zip"), root.join(archive)).unwrap();
        assert!(reconcile(&location, generation, owner, &directory).is_err());
        assert!(!latest.exists());

        std::fs::rename(root.join("original"), root.join(archive)).unwrap();
        reconcile(&location, generation, owner, &directory).unwrap();
        assert!(!prepared.exists());
        let latest = read::<Checked>(&latest).unwrap().unwrap();
        assert_eq!(latest.summary.filename, archive);
        assert_eq!(latest.identity, checked.identity);
        std::fs::remove_dir_all(root).unwrap();
    }
}
