use std::time::Instant;

use milestones_client::Me;
use milestones_tools::Limiter;
use milestones_tools::rpc::{Message, Request, RpcError, respond_without_records};
use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use uuid::Uuid;

use crate::backups::LocalBackups;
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
        let answer = self.answer(request).await;
        Some(answer.unwrap_or_else(|error| RpcError::failed(&error.to_string()).response(&id)))
    }

    async fn answer(&mut self, request: Request) -> Result<Value> {
        if !request.needs_records() {
            return Ok(respond_without_records(request));
        }
        // Read each time, so that locking and signing out work at once.
        let mut profile = self.location.load()?.ok_or(Error::SignedOut)?;
        let token = profile.token.clone().ok_or(Error::SignedOut)?;
        if self.limiter.admit(Uuid::nil(), Instant::now()).is_err() {
            return Err(Error::refused("Too many calls. Wait a minute."));
        }
        let device = match self.device.take() {
            Some((opened, device)) if opened == profile => device,
            _ => self.open(&profile, &token).await?,
        };
        let answer = device.answer(request).await;
        let seen = device.seen().await;
        let saved = self.location.save_seen(&mut profile, seen);
        if let Err(error) = saved {
            // The change is made, so the client has to get its answer.
            tracing::error!(%error, "mcp.profile.save.failed");
        }
        self.device = Some((profile, device));
        answer
    }

    pub async fn undo(&self, change: Uuid) -> Result<u64> {
        let mut profile = self.location.load()?.ok_or(Error::SignedOut)?;
        let token = profile.token.clone().ok_or(Error::SignedOut)?;
        let device = self.open(&profile, &token).await?;
        let result = device.undo(change).await;
        let seen = device.seen().await;
        let saved = self.location.save_seen(&mut profile, seen);
        if let Err(error) = saved {
            tracing::error!(%error, "mcp.profile.save.failed");
        }
        result
    }

    async fn open(&self, profile: &Profile, token: &str) -> Result<Device<Http>> {
        let keys = profile.unlocked()?;
        let account = profile.account.clone().ok_or(Error::SignedOut)?;
        let me = Me {
            id: account.id,
            name: account.name,
            username: profile.username.clone(),
        };
        let (server, seen) = Http::new(&profile.server, Some(token))?.observing(
            self.location
                .vault_memory(&profile.server, &profile.username),
        )?;
        let access = profile.access.clone();
        let changes = self.changes.clone();
        let backups = LocalBackups::new(self.location.clone(), profile);
        Ok(Device::open(server, me, keys, seen, access, changes)
            .await?
            .with_backups(backups))
    }
}
