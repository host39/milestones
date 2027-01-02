//! Exercise an installation restore on a separate PostgreSQL database, including RSAuth tables.

use std::io::Cursor;
use std::panic::{AssertUnwindSafe, resume_unwind};

use futures_util::FutureExt;
use milestones_core::BoxError;
use milestones_database::operations::{migrate, restore};
use rsauth::vault::VaultError;
use rsauth::{AuthConfig, EncryptionConfig, RsAuth};
use sqlx::postgres::{PgConnectOptions, PgConnection};
use sqlx::{Connection, Executor};
use uuid::Uuid;

use super::*;
use crate::{PASSWORD, app, login, register};

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn whole_database_restore_reopens_default_vault_without_a_key_prompt(
    pool: DbPool,
) -> Result<(), BoxError> {
    restored_installation(pool, false).await
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn whole_database_restore_reopens_private_vault_after_explicit_review(
    pool: DbPool,
) -> Result<(), BoxError> {
    restored_installation(pool, true).await
}

const SETUP: &str = "whole-database-restore-test";

fn settings() -> AuthConfig {
    AuthConfig::builder()
        .public_url(crate::SERVER)
        .setup_token(SETUP)
        .opaque_setup(rsauth::opaque::generate_setup())
        .encryption(
            EncryptionConfig::new(rsauth::testing::Fakes::ENCRYPTION_KEY).expect("fixture key"),
        )
        .registration(rsauth::Signups::Open)
        .build()
        .expect("test authentication")
}

async fn server(pool: DbPool, config: AuthConfig) -> axum::Router {
    let auth = RsAuth::builder()
        .pool(pool.clone())
        .config(config)
        .build()
        .await
        .expect("test auth");
    app(pool, &auth)
}

async fn create_snapshot(
    source: DbPool,
    options: &PgConnectOptions,
    admin: &mut PgConnection,
) -> Result<String, BoxError> {
    let name = options.get_database().expect("disposable test database");
    assert!(name.starts_with("_sqlx_test_"));
    assert!(
        name.as_bytes()
            .iter()
            .all(|byte| byte.is_ascii_alphanumeric() || *byte == b'_')
    );
    let snapshot = format!("_sqlx_test_401_restore_{}", Uuid::now_v7().simple());
    // PostgreSQL templates copy every schema and table, including the vault, sessions and shares.
    // The test will continue writing to the original database, independently of this snapshot.
    source.close().await;
    admin
        .execute(sqlx::AssertSqlSafe(format!(
            "CREATE DATABASE \"{snapshot}\" TEMPLATE \"{name}\""
        )))
        .await?;
    Ok(snapshot)
}

#[sqlx::test(migrations = false)]
#[ignore = "requires a disposable PostgreSQL service with database creation privileges"]
async fn restore_keeps_missing_owned_shares_only_in_the_earlier_archive(
    source: DbPool,
) -> Result<(), BoxError> {
    migrate::prepare(&source, true).await?;
    let settings = settings();
    let live = server(source.clone(), settings.clone()).await;
    let member = register(&live, "root", Some(SETUP)).await;
    let owner = register(&live, "gardener", None).await;
    let wires = [line(&live, &owner, false), line(&live, &member, false)];
    let [(first, keys), (second, other_keys)] =
        lies::friends([&wires[0], &wires[1]], [&owner, &member]).await;
    let seen = first.seen().await;
    let other_seen = second.seen().await;
    let copies = wires.map(|wire| wire.copies);
    drop((first, second, live));

    let options = source.connect_options().as_ref().clone();
    let mut admin = PgConnection::connect_with(&options.clone().database("postgres")).await?;
    let snapshot = create_snapshot(source, &options, &mut admin).await?;
    let result = AssertUnwindSafe(Box::pin(async {
        let current = DbPool::connect_with(options.clone()).await?;
        let live = server(current.clone(), settings.clone()).await;
        let wire = resume(&copies[0], &live, &owner);
        let device = Engine::open(wire.clone(), me(&owner), keys.clone(), Some(seen))
            .await
            .expect("same default vault");
        let peer = Engine::open(
            resume(&copies[1], &live, &member),
            me(&member),
            other_keys,
            Some(other_seen),
        )
        .await
        .expect("peer opens");

        let (owned, tasks) = lies::project(&device, "Orchard", "Plant pear trees").await;
        lies::share(&device, owned, "root", &peer).await;
        let (guest, guest_tasks) = lies::project(&peer, "Workshop", "Repair tools").await;
        lies::share(&peer, guest, "gardener", &device).await;
        device.sync().await.expect("cache both shared projects");
        assert_eq!(titles(&device, &guest_tasks).await, ["Repair tools"]);
        let fresh: Uuid = create(
            &device,
            "/api/v1/goals",
            json!({"title":"Fresh private goal"}),
        )
        .await
        .parse()
        .expect("fresh private goal ID");
        let seen = device.seen().await;
        assert!(seen.record_snapshots.contains_key(&fresh));
        assert!(seen.record_snapshots.contains_key(&owned));
        assert!(seen.record_snapshots.contains_key(&guest));
        let earlier = wire.kept(owned).await;
        assert!(!earlier.is_empty());
        drop((device, peer, live));

        let recovered = DbPool::connect_with(options.database(&snapshot)).await?;
        restore::end_access(&recovered).await?;
        let restored = server(recovered.clone(), settings).await;
        let owner = login(&restored, "gardener", PASSWORD).await;
        let restarted = resume(&copies[0], &restored, &owner);
        let reopened = Engine::open(restarted.clone(), me(&owner), keys, Some(seen))
            .await
            .expect("same-key device reopens after restore");
        assert_eq!(
            try_ask(&reopened, "GET", &tasks, "", Value::Null)
                .await
                .status,
            404
        );
        assert_eq!(restarted.kept(owned).await, earlier);

        let (archive, _) = reopened
            .previous_backup()
            .await
            .expect("earlier owner copy");
        let (preview, plan) =
            milestones_backup::merge::plan(Cursor::new(archive), me(&owner).id, |_, _| Ok(None))
                .expect("earlier archive passes merge validation");
        assert!(preview.full_digest.is_none());
        assert_eq!(plan.data().goals.len(), 1);
        assert_eq!(plan.data().goals[0].record().id(), fresh);
        assert_eq!((plan.data().projects.len(), plan.data().work.len()), (1, 1));
        assert_eq!(plan.data().projects[0].id(), owned);
        assert_eq!(plan.data().projects[0].fields().title, "Orchard");
        assert_eq!(plan.data().work[0].1.fields().title, "Plant pear trees");
        assert!(lies::sealed_in(&recovered, owned).await.is_empty());
        assert!(!lies::has_key(&recovered, owned, me(&member).id).await);
        Ok::<(), BoxError>(())
    }))
    .catch_unwind()
    .await;
    finish_snapshot(&mut admin, &snapshot, result).await
}

async fn restored_installation(source: DbPool, private: bool) -> Result<(), BoxError> {
    migrate::prepare(&source, true).await?;
    let settings = settings();
    let live = server(source.clone(), settings.clone()).await;
    let member = register(&live, "root", Some(SETUP)).await;
    let owner = register(&live, "gardener", None).await;
    let wires = [line(&live, &owner, false), line(&live, &member, false)];
    let [(first, _), (second, _)] = lies::friends([&wires[0], &wires[1]], [&owner, &member]).await;
    if private {
        let (keys, slots) = new_vault();
        first
            .only_my_devices(keys, slots)
            .await
            .expect("private vault before the backup");
    }
    let old_keys = first.keys().await;
    let old_vault = first.vault().await.expect("backed-up vault");
    let (garden, tasks) = lies::project(&first, "Garden", "Before backup").await;
    let (other, shared_tasks) = lies::project(&first, "Plans", "Original plan").await;
    let mut before_share = lies::sealed_in(&source, other).await;
    before_share.sort_unstable();
    lies::project(&second, "Personal", "Before the share").await;

    // The router also owns a separate pool for key writes. Release every transport
    // before PostgreSQL copies the source, keeping just the devices' sealed caches.
    let copies = wires.map(|wire| wire.copies);
    drop((first, second, live));
    let options = source.connect_options().as_ref().clone();
    let mut admin = PgConnection::connect_with(&options.clone().database("postgres")).await?;
    let snapshot = create_snapshot(source, &options, &mut admin).await?;
    let result = AssertUnwindSafe(async {
        let current = DbPool::connect_with(options.clone()).await?;
        let live = server(current.clone(), settings.clone()).await;

        // A second device goes offline before the key change. Its copy is readable
        // with the restored key, while the later device must retain its sealed copy.
        let offline = line(&live, &owner, false);
        let laptop = Engine::open(offline.clone(), me(&owner), old_keys.clone(), None)
            .await
            .expect("opens before rotation");
        let later_title = "Later private edit";
        rename(&laptop, garden, later_title).await;
        laptop.sync().await.expect("private edit cached");
        let laptop_seen = laptop.seen().await;
        drop(laptop);

        let owner_line = resume(&copies[0], &live, &owner);
        let member_line = resume(&copies[1], &live, &member);
        let latest_owner = Engine::open(owner_line.clone(), me(&owner), old_keys.clone(), None)
            .await
            .expect("live vault opens");
        let later_member = Engine::connect(member_line.clone(), me(&member), None, None)
            .await
            .expect("member opens");
        let (new_keys, slots) = new_vault();
        latest_owner
            .replace_key(new_keys.clone(), slots)
            .await
            .expect("key changed after backup");
        for (engine, peer) in [
            (&latest_owner, me(&member).id),
            (&later_member, me(&owner).id),
        ] {
            let contact = engine.key_of(peer).await.expect("lookup").expect("contact");
            engine
                .accept_key(peer, &contact.code, true)
                .await
                .expect("verified contact");
        }
        rename(&latest_owner, garden, "Edited after rotation").await;
        lies::share(&latest_owner, other, "root", &later_member).await;
        latest_owner.sync().await.expect("share sent");
        later_member.sync().await.expect("new share received");
        let shared = lies::space_of(&current, other).await;
        append(&later_member, other, &shared_tasks, "Later shared edit").await;
        later_member.sync().await.expect("shared edit cached");
        latest_owner
            .sync()
            .await
            .expect("shared edit read by owner");
        let owner_private = owner_line.kept(me(&owner).id).await;
        let member_shared = member_line.kept(shared).await;
        assert!(!owner_private.is_empty() && !member_shared.is_empty());
        let next_seen = latest_owner.seen().await;
        let member_seen = later_member.seen().await;
        let member_keys = later_member.keys().await;
        assert_ne!(
            old_vault.kid,
            latest_owner.vault().await.expect("renewed vault").kid
        );

        let recovered = DbPool::connect_with(options.database(&snapshot)).await?;
        restore::end_access(&recovered).await?;
        let restored = server(recovered.clone(), settings).await;
        let owner = login(&restored, "gardener", PASSWORD).await;
        let member = login(&restored, "root", PASSWORD).await;
        let active = if private {
            Engine::open(
                line(&restored, &owner, false),
                me(&owner),
                old_keys.clone(),
                None,
            )
            .await
        } else {
            Engine::connect(line(&restored, &owner, false), me(&owner), None, None).await
        }
        .expect("a device with no later memory opens the snapshot");
        assert_eq!(active.vault().await.expect("restored header"), old_vault);
        assert!(active.seen().await.sharing.is_some());
        rename(&active, garden, "Current server version").await;
        append(&active, garden, &tasks, "New task after restore").await;
        let wire = resume(&copies[0], &restored, &owner);
        let reopened = Engine::connect(
            wire.clone(),
            me(&owner),
            Some(new_keys),
            Some(next_seen.clone()),
        )
        .await;
        let reopened = if private {
            assert!(matches!(reopened, Err(Fault::Vault(VaultError::Rollback))));
            Engine::review_private_restore(
                wire.clone(),
                me(&owner),
                old_keys.clone(),
                next_seen,
                &old_vault,
            )
            .await
            .expect("owner confirmed the older private vault")
        } else {
            reopened.expect("default access opens again without a key prompt")
        };

        let member_wire = resume(&copies[1], &restored, &member);
        let viewer = Engine::connect(
            member_wire,
            me(&member),
            Some(member_keys),
            Some(member_seen),
        )
        .await
        .expect("the newer member device opens after the restore");
        assert_eq!(
            data(
                &get(&reopened, &format!("{PROJECTS}/{garden}")).await,
                "title"
            ),
            "Current server version"
        );
        assert_eq!(
            titles(&reopened, &tasks).await,
            titles(&active, &tasks).await
        );
        assert_eq!(
            titles(&active, &tasks).await,
            ["Before backup", "New task after restore"]
        );
        assert_eq!(owner_line.kept(me(&owner).id).await, owner_private);
        assert_ne!(*wire.identity.borrow(), *owner_line.identity.borrow());
        assert!(
            reopened
                .problems()
                .await
                .iter()
                .any(|issue| issue.code == "WENT_BACK" && issue.account.is_none())
        );
        assert!(reopened.previous_backup().await.is_err());
        let again = Engine::connect(
            resume(&copies[0], &restored, &owner),
            me(&owner),
            Some(old_keys.clone()),
            Some(reopened.seen().await),
        )
        .await
        .expect("the confirmed history reopens without another prompt");
        assert!(
            again
                .problems()
                .await
                .iter()
                .any(|issue| issue.code == "WENT_BACK")
        );
        assert_eq!(owner_line.kept(me(&owner).id).await, owner_private);

        let laptop = Engine::open(
            resume(&offline.copies, &restored, &owner),
            me(&owner),
            old_keys.clone(),
            Some(laptop_seen.clone()),
        )
        .await;
        let laptop = if private {
            assert!(matches!(
                laptop,
                Err(Fault::Vault(VaultError::Restored | VaultError::Rollback))
            ));
            Engine::review_private_restore(
                resume(&offline.copies, &restored, &owner),
                me(&owner),
                old_keys,
                laptop_seen,
                &old_vault,
            )
            .await
            .expect("same-key device confirmed the restored history")
        } else {
            laptop.expect("the server-readable vault opens without another prompt")
        };
        assert_eq!(
            data(
                &get(&laptop, &format!("{PROJECTS}/{garden}")).await,
                "title"
            ),
            "Current server version"
        );
        let (earlier, _) = laptop
            .previous_backup()
            .await
            .expect("older private copy remains");
        assert!(
            earlier
                .windows(later_title.len())
                .any(|part| part == later_title.as_bytes())
        );

        assert_eq!(
            try_ask(&viewer, "GET", &shared_tasks, "", Value::Null)
                .await
                .status,
            404
        );
        assert_eq!(member_line.kept(shared).await, member_shared);
        assert!(
            viewer
                .problems()
                .await
                .iter()
                .any(|issue| issue.code == "WENT_BACK")
        );
        assert_eq!(titles(&active, &shared_tasks).await, ["Original plan"]);
        assert!(!lies::has_key(&recovered, shared, me(&member).id).await);
        let mut restored_rows = lies::sealed_in(&recovered, shared).await;
        restored_rows.sort_unstable();
        assert_eq!(restored_rows, before_share);
        Ok::<(), BoxError>(())
    })
    .catch_unwind()
    .await;
    finish_snapshot(&mut admin, &snapshot, result).await
}

async fn finish_snapshot(
    admin: &mut PgConnection,
    snapshot: &str,
    result: std::thread::Result<Result<(), BoxError>>,
) -> Result<(), BoxError> {
    admin
        .execute(sqlx::AssertSqlSafe(format!(
            "DROP DATABASE \"{snapshot}\" WITH (FORCE)"
        )))
        .await?;
    match result {
        Ok(result) => result,
        Err(panic) => resume_unwind(panic),
    }
}

fn resume(copies: &Rc<RefCell<Copies>>, router: &axum::Router, session: &Value) -> Line {
    let mut resumed = line(router, session, false);
    resumed.copies = Rc::clone(copies);
    resumed
}

async fn rename(device: &Engine<Line>, project: Uuid, title: &str) {
    let path = format!("{PROJECTS}/{project}");
    let saved = get(device, &path).await;
    ask(
        device,
        "PATCH",
        &path,
        data(&saved, "revision"),
        json!({"title":title}),
    )
    .await;
}

async fn append(device: &Engine<Line>, project: Uuid, tasks: &str, title: &str) {
    let saved = get(device, &format!("{PROJECTS}/{project}")).await;
    ask(
        device,
        "POST",
        tasks,
        data(&saved, "revision"),
        json!({"title":title}),
    )
    .await;
}
