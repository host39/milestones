use std::io::{BufRead, Write};
use std::path::Path;

use milestones_client::{Engine, Me};
use rsauth::vault::{Header, Keys, Secret, SlotKind, VaultError};
use serde_json::{Value, json};
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::backups;
use crate::profile::{MAX_PROJECTS, folder};
use crate::signin::{self, SignedIn};
use crate::{Access, Bridge, Changes, Error, Http, Location, Profile, Result};

pub const USAGE: &str = "\
milestones-mcp: Milestones for AI clients that start a local program.

Usage:
  milestones-mcp login --server URL [--username NAME] [--recovery] [ACCESS]
  milestones-mcp access [ACCESS]     Change what AI clients may do
  milestones-mcp unlock [--recovery]
  milestones-mcp lock                Forget the key, stay signed in
  milestones-mcp logout
  milestones-mcp status
  milestones-mcp backups --folder DIR [--no-password]
  milestones-mcp backups --off
  milestones-mcp changes             What AI clients did in an encrypted account
  milestones-mcp undo CHANGE-ID
  milestones-mcp serve               What the AI client runs

ACCESS is read-only access to every project, unless you add
  --write            create and change records
  --destructive      also delete records and change many tasks at once
  --project ID       only this project. Repeat it for more

Only after you checked that it is true:
  login --server-restored    The administrator restored a backup. Also for unlock

Add --profile NAME to any command to use more than one account.

What the tools return goes to your AI client and the company behind it, also from an encrypted
account. The session and the key are in the secret store of the system. MILESTONES_MCP_STORE=file
keeps them in a private file instead.";

#[derive(Debug, Default)]
struct Options {
    server: Option<String>,
    username: Option<String>,
    recovery: bool,
    server_restored: bool,
    access: Access,
}

impl Options {
    fn parse(arguments: &[String]) -> Result<Self> {
        let mut options = Self::default();
        let mut arguments = arguments.iter();
        while let Some(name) = arguments.next() {
            let mut value = || {
                let value = arguments.next();
                value
                    .cloned()
                    .ok_or_else(|| Error::refused(format!("{name} needs a value.")))
            };
            let access = &mut options.access;
            match name.as_str() {
                "--server" => options.server = Some(value()?),
                "--username" => options.username = Some(value()?),
                "--recovery" => options.recovery = true,
                "--server-restored" => options.server_restored = true,
                "--write" => access.write = true,
                "--destructive" => {
                    access.write = true;
                    access.destructive = true;
                }
                "--project" => {
                    let id = value()?;
                    let id = id.parse::<Uuid>();
                    let id =
                        id.map_err(|_| Error::refused("--project needs the ID of a project."))?;
                    let projects = access.projects.get_or_insert_default();
                    projects.push(id);
                    if projects.len() > MAX_PROJECTS {
                        return Err(Error::refused(format!(
                            "Select up to {MAX_PROJECTS} projects."
                        )));
                    }
                }
                _ => return Err(Error::refused(format!("Unknown option {name}.\n\n{USAGE}"))),
            }
        }
        Ok(options)
    }
}

/// Asks the person. Standard output belongs to the AI client.
pub trait Terminal {
    fn say(&mut self, text: &str);
    fn ask(&mut self, question: &str) -> Result<String>;
    /// Without showing what is typed.
    fn secret(&mut self, question: &str) -> Result<Zeroizing<String>>;
}

pub struct Console;

impl Terminal for Console {
    fn say(&mut self, text: &str) {
        let _ = writeln!(std::io::stderr(), "{text}");
    }

    fn ask(&mut self, question: &str) -> Result<String> {
        let mut stderr = std::io::stderr();
        write!(stderr, "{question}: ")?;
        stderr.flush()?;
        let mut line = String::new();
        std::io::stdin().lock().read_line(&mut line)?;
        Ok(line.trim().to_owned())
    }

    fn secret(&mut self, question: &str) -> Result<Zeroizing<String>> {
        Ok(Zeroizing::new(rpassword::prompt_password(format!(
            "{question}: "
        ))?))
    }
}

/// One profile, and who sits in front of it.
pub struct Commands<T> {
    pub name: String,
    pub location: Location,
    pub changes: Changes,
    pub terminal: T,
}

impl Commands<Console> {
    pub fn new(name: String) -> Result<Self> {
        let is_safe = |c: char| c.is_ascii_alphanumeric() || c == '-' || c == '_';
        if name.is_empty() || !name.chars().all(is_safe) {
            return Err(Error::refused(
                "A profile name has letters, digits, `-` and `_` only.",
            ));
        }
        Ok(Self {
            location: Location::new(&name)?,
            changes: Changes::new(folder()?.join(format!("{name}.changes.json"))),
            name,
            terminal: Console,
        })
    }
}

