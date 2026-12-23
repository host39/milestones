use std::time::Instant;

use milestones_client::{Call, Me, Payload, Server};
use milestones_tools::Limiter;
use milestones_tools::rpc::{Message, Request, RpcError, respond_without_records};
use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use uuid::Uuid;

use crate::{Changes, Device, Error, Http, Location, Profile, Result};

/// Answers the messages of one AI client.
pub struct Bridge {
    location: Location,
    changes: Changes,
    limiter: Limiter,
    /// The opened account, and the sign-in it was opened with.
    device: Option<(Profile, Device<Http>)>,
}

impl Bridge {
    pub fn new(location: Location, changes: Changes) -> Self {
        Self {
            location,
            changes,
            limiter: Limiter::default(),
            device: None,
        }
    }

    /// One JSON message per line, until the client closes its end.
    pub async fn run(mut self) -> Result<()> {
        let mut lines = BufReader::new(tokio::io::stdin()).lines();
        let mut output = tokio::io::stdout();
        while let Some(line) = lines.next_line().await? {
            if line.trim().is_empty() {
                continue;
            }
            if let Some(answer) = self.message(&line).await {
                output.write_all(format!("{answer}\n").as_bytes()).await?;
                output.flush().await?;
            }
        }
        Ok(())
    }

    /// The answer to a message, if it needs one.
    pub async fn message(&mut self, line: &str) -> Option<Value> {
        let message = serde_json::from_str(line).map_err(|_| RpcError::parse());
        let request = match message.and_then(Message::read) {
            Ok(Message::Request(request)) => request,
            Ok(Message::Notification) => return None,
            Err(error) => return Some(error.response(&Value::Null)),
        };
        let id = request.id().clone();
        let answer = self.answer(request, line).await;
        Some(answer.unwrap_or_else(|error| RpcError::failed(&error.to_string()).response(&id)))
    }

    async fn answer(&mut self, request: Request, line: &str) -> Result<Value> {
        if !request.needs_records() {
            return Ok(respond_without_records(request));
        }
        // Read each time, so that locking and signing out work at once.
        let mut profile = self.location.load()?.ok_or(Error::SignedOut)?;
        let token = profile.token.clone().ok_or(Error::SignedOut)?;
        if !profile.encrypted {
            self.device = None;
            return pass_on(&Http::new(&profile.server, Some(&token))?, line).await;
        }
        if self.limiter.admit(Uuid::nil(), Instant::now()).is_err() {
            return Err(Error::refused("Too many calls. Wait a minute."));
        }
        let device = match self.device.take() {
            Some((opened, device)) if opened == profile => device,
            _ => self.open(&mut profile, &token).await?,
        };
        let (_, device) = self.device.insert((profile, device));
        device.answer(request).await
    }

    async fn open(&self, profile: &mut Profile, token: &str) -> Result<Device<Http>> {
        let keys = profile.unlocked()?;
        let account = profile.account.clone().ok_or(Error::SignedOut)?;
        let me = Me {
            id: account.id,
            name: account.name,
            username: profile.username.clone(),
        };
        let server = Http::new(&profile.server, Some(token))?;
        let access = profile.access.clone();
        let changes = self.changes.clone();
        let device = Device::open(server, me, keys, profile.epoch, access, changes).await?;
        let epoch = Some(device.epoch().await);
        if profile.epoch < epoch {
            profile.epoch = epoch;
            self.location.save(profile)?;
        }
        Ok(device)
    }
}

/// Lets the server answer, for an account that it can read.
async fn pass_on(http: &Http, line: &str) -> Result<Value> {
    let call = Call {
        method: "POST".to_owned(),
        path: "/mcp".to_owned(),
        headers: Vec::new(),
        payload: Payload::Json(line.to_owned()),
    };
    let reply = http.send(call).await.ok_or(Error::Offline)?;
    match reply.status {
        200 | 400 => serde_json::from_slice(&reply.body).map_err(|_| Error::Answer),
        401 => Err(Error::Expired),
        404 => Err(Error::refused("This server has access tokens turned off.")),
        429 => Err(Error::refused("Too many calls. Wait a minute.")),
        status => Err(Error::Refused(format!(
            "The server answered with status {status}."
        ))),
    }
}
