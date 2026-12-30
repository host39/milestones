//! Linux subprocess checks with a disposable PostgreSQL DATABASE_URL and MILESTONES_BACKUP_TEST_DIR.
//! Run each by name with `cargo test -p milestones-mcp --features backup-acceptance --test connector NAME -- --ignored --nocapture`.

use std::io::{Cursor, Write};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use jiff::Timestamp;
use milestones_client::{BackupChoice, Engine};
use milestones_core::{Edit, LabelPatch};
use milestones_database::DbPool;
use milestones_mcp::{Http, Location};
use rsauth::Signups;
use rustix::fs::statvfs;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};
use tokio::time::{sleep, timeout};
use zip::ZipArchive;

use crate::{PASSWORD, World, call, tool_result};

const CAPACITY: usize = 512 * 1024 * 1024;
const ATTACHMENT_CHUNK: usize = 24 * 1024 * 1024;
const MAX_MANIFEST_TIME: usize = "2026-01-01T00:00:00.123456789Z".len();
const CALL_TIMEOUT: Duration = Duration::from_secs(900);

struct Connector {
    child: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
}

impl Connector {
    fn start(world: &World, fault: Option<(&Path, &Path, &str)>) -> Self {
        let executable = std::env::var_os("MILESTONES_BACKUP_TEST_BINARY")
            .unwrap_or_else(|| env!("CARGO_BIN_EXE_milestones-mcp").into());
        let mut command = Command::new(executable);
        command
            .arg("serve")
            .env_clear()
            .env("XDG_DATA_HOME", &world.folder)
            .env("MILESTONES_MCP_STORE", "file")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .kill_on_drop(true);
        if let Some((library, folder, operation)) = fault {
            command
                .env("LD_PRELOAD", library)
                .env("MILESTONES_TEST_FAULT_FOLDER", folder)
                .env("MILESTONES_TEST_WRITE_FAULT", operation);
        }
        let mut child = command.spawn().expect("local connector");
        let input = child.stdin.take().expect("stdin");
        let output = BufReader::new(child.stdout.take().expect("stdout"));
        Self {
            child,
            input,
            output,
        }
    }

    async fn send(&mut self, name: &str) {
        let message = json!({
            "jsonrpc": "2.0",
            "id": 7,
            "method": "tools/call",
            "params": {"name": name, "arguments": {}}
        });
        self.input
            .write_all(message.to_string().as_bytes())
            .await
            .unwrap();
        self.input.write_all(b"\n").await.unwrap();
        self.input.flush().await.unwrap();
    }

    async fn backup(&mut self, name: &str) -> Result<Value, String> {
        self.send(name).await;
        let mut line = String::new();
        let size = timeout(CALL_TIMEOUT, self.output.read_line(&mut line))
            .await
            .expect("connector reply timeout")
            .expect("connector reply");
        assert_ne!(size, 0, "connector exited");
        let response: Value = serde_json::from_str(&line).expect("JSON-RPC response");
        assert_eq!(response["id"], 7);
        tool_result(&response)
    }

    fn peak_kib(&self) -> u64 {
        let pid = self.child.id().expect("running connector");
        std::fs::read_to_string(format!("/proc/{pid}/status"))
            .expect("connector process status")
            .lines()
            .find_map(|line| line.strip_prefix("VmHWM:"))
            .expect("peak RSS field")
            .split_whitespace()
            .next()
            .expect("peak RSS value")
            .parse()
            .expect("peak RSS in KiB")
    }

    async fn finish(mut self) {
        drop(self.input);
        let status = timeout(Duration::from_secs(10), self.child.wait())
            .await
            .expect("connector exit timeout")
            .expect("connector exit");
        assert!(status.success(), "{status}");
    }
}

async fn consent(world: &World) -> PathBuf {
    let root = std::fs::canonicalize(&world.folder).unwrap();
    let folder = root.join("archives");
    let location = Location::File(root.join("milestones-mcp/default.json"));
    let profile = world.location().load().unwrap().unwrap();
    location.save(&profile).unwrap();
    let arguments = [
        "--folder".to_owned(),
        folder.to_str().expect("UTF-8 test directory").to_owned(),
        "--no-password".to_owned(),
    ];
    world
        .run_at(location, "backups", &arguments, &[])
        .await
        .expect("local backup consent");
    folder
}

fn fixture_parent() -> PathBuf {
    PathBuf::from(
        std::env::var_os("MILESTONES_BACKUP_TEST_DIR")
            .expect("set MILESTONES_BACKUP_TEST_DIR to disposable storage"),
    )
}

