//! Archives under a password: binary age files with a passphrase.

use std::io::{self, BufReader, Read, Seek, Write};
use std::iter;

use age::scrypt::{Identity, Recipient};
use age::secrecy::ExposeSecret;
use age::{Decryptor, Encryptor};

pub use age::secrecy::SecretString;

use crate::{MAX_BYTES, PreviewError};

// Match Taskies' fixed age passphrase cost (N = 2^18, 256 MiB).
pub const WORK_FACTOR: u8 = 18;

/// `None` unless it has 1 to 1024 characters.
pub fn password(value: String) -> Option<SecretString> {
    let password = SecretString::from(value);
    let length = password.expose_secret().chars().count();
    (1..=1024).contains(&length).then_some(password)
}

/// Derives the key, which takes a moment. Finish the writer it wraps the output in.
pub fn encryptor(password: SecretString) -> io::Result<Encryptor> {
    let mut recipient = Recipient::new(password);
    recipient.set_work_factor(WORK_FACTOR);
    Encryptor::with_recipients(iter::once(&recipient as &dyn age::Recipient))
        .map_err(|_| io::Error::other("Backup encryption failed"))
}

/// Nothing in `output` counts before this succeeds. `is_stopped` ends it early.
pub fn decrypt(
    mut input: impl Read + Seek,
    password: SecretString,
    output: &mut impl Write,
    is_stopped: impl Fn() -> bool,
) -> Result<(), PreviewError> {
    let unreadable = || PreviewError::Password;
    // age reads a header line at a time. Check the complete header and nonce
    // through a bounded reader first, then rewind this immutable input.
    let header = Decryptor::new_buffered(BufReader::new((&mut input).take(8192)))
        .map_err(|_| unreadable())?;
    if !header.is_scrypt() || is_stopped() {
        return Err(unreadable());
    }
    drop(header);
    input.rewind().map_err(|_| PreviewError::Storage)?;
    let decryptor = Decryptor::new_buffered(BufReader::new(input)).map_err(|_| unreadable())?;
    let mut identity = Identity::new(password);
    identity.set_max_work_factor(WORK_FACTOR);
    let mut plain = decryptor
        .decrypt(iter::once(&identity as &dyn age::Identity))
        .map_err(|_| unreadable())?;
    drop(identity);
    let mut remaining = MAX_BYTES;
    let mut buffer = [0; 64 * 1024];
    loop {
        if is_stopped() {
            return Err(unreadable());
        }
        let count = plain.read(&mut buffer).map_err(|_| unreadable())?;
        if count == 0 {
            return Ok(());
        }
        remaining = remaining
            .checked_sub(count as u64)
            .ok_or(PreviewError::Limit)?;
        output
            .write_all(&buffer[..count])
            .map_err(|_| PreviewError::Storage)?;
    }
}
