use copilot_plugin::{read, read_secret, write, write_secret};
use milestones_client::{Engine, Fault, Me, Memory, Seen, unlock_slots};
use rsauth::base64url::{decode, encode};
use rsauth::opaque::Login;
use rsauth::vault::{Access, Header, Keys, RecoveryKey, Secret, SlotKind, VaultError};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use zeroize::Zeroizing;

use crate::host::{Host, Origin};

const PROFILE: &str = "session";
const VAULT: &str = "/api/auth/vault";

#[derive(Deserialize, Serialize)]
struct Profile {
    server: String,
    login: String,
    token: Zeroizing<String>,
    key: Option<Zeroizing<String>>,
}

#[derive(Default)]
pub struct Session {
    device: Option<Engine<Host>>,
    binding: Option<(String, String, Zeroizing<String>)>,
}

impl Session {
    pub async fn call(
        &mut self,
        origin: Origin,
        name: String,
        arguments: Value,
    ) -> Result<String, String> {
        let login = take_username().await?;
        let saved = read_secret(PROFILE).await?.map(Zeroizing::new);
        let saved = saved
            .as_ref()
            .and_then(|saved| serde_json::from_str::<Profile>(saved).ok());
        let saved = saved
            .filter(|saved| saved.server == origin.0 && saved.login.eq_ignore_ascii_case(&login));
        let entered = take_secret("password").await?;
        let (mut profile, password_key) = match entered {
            Some(password) => {
                self.clear();
                write_secret(PROFILE, None).await?;
                let signed = sign_in(&origin, &login, &password).await?;
                if let Some(previous) = saved {
                    let _ = origin
                        .json(
                            "POST",
                            "/api/auth/logout",
                            Some(&json!({})),
                            Some(&previous.token),
                        )
                        .await;
                }
                save(&signed.0).await?;
                (signed.0, Some(signed.1))
            }
            None => match saved {
                Some(saved) => (saved, None),
                None => {
                    self.clear();
                    write_secret(PROFILE, None).await?;
                    return Err(
                        "Enter your Milestones password in Copilot’s plugin settings.".to_owned(),
                    );
                }
            },
        };
        let typed = take_secret("passphrase").await?;
        let result = self.open(&origin, &mut profile, password_key, typed).await;
        match result {
            Ok(()) => {}
            Err(fault) => {
                self.clear();
                if fault.code() == "UNAUTHORIZED" || fault.code() == "ENCRYPTION_STARTED_OVER" {
                    write_secret(PROFILE, None).await?;
                }
                return Err(advice(&fault));
            }
        }
        let device = self
            .device
            .as_ref()
            .ok_or("Unlock Milestones in Copilot’s plugin settings.")?;
        crate::tools::read(device, name, arguments).await
    }

    fn clear(&mut self) {
        self.device = None;
        self.binding = None;
    }

    async fn open(
        &mut self,
        origin: &Origin,
        profile: &mut Profile,
        password_key: Option<Zeroizing<Vec<u8>>>,
        typed: Option<Zeroizing<String>>,
    ) -> Result<(), Fault> {
        if typed.is_none()
            && let Some((server, login, token)) = &self.binding
            && server == &profile.server
            && login == &profile.login
            && token == &profile.token
            && let Some(device) = &self.device
        {
            return device.sync().await;
        }
        self.clear();
        let place = Memory::place(&origin.0, &profile.login);
        let memory_key = format!("seen-{place}");
        let remembered = read(&memory_key).await.map_err(|_| Fault::Offline)?;
        let seen: Option<Seen> = remembered
            .as_deref()
            .map(serde_json::from_str)
            .transpose()?;
        let me = current(origin, &profile.token).await?;
        let host = || Host {
            account: me.id,
            origin: origin.clone(),
            token: profile.token.clone(),
            memory_key: memory_key.clone(),
        };
        let device = if let Some(typed) = typed {
            let header = header(origin, &profile.token).await?;
            if header.access() != Access::OnlyMyDevices {
                return Err(VaultError::Unproven.into());
            }
            let epoch = seen.as_ref().and_then(|seen| seen.memory.seen());
            let keys = RecoveryKey::parse(&typed)
                .and_then(|recovery| {
                    unlock_slots(
                        &header,
                        SlotKind::RecoveryKey,
                        &Secret::RecoveryKey(&recovery),
                        epoch,
                    )
                })
                .or_else(|_| {
                    unlock_slots(
                        &header,
                        SlotKind::Passphrase,
                        &Secret::Passphrase(&typed),
                        epoch,
                    )
                })?;
            Engine::open_planning(host(), me, keys, seen).await?
        } else {
            let keys = profile
                .key
                .as_ref()
                .map(|keys| Keys::import(keys))
                .transpose()?;
            match Engine::connect_planning(host(), me.clone(), keys, seen.clone()).await {
                Err(fault) if fault.code() == "ENCRYPTION_LOCKED" && password_key.is_some() => {
                    let header = header(origin, &profile.token).await?;
                    let epoch = seen.as_ref().and_then(|seen| seen.memory.seen());
                    let export_key = password_key.as_ref().expect("checked above");
                    let keys = unlock_slots(
                        &header,
                        SlotKind::Password,
                        &Secret::Password(export_key),
                        epoch,
                    )?;
                    Engine::open_planning(host(), me, keys, seen).await?
                }
                result => result?,
            }
        };
        profile.key = Some(device.keys().await.export());
        save(profile).await.map_err(|_| Fault::Offline)?;
        self.binding = Some((
            profile.server.clone(),
            profile.login.clone(),
            profile.token.clone(),
        ));
        self.device = Some(device);
        Ok(())
    }
}