fn fixture_folder(parent: &Path) -> tempfile::TempDir {
    tempfile::Builder::new()
        .prefix("milestones-mcp-backup-")
        .tempdir_in(parent)
        .expect("private disposable fixture folder")
}

fn archive_path(folder: &Path, summary: &Value) -> PathBuf {
    folder.join(summary["filename"].as_str().expect("backup filename"))
}

fn pending_files(folder: &Path) -> Vec<PathBuf> {
    std::fs::read_dir(folder)
        .unwrap()
        .filter_map(|entry| {
            let entry = entry.unwrap();
            let name = entry.file_name();
            name.to_str()
                .is_some_and(|name| name.ends_with(".pending"))
                .then(|| entry.path())
        })
        .collect()
}

async fn verify_previous(world: &World, folder: &Path, summary: &Value, bytes: &[u8]) {
    let mut restarted = Connector::start(world, None);
    assert_eq!(restarted.backup("get_backup").await.unwrap(), *summary);
    assert_eq!(std::fs::read(archive_path(folder, summary)).unwrap(), bytes);
    assert!(pending_files(folder).is_empty());
    assert_eq!(std::fs::read_dir(folder).unwrap().count(), 1);
    restarted.finish().await;
}

#[sqlx::test(migrations = false)]
#[ignore = "requires disposable PostgreSQL and a compiler for a private Linux subprocess write fault"]
async fn local_backup_process_handles_enospc_and_interruption(pool: DbPool) {
    let fixture = fixture_folder(&fixture_parent());
    let world = World::in_folder(pool, Signups::Open, fixture.path()).await;
    world.login("--write", &[PASSWORD]).await.unwrap();
    let mut bridge = world.bridge();
    call(
        &mut bridge,
        "create_project",
        json!({"title":"Recovery fixture"}),
    )
    .await
    .unwrap();
    let folder = consent(&world).await;

    let mut connector = Connector::start(&world, None);
    let summary = connector.backup("create_backup").await.unwrap();
    connector.finish().await;
    let original = std::fs::read(archive_path(&folder, &summary)).unwrap();
    let library = compile_fault_library(&world.folder).await;
    let mut full = Connector::start(&world, Some((&library, &folder, "full")));
    let message = full
        .backup("create_backup")
        .await
        .expect_err("an ENOSPC write cannot succeed");
    assert!(message.contains("could not be saved and verified"));
    full.finish().await;
    verify_previous(&world, &folder, &summary, &original).await;

    interrupt_pending_backup(&world, &library, &folder).await;
    verify_previous(&world, &folder, &summary, &original).await;
}

async fn compile_fault_library(folder: &Path) -> PathBuf {
    let library = folder.join("backup_write_fault.so");
    let status = Command::new("cc")
        .args([
            "-std=c17", "-Wall", "-Wextra", "-Werror", "-fPIC", "-shared", "-o",
        ])
        .arg(&library)
        .arg(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/connector/backup_write_fault.c"
        ))
        .status()
        .await
        .expect("build write fault");
    assert!(status.success(), "build write fault");
    library
}

