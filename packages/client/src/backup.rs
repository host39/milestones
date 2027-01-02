//! Backups of an encrypted account. The server cannot read one, so the device writes and restores
//! the same archives (`packages/backup`), and nothing of them reaches the server unsealed.

use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io::{Cursor, Write};

use milestones_backup::protected::{SecretString, decrypt, encryptor, password as accept};
use milestones_backup::{Files, Preview, PreviewError, Writer, merge};
use milestones_contracts::BackupPreviewDto;
use milestones_contracts::sealed::{
    BackupCollisionRequest, BackupReplacementDto, BackupTransferDto, SpacePositionDto,
};
use milestones_core::domains::sealed::RecordKind;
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

#[derive(Clone, Copy, Eq, PartialEq)]
enum BackupWriter {
    Account,
    Assistant,
}

/// A locally authorized backup and the scope under which it was exported.
pub struct AssistantBackup {
    pub file: Vec<u8>,
    pub projects: Vec<Uuid>,
    pub include_attachments: bool,
}

/// Checks the bytes stored in a local backup file without querying the account or changing it.
pub fn check_saved_backup(
    file: Vec<u8>,
    password: Option<String>,
    owner: Uuid,
) -> Result<(BackupPreviewDto, bool), Fault> {
    let archive = open(file, password)?;
    if archive.len() as u64 > MAX_BYTES {
        return Err(too_large());
    }
    let (preview, _) = merge::plan(Cursor::new(&archive[..]), owner, |_, _| Ok(None))?;
    let full = preview.full_digest.is_some();
    Ok((summary(preview, None, None), full))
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
        "A device can handle backups of up to 512 MiB. Try exporting without \
         attachments.",
        "BACKUP_TOO_LARGE",
    )
}

fn export_limit(code: &str, message: &str) -> Fault {
    Fault::Refused(Reply::error(413, message.to_owned(), code))
}

