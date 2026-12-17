//! A single blocking worker owns the open archive and the encryption slot.
//! It never publishes an encrypted artifact or hands the password to a job.
use std::io::{self, Read, Write};
use std::iter;
use std::time::Duration;

use age::Encryptor;
use age::scrypt::Recipient;
use age::secrecy::{ExposeSecret, SecretString};
use axum::body::Body;
use axum::http::StatusCode;
use futures_util::stream;
use milestones_core::DomainError;
use milestones_middleware::HttpError;
use tokio::runtime::Handle;
use tokio::sync::{Semaphore, SemaphorePermit, mpsc, oneshot};
use tokio::time::timeout;

// Match Taskies' fixed age passphrase cost (N = 2^18, 256 MiB).
pub(super) const WORK_FACTOR: u8 = 18;
static SLOT: Semaphore = Semaphore::const_new(1);
const CHUNK: usize = 64 * 1024;

pub(super) fn password(value: String) -> Result<SecretString, HttpError> {
    let password = SecretString::from(value);
    if !(1..=1024).contains(&password.expose_secret().chars().count()) {
        return Err(
            DomainError::validation("Enter a backup password of 1 to 1024 characters.")
                .with_field("password")
                .into(),
        );
    }
    Ok(password)
}

pub(super) fn acquire() -> Result<SemaphorePermit<'static>, HttpError> {
    SLOT.try_acquire().map_err(|_| HttpError::Status {
        status: StatusCode::TOO_MANY_REQUESTS,
        code: "BACKUP_ENCRYPTION_BUSY",
        message: "Another encrypted backup operation is in progress. Try again later.",
    })
}

struct Output(mpsc::Sender<Vec<u8>>);

impl Write for Output {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.is_empty() {
            return Ok(0);
        }
        let n = bytes.len().min(CHUNK);
        // A dropped receiver wakes the worker immediately. Also bound how
        // long a connected client can leave the response unpolled.
        Handle::current().block_on(async {
            timeout(Duration::from_secs(30), self.0.send(bytes[..n].to_vec()))
                .await
                .map_err(|_| io::ErrorKind::TimedOut)?
                .map_err(|_| io::ErrorKind::BrokenPipe)
        })?;
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn encrypt(
    file: std::fs::File,
    size: u64,
    password: SecretString,
    output: Output,
    ready: oneshot::Sender<()>,
) -> io::Result<()> {
    if ready.is_closed() {
        return Err(io::ErrorKind::BrokenPipe.into());
    }
    let mut recipient = Recipient::new(password);
    recipient.set_work_factor(WORK_FACTOR);
    let encryptor = Encryptor::with_recipients(iter::once(&recipient as &dyn age::Recipient))
        .map_err(|_| io::Error::other("Backup encryption failed"))?;
    drop(recipient);
    ready.send(()).map_err(|_| io::ErrorKind::BrokenPipe)?;
    let mut writer = encryptor.wrap_output(output)?;
    if io::copy(&mut file.take(size), &mut writer)? != size {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    writer.finish()?;
    Ok(())
}

pub(super) async fn download(
    file: tokio::fs::File,
    size: u64,
    password: SecretString,
) -> Result<Body, HttpError> {
    let permit = acquire()?;
    let file = file.into_std().await;
    let (tx, rx) = mpsc::channel(2);
    let (ready, started) = oneshot::channel();
    let worker = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        encrypt(file, size, password, Output(tx), ready)
    });
    started.await.map_err(|_| {
        DomainError::internal("api.backups.encryption.failed", "Backup encryption failed")
    })?;
    let chunks = stream::try_unfold((rx, worker), |(mut rx, worker)| async move {
        if let Some(chunk) = rx.recv().await {
            return Ok::<_, io::Error>(Some((chunk, (rx, worker))));
        }
        // A read, write or finish failure must abort the HTTP body.
        worker
            .await
            .map_err(|_| io::Error::other("Backup worker failed"))??;
        Ok(None)
    });
    Ok(Body::from_stream(chunks))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn dropping_a_full_channel_stops_the_writer() {
        let (tx, mut rx) = mpsc::channel(1);
        let task = tokio::task::spawn_blocking(move || Output(tx).write_all(&vec![0; CHUNK * 4]));
        assert_eq!(rx.recv().await.unwrap().len(), CHUNK);
        drop(rx);
        let result = timeout(Duration::from_secs(2), task)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::BrokenPipe);
    }
}