impl<T: Terminal> Commands<T> {
    pub async fn run(mut self, command: &str, arguments: &[String]) -> Result<()> {
        if command == "undo" {
            return self.undo(arguments).await;
        }
        if command == "backups" {
            return self.backups(arguments);
        }
        let options = Options::parse(arguments)?;
        match command {
            "serve" => Bridge::new(self.location, self.changes).run().await,
            "login" => self.login(options).await,
            "access" => self.access(options.access).await,
            "unlock" => self.unlock(options).await,
            "lock" => self.lock(),
            "logout" => self.logout().await,
            "status" => self.status().await,
            "changes" => self.list_changes(),
            _ => Err(Error::refused(USAGE)),
        }
    }

    fn profile(&self) -> Result<Profile> {
        self.location.load()?.ok_or(Error::SignedOut)
    }

    async fn login(&mut self, options: Options) -> Result<()> {
        let _login = self.location.lock_login()?;
        let known = self.location.load()?;
        let server = match (options.server.clone(), &known) {
            (Some(server), _) => server,
            (None, Some(known)) => known.server.clone(),
            (None, None) => return Err(Error::refused("login needs --server URL.")),
        };
        let http = Http::new(&server, None)?;
        let username = match options.username.clone() {
            Some(username) => username,
            None => self.terminal.ask("Username")?,
        };
        let username = username.trim().to_owned();
        // Another account in this place would make this computer forget what it knows.
        if let Some(known) = &known
            && !known.is_for(http.base(), &username)
        {
            return Err(Error::refused(
                "This profile belongs to another encrypted account. Use --profile NAME for this one.",
            ));
        }
        let password = self.terminal.secret("Password")?;
        let device = self.location.device(&http.origin(), &username);
        let signed = signin::sign_in(&http, &username, &password, device.as_deref()).await?;
        if let Some(device) = &signed.device
            && let Err(error) = self.location.keep_device(&http.origin(), &username, device)
        {
            tracing::warn!(%error, "mcp.login.device_save.failed");
        }
        let http = http.with_token(&signed.token);

        let mut backup_cleanup = known
            .as_ref()
            .map_or_else(Vec::new, |known| known.backup_cleanup.clone());
        let backups = known.as_ref().and_then(|known| {
            let reference = known.backups?;
            if known
                .account
                .as_ref()
                .is_some_and(|account| account.id == signed.account.id)
            {
                Some(reference)
            } else {
                backup_cleanup.push(reference);
                None
            }
        });
        let mut profile = Profile {
            server: http.base().to_owned(),
            username,
            seen: known.as_ref().and_then(|known| known.seen.clone()),
            account: Some(signed.account.clone()),
            token: Some(signed.token.to_string()),
            keys: None,
            access: options.access.clone(),
            backups,
            backup_cleanup,
        };
        let keep_previous = known.as_ref().is_some_and(|known| known.token.is_some());
        if !keep_previous {
            self.location.save(&profile)?;
        }
        let opened = self.open_vault(&mut profile, Some(&signed), &options).await;
        if keep_previous && opened.is_err() {
            self.end_login_session(&http).await;
        }
        opened?;
        if let Some(previous) = known.as_ref().and_then(|known| known.token.as_deref())
            && previous != signed.token.as_str()
        {
            self.end_login_session(&http.with_token(previous)).await;
        }
        self.terminal
            .say("Signed in. Add this to your AI client:\n");
        let config = self.config();
        self.terminal.say(&config);
        Ok(())
    }

    async fn end_login_session(&mut self, http: &Http) {
        match http.json("POST", "/api/auth/logout", &Value::Null).await {
            Ok(_) | Err(Error::Expired) => {}
            Err(error) => tracing::warn!(%error, "mcp.login.session_end.failed"),
        }
    }

    async fn unlock(&mut self, options: Options) -> Result<()> {
        let _login = self.location.lock_login()?;
        let mut profile = self.profile()?;
        self.open_vault(&mut profile, None, &options).await?;
        self.terminal.say("Unlocked.");
        Ok(())
    }

