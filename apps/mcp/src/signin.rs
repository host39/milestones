use rsauth::base64url::{decode, encode};
use rsauth::opaque::Login;
use rsauth::vault::{Header, Keys, RecoveryKey, Secret, SlotKind, VaultError, unlock};
use serde_json::{Value, json};
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::profile::Account;
use crate::{Error, Http, Result};

pub struct SignedIn {
    pub token: Zeroizing<String>,
    pub account: Account,
    /// Opens a vault that unlocks with the password. It never leaves this process.
    pub export_key: Zeroizing<Vec<u8>>,
}

fn text(value: &Value) -> Result<&str> {
    value.as_str().ok_or(Error::Answer)
}

/// Signs in with OPAQUE, so the server never sees the password.
pub async fn sign_in(http: &Http, username: &str, password: &str) -> Result<SignedIn> {
    let wrong = |_| Error::refused("Wrong username or password.");
    let (login, request) = Login::start(password).map_err(wrong)?;
    let body = json!({"username": username, "credentialRequest": encode(&request)});
    let (_, started) = http
        .json("POST", "/api/auth/opaque/login/start", &body)
        .await?;
    let started = &started["data"];
    let response = decode(text(&started["credentialResponse"])?).ok_or(Error::Answer)?;
    let finished = login.finish(password, &response).map_err(wrong)?;
    let body = json!({
        "login": text(&started["login"])?,
        "credentialFinalization": encode(&finished.finalization),
    });
    let (status, session) = http
        .json("POST", "/api/auth/opaque/login/finish", &body)
        .await?;
    if status == 202 {
        return Err(Error::refused(
            "This account needs a second sign-in step, which milestones-mcp does not support.",
        ));
    }
    let session = &session["data"];
    let user = &session["user"];
    Ok(SignedIn {
        token: Zeroizing::new(text(&session["token"])?.to_owned()),
        account: Account {
            id: text(&user["id"])?
                .parse::<Uuid>()
                .map_err(|_| Error::Answer)?,
            name: text(&user["displayName"])?.to_owned(),
        },
        export_key: finished.export_key,
    })
}

/// The vault of the signed-in account.
pub async fn vault(http: &Http) -> Result<Header> {
    let (_, mut answer) = http.json("GET", "/api/auth/vault", &Value::Null).await?;
    serde_json::from_value(answer["data"].take()).map_err(|_| Error::Answer)
}

/// Tries every way to unlock of one kind. `seen` is the highest epoch that this computer knows.
pub fn open(
    header: &Header,
    kind: SlotKind,
    secret: &Secret<'_>,
    seen: Option<i64>,
) -> std::result::Result<Keys, VaultError> {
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

pub fn open_with_recovery(header: &Header, typed: &str, seen: Option<i64>) -> Result<Keys> {
    let key = RecoveryKey::parse(typed)?;
    let secret = Secret::RecoveryKey(&key);
    Ok(open(header, SlotKind::RecoveryKey, &secret, seen)?)
}
