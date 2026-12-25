//! Backups of an encrypted account. The server cannot read one, so the device writes and restores
//! the same archives (`packages/backup`), and nothing of them reaches the server unsealed.

use std::cell::Cell;
use std::collections::{BTreeSet, HashMap};
use std::io::{Cursor, Write};

use milestones_backup::protected::{SecretString, decrypt, encryptor, password as accept};
use milestones_backup::{Files, Preview, PreviewError, Writer, merge};
use milestones_contracts::{BackupPreviewDto, RoleDto};
use milestones_core::{DomainError, MAX_BACKUP_ATTACHMENTS, MAX_BACKUP_ROWS, MergePlan};
use milestones_device::NewFile;
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::engine::Engine;
use crate::fault::Fault;
use crate::files::seal_file;
use crate::server::{Reply, Server};
use crate::state::State;
use crate::sync::{SEALED, Upload};

/// A device keeps the whole archive in memory, once as it is and once encrypted.
const MAX_BYTES: u64 = 512 * 1024 * 1024;
const MAX_INPUT_BYTES: u64 = MAX_BYTES + 1024 * 1024;

/// What goes into a backup.
#[derive(Clone, Debug)]
pub struct BackupChoice {
    /// `None` for the whole account.
    pub projects: Option<BTreeSet<Uuid>>,
    pub include_attachments: bool,
}

impl From<PreviewError> for Fault {
    fn from(error: PreviewError) -> Self {
        match error.explain() {
            Some((status, code, message)) => {
                Self::Refused(Reply::error(status, message.to_owned(), code))
            }
            None => Self::Answer("the backup cannot be read".to_owned()),
        }
    }
}

fn failed(error: milestones_core::BoxError) -> Fault {
    DomainError::internal("client.backup.failed", error).into()
}

fn read_password(password: String) -> Result<SecretString, Fault> {
    accept(password).ok_or_else(|| {
        DomainError::validation("Enter a backup password of 1 to 1024 characters.")
            .with_field("password")
            .into()
    })
}

fn too_large() -> Fault {
    Fault::rule(
        "A device can handle backups of up to 512 MiB. Select fewer projects or leave out the \
         attachments.",
        "BACKUP_TOO_LARGE",
    )
}

// Check the selected rows before fetching or decrypting a single attachment.
fn export_size(
    rows: usize,
    attachments: usize,
    sizes: impl ExactSizeIterator<Item = u64>,
) -> Result<u64, Fault> {
    if attachments != sizes.len() {
        return Err(Fault::rule(
            "The attachment list is incomplete. No backup was created.",
            "BACKUP_INCOMPLETE",
        ));
    }
    let limit =
        |message: &str| Fault::Refused(Reply::error(413, message.to_owned(), "PAYLOAD_TOO_LARGE"));
    if rows > MAX_BACKUP_ROWS {
        return Err(limit(
            "This backup includes more than 100,000 records. Select fewer projects.",
        ));
    }
    if attachments > MAX_BACKUP_ATTACHMENTS {
        return Err(limit(
            "This backup includes more than 256 attachments. Export without attachments or select fewer projects.",
        ));
    }
    let size = sizes.fold(0, u64::saturating_add);
    if size > MAX_BYTES {
        return Err(too_large());
    }
    Ok(size)
}

fn changed() -> Fault {
    Fault::rule(
        "The workspace or backup changed, or records conflict. Preview the backup again.",
        "BACKUP_REPLACE_CONFLICT",
    )
}

/// Checks a local backup file's size before loading it. Allow for password protection overhead.
pub fn check_backup_size(size: u64) -> Result<(), Fault> {
    if size > MAX_INPUT_BYTES {
        return Err(too_large());
    }
    Ok(())
}

fn open(file: Vec<u8>, password: Option<String>) -> Result<Vec<u8>, Fault> {
    check_backup_size(file.len() as u64)?;
    let Some(password) = password else {
        return Ok(file);
    };
    let password = read_password(password)?;
    let mut archive = Vec::with_capacity(file.len());
    decrypt(Cursor::new(file), password, &mut archive, || false)?;
    Ok(archive)
}

