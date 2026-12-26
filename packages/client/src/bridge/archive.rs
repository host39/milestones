//! Android's document picker passes an anonymous app-owned file through the native bridge.

use std::fs::{File, OpenOptions};
use std::io::{Read, Write};

use milestones_contracts::ExportRequest;
use milestones_core::DomainError;
use uuid::Uuid;

use crate::{BackupChoice, Fault, check_backup_size};

fn unavailable(error: std::io::Error) -> Fault {
    DomainError::internal("android.backup.file.failed", error).into()
}

fn descriptor(file: i32) -> Result<String, Fault> {
    if file < 0 {
        return Err(DomainError::validation("The backup file could not be opened.").into());
    }
    Ok(format!("/proc/self/fd/{file}"))
}

pub(super) fn read(file: i32) -> Result<Vec<u8>, Fault> {
    let input = File::open(descriptor(file)?).map_err(unavailable)?;
    let size = input.metadata().map_err(unavailable)?.len();
    check_backup_size(size)?;
    let mut archive = Vec::with_capacity(size as usize);
    input
        .take(size + 1)
        .read_to_end(&mut archive)
        .map_err(unavailable)?;
    if archive.len() as u64 != size {
        return Err(DomainError::validation("The backup file changed.").into());
    }
    Ok(archive)
}

pub(super) fn output(file: i32) -> Result<File, Fault> {
    OpenOptions::new()
        .write(true)
        .truncate(true)
        .open(descriptor(file)?)
        .map_err(unavailable)
}

pub(super) fn write(mut output: File, archive: &[u8]) -> Result<(), Fault> {
    output.write_all(archive).map_err(unavailable)
}

pub(super) fn choice(selection: ExportRequest) -> Result<BackupChoice, Fault> {
    let projects = selection
        .project_ids
        .map(|ids| {
            ids.iter()
                .map(|id| id.parse::<Uuid>())
                .collect::<Result<_, _>>()
        })
        .transpose()
        .map_err(|_| DomainError::validation("Choose valid projects."))?;
    Ok(BackupChoice {
        projects,
        include_attachments: selection.include_attachments.unwrap_or(true),
    })
}