async fn interrupt_pending_backup(world: &World, library: &Path, folder: &Path) {
    let mut interrupted = Connector::start(world, Some((library, folder, "stop")));
    interrupted.send("create_backup").await;
    timeout(Duration::from_secs(30), async {
        loop {
            let waiting = pending_files(folder);
            if waiting
                .iter()
                .any(|file| file.metadata().is_ok_and(|metadata| metadata.len() == 1))
            {
                break;
            }
            sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("paused after writing one byte of the pending archive");
    interrupted.child.kill().await.unwrap();
    let mut response = String::new();
    assert_eq!(
        interrupted.output.read_line(&mut response).await.unwrap(),
        0
    );
}

async fn calibrate_archive(engine: &Engine<Http>, owner: uuid::Uuid, label: &Value) {
    let probe = engine
        .back_up(
            &BackupChoice {
                projects: None,
                include_attachments: true,
            },
            None,
        )
        .await
        .expect("near-capacity backup");
    let mut archive = ZipArchive::new(Cursor::new(&probe)).unwrap();
    let mut data = archive.by_name("data.json").unwrap();
    let old_data_size = usize::try_from(data.size()).unwrap();
    let rows: Value = serde_json::from_reader(&mut data).unwrap();
    let updated = rows["labels"][0]["updatedAt"].as_str().unwrap();
    drop(data);
    let manifest: Value =
        serde_json::from_reader(archive.by_name("manifest.json").unwrap()).unwrap();
    let manifest_growth = MAX_MANIFEST_TIME - manifest["createdAt"].as_str().unwrap().len();
    let micros = Timestamp::now().as_microsecond();
    let at = Timestamp::from_microsecond(micros.div_euclid(10) * 10 + 11).unwrap();
    let label_growth = at.to_string().len() - updated.len();
    let budget = CAPACITY - probe.len() - manifest_growth - label_growth;
    drop(archive);
    drop(probe);

    // Label padding adds bytes to the ZIP and can widen the manifest's data size.
    let digit_growth = (old_data_size + label_growth + budget).ilog10() - old_data_size.ilog10();
    let padding = budget - usize::try_from(digit_growth).unwrap();
    assert_eq!(
        (old_data_size + label_growth + padding).ilog10(),
        (old_data_size + label_growth + budget).ilog10()
    );
    let edit = Edit {
        owner,
        actor: owner,
        id: label["id"].as_str().unwrap().parse().unwrap(),
        expected_revision: 1,
        at,
    };
    engine
        .change(async || {
            let patch = LabelPatch {
                description: Some("a".repeat(padding)),
                ..LabelPatch::default()
            };
            let saved = engine.services().labels.update(edit, patch).await.unwrap();
            assert_eq!(saved.record().updated_at(), at);
            ((), true)
        })
        .await
        .unwrap();
}

#[sqlx::test(migrations = false)]
#[ignore = "manual 512 MiB Linux capacity check requiring disposable PostgreSQL and a private fixture directory"]
async fn local_backup_at_exact_capacity_reports_connector_peak_memory(pool: DbPool) {
    let parent = fixture_parent();
    let available = statvfs(&parent).unwrap();
    assert!(
        available.f_bavail * available.f_frsize >= 3 * CAPACITY as u64,
        "capacity test needs at least 1.5 GiB free on the fixture filesystem"
    );
    let fixture = fixture_folder(&parent);
    let world = World::in_folder(pool, Signups::Open, fixture.path()).await;
    let editor = world.device().await;
    world.login("--write", &[PASSWORD]).await.unwrap();
    let (label, attachments) = seed_capacity_inputs(&world, &editor).await;
    calibrate_archive(&editor, world.owner(), &label).await;
    let folder = consent(&world).await;
    measure_exact_backup(&world, &folder, attachments).await;
}

async fn seed_capacity_inputs(world: &World, editor: &Engine<Http>) -> (Value, u64) {
    let mut bridge = world.bridge();
    let goal = call(
        &mut bridge,
        "create_goal",
        json!({"title":"Capacity check"}),
    )
    .await
    .unwrap();
    let label = call(
        &mut bridge,
        "create_label",
        json!({"name":"Capacity","color":[1,2,3]}),
    )
    .await
    .unwrap();
    let goal_id = goal["id"].as_str().unwrap();
    let path = format!("/api/v1/goals/{goal_id}/attachments");
    editor.sync().await.unwrap();
    let mut remaining = CAPACITY - 32 * 1024;
    let mut attachments = 0;
    while remaining > 0 {
        let size = remaining.min(ATTACHMENT_CHUNK);
        let bytes = vec![0; size];
        let name = format!("capacity-{attachments}.bin");
        let reply = editor
            .upload(&path, &name, "application/octet-stream", &bytes)
            .await;
        assert_eq!(reply.status, 201, "{:?}", reply.code());
        remaining -= size;
        attachments += 1;
    }
    (label, attachments)
}

async fn measure_exact_backup(world: &World, folder: &Path, attachments: u64) {
    let mut connector = Connector::start(world, None);
    // Nanosecond timestamps can lose trailing zeroes in the manifest.
    for _ in 0..4 {
        let summary = connector.backup("create_backup").await.unwrap();
        let size = std::fs::metadata(archive_path(folder, &summary))
            .unwrap()
            .len();
        assert_eq!(summary["size"], size);
        assert_eq!(summary["attachments"], attachments);
        assert_eq!(summary["canReplace"], true);
        if size == CAPACITY as u64 {
            let peak = connector.peak_kib();
            assert!(peak > 0);
            writeln!(
                std::io::stderr(),
                "MCP backup capacity {size} bytes, peak connector RSS {peak} KiB"
            )
            .expect("report backup capacity measurement");
            connector.finish().await;
            return;
        }
        assert!(((CAPACITY as u64 - 10)..CAPACITY as u64).contains(&size));
        std::fs::remove_file(archive_path(folder, &summary)).unwrap();
    }
    panic!("could not reach the exact backup limit with the manifest clock");
}