fn protect(archive: &[u8], password: String) -> Result<Vec<u8>, Fault> {
    let encryptor = encryptor(read_password(password)?).map_err(|error| failed(error.into()))?;
    // The header, and a tag for each chunk of 64 KiB.
    let mut sealed = Vec::with_capacity(archive.len() + archive.len() / 4096 + 1024);
    encryptor
        .wrap_output(&mut sealed)
        .and_then(|mut writer| {
            writer.write_all(archive)?;
            writer.finish().map(drop)
        })
        .map_err(|error| failed(error.into()))?;
    Ok(sealed)
}

/// Says that the account and the backup are those that the person saw. `None` unless the backup
/// has everything of an account.
fn fingerprint(state: &State, preview: &Preview) -> Option<String> {
    let digest = preview.full_digest.as_ref()?;
    let hash = Sha256::new()
        .chain_update(state.account.as_bytes())
        .chain_update(state.account_history().ok()?.as_bytes())
        .chain_update(state.position().to_be_bytes())
        .chain_update(digest.as_bytes())
        .chain_update(preview.created_at.as_bytes())
        .finalize();
    Some(hex::encode(hash))
}

fn summary(preview: Preview, replacement_token: Option<String>) -> BackupPreviewDto {
    BackupPreviewDto {
        version: preview.version,
        created_at: preview.created_at,
        projects: preview.projects,
        goals: preview.goals,
        tasks: preview.tasks,
        subtasks: preview.subtasks,
        attachments: preview.attachments,
        omissions: preview.omissions,
        replacement_token,
    }
}

impl<S: Server> Engine<S> {
    /// Writes a backup. With a `password` it is an encrypted age file, without one anybody can
    /// read it.
    pub async fn back_up(
        &self,
        choice: &BackupChoice,
        password: Option<String>,
    ) -> Result<Vec<u8>, Fault> {
        let mut state = self.lock().await;
        self.update(&mut state).await?;
        if choice.projects.is_none() && self.store.orphaned_tasks(self.account()) > 0 {
            return Err(Fault::rule(
                "Some tasks have no readable project. A full backup would omit them.",
                "BACKUP_INCOMPLETE",
            ));
        }
        let backup = self.store.back_up(
            self.account(),
            choice.projects.as_ref(),
            choice.include_attachments,
        )?;
        let size = export_size(
            backup.rows.values().map(Vec::len).sum(),
            backup.rows.get("attachments").map_or(0, Vec::len),
            backup.files.iter().map(|item| item.byte_size()),
        )?;
        let mut rows = backup.rows;
        let attachments = rows.remove("attachments").unwrap_or_default();
        let mut writer = Writer::new(Cursor::new(Vec::with_capacity(size as usize)));
        let mut omissions = backup.omissions;
        omissions.extend(state.backup_omissions());
        for (kind, id) in omissions {
            writer.omit(kind, id);
        }
        for (item, row) in backup.files.iter().zip(attachments) {
            let file = self.read_attachment(item).await?;
            writer.attach(&row, &file[..]).map_err(failed)?;
        }
        drop(state);
        let projects = choice.projects.as_ref();
        let projects = projects.map(|ids| ids.iter().map(Uuid::to_string).collect());
        let archive = writer
            .finish(rows, projects, choice.include_attachments)
            .map_err(failed)?
            .into_inner();
        if archive.len() as u64 > MAX_BYTES {
            return Err(too_large());
        }
        match merge::plan(Cursor::new(&archive[..]), self.account(), |_, _| Ok(None)) {
            Ok(_) => {}
            Err(error @ PreviewError::Limit) => return Err(error.into()),
            Err(error) => {
                tracing::error!(?error, "client.backup.incomplete");
                return Err(Fault::rule(
                    "Some of your data cannot be read, so a backup would be incomplete.",
                    "BACKUP_INCOMPLETE",
                ));
            }
        }
        match password {
            Some(password) => protect(&archive, password),
            None => Ok(archive),
        }
    }

    /// Checks a backup and counts what is in it. `password` is for an encrypted one.
    pub async fn preview_backup(
        &self,
        file: Vec<u8>,
        password: Option<String>,
    ) -> Result<BackupPreviewDto, Fault> {
        let archive = open(file, password)?;
        let (preview, _) = merge::plan(Cursor::new(archive), self.account(), |_, _| Ok(None))?;
        let mut state = self.lock().await;
        self.update(&mut state).await?;
        let token = fingerprint(&state, &preview);
        Ok(summary(preview, token))
    }

