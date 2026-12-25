use std::io::{BufRead, Write};

use rsauth::vault::{Header, Keys, Secret, SlotKind, VaultError};
use serde_json::{Value, json};
use uuid::Uuid;
use zeroize::Zeroizing;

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
  milestones-mcp changes             What AI clients changed in an encrypted account
  milestones-mcp undo CHANGE-ID
  milestones-mcp serve               What the AI client runs

ACCESS is read-only access to every project, unless you add
  --write            create and change records
  --destructive      also delete records and change many tasks at once
  --project ID       only this project. Repeat it for more

Only after you checked that it is true:
  login --encryption-off     You turned encryption off yourself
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
    encryption_off: bool,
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
                "--encryption-off" => options.encryption_off = true,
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
        let password = self.terminal.secret("Password")?;
        let signed = signin::sign_in(&http, &username, &password).await?;
        let http = http.with_token(&signed.token);

        // Another account in this place would make this computer forget what it knows.
        if let Some(known) = &known
            && known.encrypted
            && !known.is_for(http.base(), &username)
        {
            return Err(Error::refused(
                "This profile belongs to another encrypted account. Use --profile NAME for this one.",
            ));
        }
        let mut profile = Profile {
            server: http.base().to_owned(),
            username,
            encrypted: known.as_ref().is_some_and(|known| known.encrypted),
            seen: known.as_ref().and_then(|known| known.seen.clone()),
            account: Some(signed.account.clone()),
            token: None,
            access_token_id: None,
            retire_access_tokens: Vec::new(),
            keys: None,
            access: options.access.clone(),
        };
        let (_, state) = http.json("GET", "/api/v1/sealed", &Value::Null).await?;
        let is_encrypted = state["data"]["encrypted"].as_bool().ok_or(Error::Answer)?;
        if is_encrypted {
            profile.encrypted = true;
            profile.token = Some(signed.token.to_string());
            // From here on this computer knows that the account is encrypted, also when it is not
            // unlocked.
            let keep_previous = known
                .as_ref()
                .is_some_and(|known| known.token.is_some() && known.keys.is_some());
            if !keep_previous {
                self.location.save(&profile)?;
            }
            let opened = self
                .open_vault(&http, &mut profile, Some(&signed), &options)
                .await;
            if keep_previous && opened.is_err() {
                self.end_login_session(&http).await;
            }
            opened?;
        } else {
            if profile.encrypted {
                if !options.encryption_off {
                    return Err(Error::NotEncrypted);
                }
                let typed = self.terminal.ask(
                    "The server will be able to read this account. Type OFF if you turned encryption off yourself",
                )?;
                if typed != "OFF" {
                    return Err(Error::refused("Nothing changed."));
                }
                profile.encrypted = false;
                profile.seen = None;
            }
            let connected = self
                .connect_plain(&http, &mut profile, known.as_ref())
                .await;
            self.end_login_session(&http).await;
            connected?;
        }
        self.terminal
            .say("Signed in. Add this to your AI client:\n");
        let config = self.config();
        self.terminal.say(&config);
        Ok(())
    }

    /// The server runs the tools and enforces the access, so all that is needed is a token.
    async fn connect_plain(
        &mut self,
        http: &Http,
        profile: &mut Profile,
        known: Option<&Profile>,
    ) -> Result<()> {
        let access = &profile.access;
        let request = json!({
            "name": "Local AI apps (MCP)",
            "write": access.write,
            "allowDestructive": access.destructive,
            "projectIds": access.projects,
        });
        let (_, issued) = http
            .json("POST", "/api/v1/mcp/connections", &request)
            .await?;
        let id = issued["data"]["accessToken"]["id"]
            .as_str()
            .and_then(|id| Uuid::try_parse(id).ok())
            .ok_or(Error::Answer)?;
        profile.token = issued["data"]["token"].as_str().map(str::to_owned);
        profile.access_token_id = Some(id);
        let previous = known.filter(|known| {
            known.server == profile.server
                && !known.encrypted
                && known.account.as_ref().map(|account| account.id)
                    == profile.account.as_ref().map(|account| account.id)
        });
        if let Some(previous) = previous {
            profile.retire_access_tokens = previous.retire_access_tokens.clone();
            profile
                .retire_access_tokens
                .extend(previous.access_token_id);
        }
        let save = self.location.load().and_then(|current| {
            if profile.token.is_none() {
                return Err(Error::Answer);
            }
            if current.as_ref() != known {
                return Err(Error::refused(
                    "This profile changed during login. Start again.",
                ));
            }
            self.location.save(profile)
        });
        if let Err(error) = save {
            if let Err(cleanup) = http.disconnect(id).await {
                tracing::warn!(error = %cleanup, "mcp.login.replacement_cleanup.failed");
            }
            return Err(error);
        }
        if previous.is_some_and(|known| known.token.is_some() && known.access_token_id.is_none()) {
            self.terminal.say("This profile did not record its previous token ID. Use the server’s RSAuth token list to find and revoke it.");
        }
        self.retire_previous(http, profile).await;
        Ok(())
    }

    async fn retire_previous(&mut self, http: &Http, profile: &mut Profile) {
        if profile.retire_access_tokens.is_empty() {
            return;
        }
        let mut pending = Vec::new();
        for id in profile.retire_access_tokens.iter().copied() {
            if let Err(error) = http.disconnect(id).await {
                tracing::warn!(%error, "mcp.login.previous_token_revoke.failed");
                pending.push(id);
            }
        }
        if !pending.is_empty() {
            self.terminal
                .say("Couldn’t remove an earlier connection. The next sign-in will retry.");
        }
        if pending != profile.retire_access_tokens {
            let mut updated = profile.clone();
            updated.retire_access_tokens = pending;
            if let Err(error) = self.location.load().and_then(|current| {
                if current.as_ref() == Some(&*profile) {
                    self.location.save(&updated)?;
                }
                Ok(())
            }) {
                tracing::warn!(%error, "mcp.login.previous_token_save.failed");
            }
        }
    }

    async fn end_login_session(&mut self, http: &Http) {
        match http.json("POST", "/api/auth/logout", &Value::Null).await {
            Ok(_) | Err(Error::Expired) => {}
            Err(error) => tracing::warn!(%error, "mcp.login.session_end.failed"),
        }
    }

    async fn unlock(&mut self, options: Options) -> Result<()> {
        let mut profile = self.profile()?;
        if !profile.encrypted {
            return Err(Error::refused("This account is not encrypted."));
        }
        let token = profile.token.clone().ok_or(Error::SignedOut)?;
        let http = Http::new(&profile.server, Some(&token))?;
        self.open_vault(&http, &mut profile, None, &options).await?;
        self.terminal.say("Unlocked.");
        Ok(())
    }

    async fn open_vault(
        &mut self,
        http: &Http,
        profile: &mut Profile,
        signed: Option<&SignedIn>,
        options: &Options,
    ) -> Result<()> {
        if options.server_restored {
            let typed = self.terminal.ask(
                "This computer will accept older keys from the server. Type RESTORED if its administrator restored a backup",
            )?;
            if typed != "RESTORED" {
                return Err(Error::refused("Nothing changed."));
            }
            profile.seen = None;
        }
        let header = signin::vault(http).await?;
        let epoch = profile.seen.as_ref().map(|seen| seen.epoch);
        let keys = self.keys(&header, epoch, signed, options.recovery)?;
        profile.seen.get_or_insert_default().epoch = header.epoch;
        profile.keys = Some(keys.export().to_string());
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
        let mut profile = self.profile()?;
        if !profile.encrypted {
            return Err(Error::refused(
                "Run `milestones-mcp login` to create a connection with the new limits. Disconnect the previous one in Milestones under Settings and Connected AI Apps.",
            ));
        }
        profile.access = access;
        self.location.save(&profile)?;
        self.terminal.say(&describe(&profile.access));
        Ok(())
    }

    fn lock(&mut self) -> Result<()> {
        let mut profile = self.profile()?;
        profile.keys = None;
        self.location.save(&profile)?;
        self.terminal.say("Locked.");
        Ok(())
    }

    async fn logout(&mut self) -> Result<()> {
        let _login = self.location.lock_login()?;
        let mut profile = self.profile()?;
        let token = profile.token.take().ok_or(Error::SignedOut)?;
        profile.keys = None;
        profile.account = None;
        profile.access_token_id = None;
        profile.retire_access_tokens.clear();
        self.location.save(&profile)?;
        if profile.encrypted {
            let http = Http::new(&profile.server, Some(&token))?;
            match http.json("POST", "/api/auth/logout", &Value::Null).await {
                Ok(_) | Err(Error::Expired) => {}
                Err(error) => {
                    let text = format!(
                        "Signed out here. The server did not end the session: {error} End it in the settings of Milestones."
                    );
                    self.terminal.say(&text);
                    return Ok(());
                }
            }
            self.terminal.say("Signed out.");
        } else {
            self.terminal.say(
                "Signed out here. Also select Disconnect in Milestones, under Settings and Connected AI Apps.",
            );
        }
        Ok(())
    }

    async fn status(&mut self) -> Result<()> {
        let profile = self.profile()?;
        let state = match (&profile.token, profile.encrypted, &profile.keys) {
            (None, ..) => "signed out",
            (_, false, _) => "signed in, not encrypted",
            (_, true, None) => "signed in, encrypted, locked",
            (_, true, Some(_)) => "signed in, encrypted, unlocked",
        };
        let text = format!("{} on {}: {state}", profile.username, profile.server);
        self.terminal.say(&text);
        if profile.encrypted {
            self.terminal.say(&describe(&profile.access));
        }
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
        if !self.profile()?.encrypted {
            return Err(Error::refused(
                "The server keeps the changes of this account. See `docs/mcp.md`.",
            ));
        }
        let call = json!({
            "jsonrpc": "2.0", "id": 1, "method": "tools/call",
            "params": {"name": "undo_change", "arguments": {"changeId": change}},
        });
        let mut bridge = Bridge::new(self.location, self.changes);
        let answer = bridge.message(&call.to_string()).await;
        let answer = answer.ok_or(Error::Answer)?;
        if let Some(message) = answer["error"]["message"].as_str() {
            return Err(Error::refused(message));
        }
        let text = answer["result"]["content"][0]["text"].as_str();
        let text = text.ok_or(Error::Answer)?;
        if answer["result"]["isError"] == true {
            return Err(Error::refused(text));
        }
        self.terminal.say("Undone.");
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