async fn take_username() -> Result<String, String> {
    let username = read_secret("username").await?.unwrap_or_default();
    let username = username.trim();
    if username.is_empty() || username.len() > 256 {
        return Err("Enter your Milestones username in Copilot’s plugin settings.".to_owned());
    }
    Ok(username.to_owned())
}

async fn take_secret(name: &str) -> Result<Option<Zeroizing<String>>, String> {
    let secret = read_secret(name)
        .await?
        .map(Zeroizing::new)
        .filter(|text| !text.is_empty());
    if secret.is_some() {
        write_secret(name, None).await?;
    }
    Ok(secret)
}

async fn save(profile: &Profile) -> Result<(), String> {
    let secret =
        Zeroizing::new(serde_json::to_string(profile).map_err(|_| "Could not save your session.")?);
    write_secret(PROFILE, Some(&secret)).await
}

async fn signed_value(origin: &Origin, path: &str, token: &str) -> Result<Value, Fault> {
    let reply = origin
        .send(
            milestones_client::Call {
                method: "GET".to_owned(),
                path: path.to_owned(),
                headers: Vec::new(),
                payload: milestones_client::Payload::Empty,
            },
            Some(token),
            None,
        )
        .await
        .ok_or(Fault::Offline)?;
    if !reply.is_success() {
        return Err(Fault::Refused(reply));
    }
    let body: Value = serde_json::from_slice(&reply.body)?;
    Ok(body["data"].clone())
}

async fn current(origin: &Origin, token: &str) -> Result<Me, Fault> {
    let user = signed_value(origin, "/api/auth/me", token).await?;
    if user["pending"].as_bool() != Some(false) || user["disabled"].as_bool() != Some(false) {
        return Err(Fault::Answer("This account cannot sign in.".to_owned()));
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct User {
        id: uuid::Uuid,
        display_name: String,
        username: String,
    }
    let user: User = serde_json::from_value(user)?;
    Ok(Me {
        id: user.id,
        name: user.display_name,
        username: user.username,
    })
}

async fn header(origin: &Origin, token: &str) -> Result<Header, Fault> {
    Ok(serde_json::from_value(
        signed_value(origin, VAULT, token).await?,
    )?)
}

async fn sign_in(
    origin: &Origin,
    username: &str,
    password: &str,
) -> Result<(Profile, Zeroizing<Vec<u8>>), String> {
    let device_key = format!("device-{}", Memory::place(&origin.0, username));
    let device = read(&device_key).await?;
    let wrong = |_| "Check your Milestones username and password.".to_owned();
    let (login, request) = Login::start(password).map_err(wrong)?;
    let start = origin
        .json(
            "POST",
            "/api/auth/opaque/login/start",
            Some(&json!({
                "username": username, "credentialRequest": encode(&request), "device": device,
            })),
            None,
        )
        .await?;
    let text = |value: &Value| {
        value
            .as_str()
            .map(str::to_owned)
            .ok_or("Milestones returned an invalid answer.")
    };
    let response = decode(&text(&start["credentialResponse"])?)
        .ok_or("Milestones returned an invalid answer.")?;
    let finished = login.finish(password, &response).map_err(wrong)?;
    let signed = origin
        .json(
            "POST",
            "/api/auth/opaque/login/finish",
            Some(&json!({
                "login": text(&start["login"])?,
                "credentialFinalization": encode(&finished.finalization),
                "serverProof": rsauth::bind_to_server(&origin.0, &encode(&finished.session_key)),
            })),
            None,
        )
        .await?;
    if let Some(device) = signed["device"].as_str() {
        write(&device_key, Some(device)).await?;
    }
    Ok((
        Profile {
            server: origin.0.clone(),
            login: username.to_owned(),
            token: Zeroizing::new(text(&signed["token"])?),
            key: None,
        },
        finished.export_key,
    ))
}

fn advice(fault: &Fault) -> String {
    match fault.code().as_str() {
        "UNAUTHORIZED" => "Your Milestones session ended. Enter your password in Copilot’s plugin settings.",
        "WRONG_SECRET" | "STALE_PASSWORD" | "ENCRYPTION_LOCKED" | "ONLY_MY_DEVICES" =>
            "Unlock Milestones with a passphrase or recovery key in Copilot’s plugin settings.",
        "ENCRYPTION_ROLLBACK" | "ENCRYPTION_UNPROVEN" | "ENCRYPTION_STARTED_OVER" =>
            "This device could not verify the current Milestones vault. Review it in Milestones before using this plugin.",
        "SERVER_KEY_LOST" =>
            "The server lost its vault key. Repair server access from a device that can still open Milestones.",
        "OFFLINE" => "Milestones could not be reached or the device could not save its vault memory.",
        _ => "Milestones could not open this account. Check it in the Milestones app.",
    }.to_owned()
}