    /// Adds the records of a backup to the account. With the `replacement` of its preview, they
    /// take the place of everything the account has.
    pub async fn restore_backup(
        &self,
        file: Vec<u8>,
        password: Option<String>,
        replacement: Option<String>,
    ) -> Result<BackupPreviewDto, Fault> {
        let archive = open(file, password)?;
        let (preview, plan) =
            merge::plan(Cursor::new(&archive[..]), self.account(), |_, _| Ok(None))?;
        let mut state = self.lock().await;
        self.update(&mut state).await?;
        if replacement.is_some() {
            if state.owns_shared() {
                return Err(Fault::rule(
                    "Stop sharing your goals and projects first.",
                    "SHARING_ACTIVE",
                ));
            }
            let Some(current) = fingerprint(&state, &preview) else {
                return Err(Fault::rule(
                    "Replacement requires a full account backup with attachments.",
                    "FULL_BACKUP_REQUIRED",
                ));
            };
            if replacement != Some(current) {
                return Err(changed());
            }
        } else if plan
            .records()
            .any(|(_, record)| self.store.is_taken(record.id()))
        {
            // Before any file is uploaded.
            return Err(Fault::rule(
                "The backup overlaps existing records. No records were imported.",
                "BACKUP_CONFLICT",
            ));
        }
        let files = self.upload_files(&state, &archive, &plan).await?;
        let is_first = Cell::new(true);
        self.commit_in(&mut state, Upload::Whole, async |_| {
            // Another device was faster, and the person has not seen what it did.
            if !is_first.replace(false) && replacement.is_some() {
                return Err(changed());
            }
            Ok(self.store.restore(&plan, &files, replacement.is_some())?)
        })
        .await?;
        Ok(summary(preview, None))
    }

    async fn upload_files(
        &self,
        state: &State,
        archive: &[u8],
        plan: &MergePlan,
    ) -> Result<HashMap<Uuid, NewFile>, Fault> {
        let mut content = Files::open(Cursor::new(archive))?;
        let mut files = HashMap::new();
        for (_, item) in &plan.data().attachments {
            let (key, sealed) = seal_file(item.id(), &content.read(item)?)?;
            let space = self.account();
            let path = state.observed_path(&format!("{SEALED}/spaces/{space}/files"))?;
            let id = self.api().upload(path, sealed).await?;
            files.insert(item.id(), NewFile { id, key });
        }
        Ok(files)
    }
}

impl State {
    /// Whether other people are, or could be, in something of the account.
    fn owns_shared(&self) -> bool {
        self.spaces
            .values()
            .any(|held| held.is_shared() && held.info.role == RoleDto::Owner)
    }
}

#[cfg(test)]
mod tests {
    use std::iter::repeat_n;

    use crate::backup::{MAX_BYTES, MAX_INPUT_BYTES, check_backup_size, export_size};
    use crate::fault::Fault;

    #[test]
    fn backup_input_limit_includes_envelope_overhead() {
        assert!(check_backup_size(MAX_INPUT_BYTES).is_ok());
        let error = check_backup_size(MAX_INPUT_BYTES + 1).unwrap_err();
        assert_eq!(error.code(), "BACKUP_TOO_LARGE");
    }

    #[test]
    fn export_checks_selected_rows_and_file_counts_before_reading_the_files() {
        assert_eq!(export_size(100_000, 256, repeat_n(1, 256)).unwrap(), 256);
        for (rows, files, hint) in [
            (100_001, 0, "100,000 records"),
            (257, 257, "256 attachments"),
        ] {
            let sizes =
                (0..files).map(|_| -> u64 { panic!("over-limit selection read file sizes") });
            let Err(Fault::Refused(reply)) = export_size(rows, files, sizes) else {
                panic!("expected an actionable limit error");
            };
            assert_eq!(reply.status, 413);
            assert!(String::from_utf8(reply.body).unwrap().contains(hint));
        }
        let missing = export_size(1, 1, std::iter::empty()).unwrap_err();
        assert_eq!(missing.code(), "BACKUP_INCOMPLETE");
        let too_large = export_size(2, 2, [u64::MAX, MAX_BYTES].into_iter()).unwrap_err();
        assert_eq!(too_large.code(), "BACKUP_TOO_LARGE");
    }
}