fn invalid_export(error: PreviewError) -> Fault {
    if error == PreviewError::Limit {
        let (_, _, message) = error
            .explain()
            .expect("an archive limit has an explanation");
        return export_limit("BACKUP_FORMAT_LIMIT", message);
    }
    tracing::error!(?error, "client.backup.incomplete");
    Fault::rule(
        "Some of your data cannot be read, so a backup would be incomplete.",
        "BACKUP_INCOMPLETE",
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
    if rows > MAX_BACKUP_ROWS {
        return Err(export_limit(
            "BACKUP_ROW_LIMIT",
            "This backup includes more than 100,000 records.",
        ));
    }
    if attachments > MAX_BACKUP_ATTACHMENTS {
        return Err(export_limit(
            "BACKUP_ATTACHMENT_LIMIT",
            "This backup includes more than 256 attachments. Export without attachments.",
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
fn fingerprint(
    state: &State,
    preview: &Preview,
    position: &BackupReplacementDto,
) -> Option<String> {
    let digest = preview.full_digest.as_ref()?;
    let hash = Sha256::new()
        .chain_update(b"milestones-backup-replacement")
        .chain_update(state.account.as_bytes())
        .chain_update(serde_json::to_vec(position).ok()?)
        .chain_update(digest.as_bytes())
        .chain_update(preview.created_at.as_bytes())
        .finalize();
    Some(hex::encode(hash))
}

fn transfer_fingerprint(state: &State, archive: &[u8], sources: &BTreeSet<Uuid>) -> Option<String> {
    if sources.is_empty() {
        return None;
    }
    let mut hash = Sha256::new()
        .chain_update(b"milestones-backup-transfer")
        .chain_update(state.account.as_bytes())
        .chain_update(state.account_history().ok()?.as_bytes())
        .chain_update(Sha256::digest(archive));
    let mut spaces: Vec<_> = state
        .spaces
        .values()
        .filter(|space| space.info.owner.id == state.account)
        .collect();
    spaces.sort_unstable_by_key(|space| space.info.id);
    hash.update((spaces.len() as u64).to_be_bytes());
    for space in spaces {
        hash.update(space.info.id.as_bytes());
        hash.update(space.info.history.as_bytes());
        hash.update(space.info.seq.to_be_bytes());
    }
    for id in sources {
        hash.update(id.as_bytes());
    }
    Some(hex::encode(hash.finalize()))
}

fn transfer_changed() -> Fault {
    Fault::rule(
        "The backup or the available record IDs changed. Preview the backup again.",
        "BACKUP_CONFLICT",
    )
}

fn summary(
    preview: Preview,
    replacement_token: Option<String>,
    transfer_token: Option<String>,
) -> BackupPreviewDto {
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
        transfer_token,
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
        let (file, _) = self.back_up_with_omissions(choice, password).await?;
        Ok(file)
    }

    pub async fn back_up_with_omissions(
        &self,
        choice: &BackupChoice,
        password: Option<String>,
    ) -> Result<(Vec<u8>, Option<Vec<String>>), Fault> {
        let mut state = self.lock().await;
        self.update(&mut state).await?;
        let backup = self.backup_data(&state, choice)?;
        self.write_backup(state, choice, password, backup, BackupWriter::Account)
            .await
    }

    fn backup_data(
        &self,
        state: &State,
        choice: &BackupChoice,
    ) -> Result<milestones_device::Backup, Fault> {
        let mut missing: BTreeSet<_> = state.backup_omissions().collect();
        let mut backup = if let Some(projects) = &choice.projects {
            self.store
                .back_up(self.account(), Some(projects), choice.include_attachments)?
        } else {
            for (work, project) in self.store.orphaned_work(self.account()) {
                if !missing.contains(&(RecordKind::Project, project)) {
                    return Err(Fault::rule(
                        "Some tasks have no readable project. A full backup would omit them.",
                        "BACKUP_INCOMPLETE",
                    ));
                }
                missing.insert((RecordKind::Work, work));
            }
            self.store.back_up_with_unreadable_work(
                self.account(),
                choice.include_attachments,
                &missing,
            )?
        };
        backup.omissions.extend(missing);
        Ok(backup)
    }

    pub async fn back_up_for_assistant(
        &self,
        allowed: Option<&[Uuid]>,
        include_attachments: bool,
        password: Option<String>,
    ) -> Result<AssistantBackup, Fault> {
        let mut state = self.lock().await;
        self.update(&mut state).await?;
        if !self.assistant_backup_scope_is_known(&state, allowed) {
            return Err(Fault::rule(
                "Saving a backup requires access to the whole account.",
                "FULL_ACCOUNT_REQUIRED",
            ));
        }
        let projects = self.assistant_projects();
        let choice = BackupChoice {
            projects: None,
            include_attachments,
        };
        let backup = self.backup_data(&state, &choice)?;
        let (file, _) = self
            .write_backup(state, &choice, password, backup, BackupWriter::Assistant)
            .await?;
        Ok(AssistantBackup {
            file,
            projects,
            include_attachments,
        })
    }

    pub async fn can_back_up_for_assistant(&self, allowed: Option<&[Uuid]>) -> bool {
        let state = self.lock().await;
        self.assistant_backup_scope_is_known(&state, allowed)
    }

    fn assistant_backup_scope_is_known(&self, state: &State, allowed: Option<&[Uuid]>) -> bool {
        // An unreadable project can hide a change to its Assistant exclusion.
        allowed.is_none()
            && !self.store.has_assistant_excluded_projects(self.account())
            && !state
                .backup_omissions()
                .any(|(kind, _)| kind == RecordKind::Project)
    }

    /// Rechecks the current project grant before publishing or reading a local backup summary.
    pub async fn current_backup_scope(
        &self,
        allowed: Option<&[Uuid]>,
    ) -> Result<(Vec<Uuid>, bool), Fault> {
        let mut state = self.lock().await;
        self.update(&mut state).await?;
        let covers_account = self.assistant_backup_scope_is_known(&state, allowed);
        let projects = if covers_account {
            self.assistant_projects()
        } else {
            Vec::new()
        };
        Ok((projects, covers_account))
    }

    async fn write_backup(
        &self,
        state: futures_util::lock::MutexGuard<'_, State>,
        choice: &BackupChoice,
        password: Option<String>,
        backup: milestones_device::Backup,
        mode: BackupWriter,
    ) -> Result<(Vec<u8>, Option<Vec<String>>), Fault> {
        let size = export_size(
            backup.rows.values().map(Vec::len).sum(),
            backup.rows.get("attachments").map_or(0, Vec::len),
            backup.files.iter().map(|item| item.byte_size()),
        )?;
        let mut rows = backup.rows;
        let attachments = rows.remove("attachments").unwrap_or_default();
        let mut writer = Writer::new(Cursor::new(Vec::with_capacity(size as usize)));
        for (kind, id) in backup.omissions {
            writer.omit(kind, id);
        }
        for (item, row) in backup.files.iter().zip(attachments) {
            let file = match self.read_attachment(item).await {
                Err(error)
                    if matches!(&error, Fault::Refused(reply)
                        if reply.status == 422 && reply.code() == Some("FILE_MISSING"))
                        || (mode == BackupWriter::Assistant
                            && matches!(error.code().as_str(), "FILE_MISSING" | "NOT_FOUND")) =>
                {
                    writer.omit(RecordKind::Attachment, item.id());
                    continue;
                }
                result => result?,
            };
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
        let (preview, _) = merge::plan(Cursor::new(&archive[..]), self.account(), |_, _| Ok(None))
            .map_err(invalid_export)?;
        let file = match password {
            Some(password) => protect(&archive, password)?,
            None => archive,
        };
        Ok((file, preview.omissions))
    }

    /// Checks a backup and counts what is in it. `password` is for an encrypted one.
    pub async fn preview_backup(
        &self,
        file: Vec<u8>,
        password: Option<String>,
    ) -> Result<BackupPreviewDto, Fault> {
        let archive = open(file, password)?;
        let (preview, plan) =
            merge::plan(Cursor::new(&archive[..]), self.account(), |_, _| Ok(None))?;
        let mut state = self.lock().await;
        self.update(&mut state).await?;
        let sources = self.foreign_ids(&plan).await?;
        let transfer = (!plan.records().any(|(_, record)| {
            !sources.contains(&record.id()) && self.store.is_taken(record.id())
        }))
        .then(|| transfer_fingerprint(&state, &archive, &sources))
        .flatten();
        let replacement = if preview.full_digest.is_some() {
            let position = self.replacement_position(&state).await?;
            fingerprint(&state, &preview, &position)
        } else {
            None
        };
        Ok(summary(preview, replacement, transfer))
    }

    /// Adds the records of a backup to the account. With the `replacement` of its preview, they
    /// take the place of everything the account has.
    pub async fn restore_backup(
        &self,
        file: Vec<u8>,
        password: Option<String>,
        replacement: Option<String>,
    ) -> Result<BackupPreviewDto, Fault> {
        self.restore(file, password, replacement, None).await
    }

    /// Merges a backup after confirming that only its occupied foreign IDs change.
    pub async fn transfer_backup(
        &self,
        file: Vec<u8>,
        password: Option<String>,
        transfer: String,
    ) -> Result<BackupPreviewDto, Fault> {
        self.restore(file, password, None, Some(transfer)).await
    }

    async fn restore(
        &self,
        file: Vec<u8>,
        password: Option<String>,
        replacement: Option<String>,
        transfer: Option<String>,
    ) -> Result<BackupPreviewDto, Fault> {
        let archive = open(file, password)?;
        let (preview, plan) =
            merge::plan(Cursor::new(&archive[..]), self.account(), |_, _| Ok(None))?;
        let mut state = self.lock().await;
        self.update(&mut state).await?;
        if let Some(token) = replacement {
            if preview.full_digest.is_none() {
                return Err(Fault::rule(
                    "Replacement requires a full account backup with attachments.",
                    "FULL_BACKUP_REQUIRED",
                ));
            }
            let position = self.replacement_position(&state).await?;
            if Some(token) != fingerprint(&state, &preview, &position) {
                return Err(changed());
            }
            let files = self
                .upload_files(&state, &archive, &plan, &HashMap::new())
                .await?;
            self.store.restore(&plan, &files, true, false)?;
            if let Err(fault) = state
                .replace_snapshot(&self.api(), &self.store, position)
                .await
            {
                self.store.revert();
                state.distrust(&fault);
                return Err(fault);
            }
            self.update(&mut state).await?;
            return Ok(summary(preview, None, None));
        }
        let (plan, originals, transfer) = if let Some(token) = transfer {
            let sources = self.foreign_ids(&plan).await?;
            if Some(token) != transfer_fingerprint(&state, &archive, &sources) {
                return Err(transfer_changed());
            }
            let names = sources
                .iter()
                .map(|&id| (id, Uuid::now_v7()))
                .collect::<BTreeMap<_, _>>();
            let plan = plan.reassign(&names).ok_or_else(transfer_changed)?;
            let transfer = BackupTransferDto {
                sources: sources.into_iter().collect(),
                destinations: plan.records().map(|(_, record)| record.id()).collect(),
            };
            let originals = names.into_iter().map(|(old, new)| (new, old)).collect();
            (plan, originals, Some(transfer))
        } else {
            (plan, HashMap::new(), None)
        };
        if plan
            .records()
            .any(|(_, record)| self.store.is_taken(record.id()))
        {
            // Before any file is uploaded.
            return Err(Fault::rule(
                "The backup overlaps existing records. No records were imported.",
                "BACKUP_CONFLICT",
            ));
        }
        let files = self
            .upload_files(&state, &archive, &plan, &originals)
            .await?;
        let is_first = Cell::new(true);
        let upload = transfer.as_ref().map_or(Upload::Backup, Upload::Transfer);
        self.commit_in(&mut state, upload, async |_| {
            // Another device was faster, and the person has not seen what it did.
            if !is_first.replace(false) && transfer.is_some() {
                return Err(transfer_changed());
            }
            Ok(self
                .store
                .restore(&plan, &files, false, transfer.is_some())?)
        })
        .await?;
        Ok(summary(preview, None, None))
    }

    async fn replacement_position(&self, state: &State) -> Result<BackupReplacementDto, Fault> {
        let remote: BackupReplacementDto =
            self.api().get(format!("{SEALED}/backup-position")).await?;
        state.check_replacement_groups(&remote)?;
        let mut own: Vec<_> = state
            .spaces
            .values()
            .filter(|space| space.info.owner.id == state.account)
            .map(|space| SpacePositionDto {
                id: space.info.id,
                history: space.info.history,
                seq: space.info.seq,
            })
            .collect();
        own.sort_by_key(|position| position.id);
        if remote.key_id != state.ring.current.kid().to_string() || remote.spaces != own {
            return Err(changed());
        }
        Ok(remote)
    }

    async fn foreign_ids(&self, plan: &MergePlan) -> Result<BTreeSet<Uuid>, Fault> {
        let ids = plan
            .records()
            .map(|(_, record)| record.id())
            .collect::<Vec<_>>();
        if ids.is_empty() {
            return Ok(BTreeSet::new());
        }
        let reply = self
            .api()
            .send(
                "POST",
                format!("{SEALED}/backup-collisions"),
                &BackupCollisionRequest { ids: ids.clone() },
            )
            .await?;
        let result = serde_json::from_slice::<milestones_contracts::DetailsResponse<Vec<Uuid>>>(
            &reply.body,
        )?
        .data;
        if result.windows(2).any(|pair| pair[0] >= pair[1])
            || result.iter().any(|id| ids.binary_search(id).is_err())
        {
            return Err(Fault::Answer(
                "the backup collision reply contains unexpected IDs".to_owned(),
            ));
        }
        Ok(result.into_iter().collect())
    }

    async fn upload_files(
        &self,
        state: &State,
        archive: &[u8],
        plan: &MergePlan,
        originals: &HashMap<Uuid, Uuid>,
    ) -> Result<HashMap<Uuid, NewFile>, Fault> {
        let mut content = Files::open(Cursor::new(archive))?;
        let mut files = HashMap::new();
        for (_, item) in &plan.data().attachments {
            let id = item.id();
            let original = originals.get(&id).copied().unwrap_or(id);
            let (key, sealed) = seal_file(id, &content.read_as(original, item)?)?;
            let space = self.account();
            let path = state.observed_path(&format!("{SEALED}/spaces/{space}/files"))?;
            let id = self.api().upload(path, sealed).await?;
            files.insert(item.id(), NewFile { id, key });
        }
        Ok(files)
    }
}

#[cfg(test)]
mod tests {
    use std::iter::repeat_n;

    use milestones_backup::PreviewError;

    use crate::backup::{
        MAX_BYTES, MAX_INPUT_BYTES, check_backup_size, export_size, invalid_export,
    };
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
        for (rows, files, code, hint) in [
            (100_001, 0, "BACKUP_ROW_LIMIT", "100,000 records"),
            (257, 257, "BACKUP_ATTACHMENT_LIMIT", "256 attachments"),
        ] {
            let sizes =
                (0..files).map(|_| -> u64 { panic!("over-limit selection read file sizes") });
            let Err(Fault::Refused(reply)) = export_size(rows, files, sizes) else {
                panic!("expected an actionable limit error");
            };
            assert_eq!(reply.status, 413);
            assert_eq!(reply.code(), Some(code));
            assert!(String::from_utf8(reply.body).unwrap().contains(hint));
        }
        let missing = export_size(1, 1, std::iter::empty()).unwrap_err();
        assert_eq!(missing.code(), "BACKUP_INCOMPLETE");
        let too_large = export_size(2, 2, [u64::MAX, MAX_BYTES].into_iter()).unwrap_err();
        assert_eq!(too_large.code(), "BACKUP_TOO_LARGE");
    }

    #[test]
    fn generated_archive_limits_have_a_distinct_code_and_keep_the_existing_message() {
        let Fault::Refused(export) = invalid_export(PreviewError::Limit) else {
            panic!("expected a generated archive limit");
        };
        let Fault::Refused(import) = Fault::from(PreviewError::Limit) else {
            panic!("expected an imported archive limit");
        };
        assert_eq!(export.status, import.status);
        assert_eq!(export.status, 413);
        assert_eq!(export.code(), Some("BACKUP_FORMAT_LIMIT"));
        assert_eq!(import.code(), Some("PAYLOAD_TOO_LARGE"));
        let export: serde_json::Value = serde_json::from_slice(&export.body).unwrap();
        let import: serde_json::Value = serde_json::from_slice(&import.body).unwrap();
        assert_eq!(export["error"], import["error"]);
        assert_eq!(
            invalid_export(PreviewError::Data).code(),
            "BACKUP_INCOMPLETE"
        );
    }
}