    async fn open_vault(
        &mut self,
        profile: &mut Profile,
        signed: Option<&SignedIn>,
        options: &Options,
    ) -> Result<()> {
        let token = profile.token.as_deref().ok_or(Error::SignedOut)?;
        let account = profile.account.as_ref().ok_or(Error::SignedOut)?;
        let me = Me {
            id: account.id,
            name: account.name.clone(),
            username: profile.username.clone(),
        };
        let http = || {
            Http::new(&profile.server, Some(token))?.observing(
                self.location
                    .vault_memory(&profile.server, &profile.username),
            )
        };
        let (server, seen) = http()?;
        let engine = if options.server_restored {
            let reviewed = signin::vault(&server).await?;
            let previous = seen.ok_or(Error::Older)?;
            if self
                .terminal
                .ask("Type RESTORED after the administrator confirms the backup was restored")?
                != "RESTORED"
            {
                return Err(Error::refused("The vault is still locked."));
            }
            let keys = self.keys(&reviewed, None, signed, options.recovery)?;
            Engine::review_private_restore(server, me, keys, previous, &reviewed).await
        } else {
            match Engine::connect(server, me.clone(), profile.unlocked().ok(), seen).await {
                Err(fault) if fault.code() == "ENCRYPTION_LOCKED" => {
                    let (server, seen) = http()?;
                    let header = signin::vault(&server).await?;
                    let epoch = seen.as_ref().and_then(|seen| seen.memory.seen());
                    let keys = self.keys(&header, epoch, signed, options.recovery)?;
                    Engine::open(server, me, keys, seen).await
                }
                result => result,
            }
        };
        let engine = match engine {
            Ok(engine) => engine,
            Err(fault) => return Err(crate::device::refused(fault).await),
        };
        profile.keys = Some(engine.keys().await.export().to_string());
        profile.seen = Some(engine.seen().await);
        self.location.save(profile)
    }

    fn keys(
        &mut self,
        header: &Header,
        seen: Option<i64>,
        signed: Option<&SignedIn>,
        recovery: bool,
    ) -> Result<Keys> {
        if recovery {
            let typed = self.terminal.secret("Recovery key")?;
            return signin::open_with_recovery(header, &typed, seen);
        }
        if let Some(signed) = signed {
            let secret = Secret::Password(&signed.export_key);
            match signin::open(header, SlotKind::Password, &secret, seen) {
                Err(
                    VaultError::MissingSlot | VaultError::StalePassword | VaultError::WrongSecret,
                ) => {}
                result => return Ok(result?),
            }
        }
        if !header
            .slots
            .iter()
            .any(|slot| slot.kind == SlotKind::Passphrase)
        {
            return Err(Error::refused(
                "This account has no passphrase. Run `milestones-mcp unlock --recovery`.",
            ));
        }
        let typed = self.terminal.secret("Encryption passphrase")?;
        let secret = Secret::Passphrase(&typed);
        Ok(signin::open(header, SlotKind::Passphrase, &secret, seen)?)
    }

    async fn access(&mut self, access: Access) -> Result<()> {
        let _login = self.location.lock_login()?;
        let mut profile = self.profile()?;
        profile.access = access;
        self.location.save(&profile)?;
        self.terminal.say(&describe(&profile.access));
        Ok(())
    }

    fn lock(&mut self) -> Result<()> {
        let _login = self.location.lock_login()?;
        let mut profile = self.profile()?;
        profile.keys = None;
        self.location.save(&profile)?;
        self.terminal.say("Locked.");
        Ok(())
    }

    async fn logout(&mut self) -> Result<()> {
        let _login = self.location.lock_login()?;
        let mut profile = self.profile()?;
        let token = profile.token.take();
        profile.keys = None;
        profile.account = None;
        backups::record_revocation(&self.location, &mut profile)?;
        let cleared = backups::retry_cleanup(&self.location, &mut profile);
        let Some(token) = token else {
            cleared?;
            return Err(Error::SignedOut);
        };
        let http = Http::new(&profile.server, Some(&token))?;
        match http.json("POST", "/api/auth/logout", &Value::Null).await {
            Ok(_) | Err(Error::Expired) => self.terminal.say("Signed out."),
            Err(error) => self.terminal.say(&format!(
                "Signed out here. End the session in Milestones settings if needed. {error}"
            )),
        }

        cleared
    }

    fn backups(&mut self, arguments: &[String]) -> Result<()> {
        let args: Vec<_> = arguments.iter().map(String::as_str).collect();
        let _login = self.location.lock_login()?;
        let mut profile = self.profile()?;
        let (folder, password) = match args.as_slice() {
            ["--off"] => {
                backups::record_revocation(&self.location, &mut profile)?;
                backups::retry_cleanup(&self.location, &mut profile)?;
                self.terminal
                    .say("AI-requested backups are off. Existing files are still in your folder.");
                return Ok(());
            }
            ["--folder", folder, "--no-password"] => {
                self.terminal.say(
                    "Anyone who can read the backup file can open it. Keep the folder private.",
                );
                (folder, None)
            }
            ["--folder", folder] => {
                self.terminal
                    .say("Keep this password. The backup cannot be opened without it.");
                let password = self.terminal.secret("Backup password")?;
                let confirm = self.terminal.secret("Confirm backup password")?;
                if password != confirm {
                    return Err(Error::refused("The backup passwords do not match."));
                }
                (folder, Some(password))
            }
            _ => {
                return Err(Error::refused(
                    "Use backups --folder DIR [--no-password] or backups --off.",
                ));
            }
        };
        backups::configure(
            &self.location,
            &mut profile,
            Path::new(folder),
            password.as_ref().map(|value| value.as_str()),
        )?;
        self.terminal
            .say("AI-requested backups are on when this profile can read the entire account.");
        Ok(())
    }

    async fn status(&mut self) -> Result<()> {
        let profile = self.profile()?;
        let state = match (&profile.token, &profile.keys) {
            (None, _) => "signed out",
            (_, None) => "signed in, locked",
            (_, Some(_)) => "signed in, unlocked",
        };
        let text = format!("{} on {}: {state}", profile.username, profile.server);
        self.terminal.say(&text);
        self.terminal.say(&describe(&profile.access));
        Ok(())
    }

    fn list_changes(&mut self) -> Result<()> {
        for change in self.changes.list()? {
            let record = change.record.map(|id| id.to_string());
            let note = if change.undone_at.is_some() {
                "undone"
            } else if change.can_undo() {
                "can be undone"
            } else {
                ""
            };
            let text = format!(
                "{}  {}  {:<18} {:<10} {}  {note}",
                change.at.strftime("%F %T"),
                change.id,
                change.tool,
                change.outcome,
                record.as_deref().unwrap_or("-"),
            );
            self.terminal.say(text.trim_end());
        }
        Ok(())
    }

    async fn undo(mut self, arguments: &[String]) -> Result<()> {
        let [change] = arguments else {
            return Err(Error::refused("undo needs the ID of a change."));
        };
        let change =
            Uuid::try_parse(change).map_err(|_| Error::refused("Use a valid change ID."))?;
        let bridge = Bridge::new(self.location, self.changes);
        let skipped = bridge.undo(change).await?;
        if skipped == 0 {
            self.terminal.say("Undone.");
        } else {
            self.terminal.say(&format!(
                "Undone. Skipped {skipped} steps that could not be reversed."
            ));
        }
        Ok(())
    }

    /// What common AI clients take as the settings of a local server.
    fn config(&self) -> String {
        let program = std::env::current_exe();
        let program = program.map_or_else(
            |_| "milestones-mcp".to_owned(),
            |path| path.display().to_string(),
        );
        let arguments = match self.name.as_str() {
            "default" => json!(["serve"]),
            name => json!(["--profile", name, "serve"]),
        };
        let config = json!({"mcpServers": {"milestones": {"command": program, "args": arguments}}});
        format!("{config:#}")
    }
}

fn describe(access: &Access) -> String {
    let kind = match (access.write, access.destructive) {
        (false, _) => "read",
        (true, false) => "read and change",
        (true, true) => "read, change and delete",
    };
    match &access.projects {
        None => format!("AI clients may {kind} everything."),
        Some(projects) => {
            let ids: Vec<_> = projects.iter().map(ToString::to_string).collect();
            format!("AI clients may {kind} these projects: {}", ids.join(", "))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(line: &str) -> Result<Options> {
        let words: Vec<_> = line.split_whitespace().map(str::to_owned).collect();
        Options::parse(&words)
    }

    #[test]
    fn access_is_read_only_until_asked() {
        assert_eq!(parse("").expect("defaults").access, Access::default());
        let access = parse("--destructive").expect("destructive").access;
        assert!(access.write && access.destructive);
        let id = "018d0000-0000-7000-8000-000000000001";
        let access = parse(&format!("--project {id}")).expect("project").access;
        assert_eq!(access.projects.map(|ids| ids.len()), Some(1));
        for line in ["--project", "--project x", "--wrote", "write"] {
            assert!(parse(line).is_err(), "{line}");
        }
        let many = format!("--project {id} ").repeat(MAX_PROJECTS + 1);
        assert!(parse(&many).is_err());
    }
}
