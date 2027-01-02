use jiff::Timestamp;
use milestones_contracts::sealed::{EnvelopeDto, PersonDto};
use milestones_core::domains::sealed::{MAX_CHANGES, MAX_SEALED_BODY};
use milestones_core::{Goal, Record};
use rsauth::vault::{Access, Caller, Changed, Keys, Memory, Operation, People, Planned};

use super::*;
use crate::keys::{Circle, Ring};
use crate::sync::send::MAX_UPLOAD;

#[test]
fn matching_foreign_rows_cannot_replace_or_remove_an_owned_goal() {
    let owner = Uuid::from_u128(1);
    let guest = Uuid::from_u128(2);
    let foreign_space = Uuid::from_u128(4);
    let record = Record::new(owner, None, Timestamp::UNIX_EPOCH).expect("goal record");
    let owned_space = record.id();
    let key = ("goal", owned_space);
    let store = Store::default();
    let ring = Ring::new(Keys::generate(&mut crate::random), &[]).expect("keys");
    let circle = Circle::new(&owner.to_string()).expect("sharing identity");
    let mut state = State::new(owner, ring, Memory::new(), circle);
    for (space, account, target, role) in [
        (owned_space, owner, record.id(), RoleDto::Owner),
        (foreign_space, guest, Uuid::from_u128(5), RoleDto::Viewer),
    ] {
        let mut held = Held::new(SpaceDto {
            id: space,
            owner: PersonDto {
                id: account,
                name: String::new(),
                username: None,
            },
            target: Some(SpaceTargetDto {
                kind: SharedKindDto::Goal,
                id: target,
                goal_id: None,
            }),
            role,
            seq: 1,
            history: Uuid::nil(),
            previous_history: None,
            restore_seq: 0,
            members: Vec::new(),
        });
        held.records.insert(
            key,
            Kept {
                version: 1,
                kid: space.to_string(),
                removed: false,
                usable: true,
                witness: None,
            },
        );
        state.spaces.insert(space, held);
    }
    state.show_spaces(&store);
    let goal =
        |title| serde_json::to_string(&Goal::new(record, title).expect("goal")).expect("JSON");
    state.unapplied = vec![
        Opened {
            space: foreign_space,
            owner: guest,
            key,
            content: Some(goal("Other space")),
        },
        Opened {
            space: owned_space,
            owner,
            key,
            content: Some(goal("My goal")),
        },
    ];
    state.apply(&store);
    let contents = || {
        store
            .content(key.0, key.1)
            .expect("goal")
            .expect("kept")
            .bytes
    };
    assert_eq!(read_title(&contents()).as_deref(), Some("My goal"));
    assert!(!state.spaces[&foreign_space].records[&key].usable);

    state.unapplied.push(Opened {
        space: foreign_space,
        owner: guest,
        key,
        content: None,
    });
    state.apply(&store);
    assert_eq!(read_title(&contents()).as_deref(), Some("My goal"));
}

#[test]
fn one_edit_takes_one_route_or_is_refused_before_sending() {
    let route = |count, bytes| Upload::Action.route(count, bytes).expect("fits");
    assert_eq!(route(MAX_CHANGES, MAX_UPLOAD), "changes");
    assert_eq!(route(MAX_CHANGES + 1, 200_000), "restore");
    assert_eq!(route(10, MAX_UPLOAD + 1), "restore");
    assert_eq!(route(1200, MAX_SEALED_BODY), "restore");
    assert_eq!(Upload::Whole.route(1, 1).expect("restore"), "restore");
    let refused = Upload::Action.route(1200, MAX_SEALED_BODY + 1);
    assert_eq!(
        refused.expect_err("too large").code(),
        "SEALED_CHANGE_TOO_LARGE"
    );
}

fn project() -> Held {
    let info = SpaceDto {
        id: Uuid::from_u128(1),
        history: Uuid::from_u128(8),
        previous_history: None,
        restore_seq: 0,
        owner: PersonDto {
            id: Uuid::from_u128(2),
            name: "Owner".to_owned(),
            username: None,
        },
        role: RoleDto::Owner,
        members: Vec::new(),
        seq: 0,
        target: Some(SpaceTargetDto {
            kind: SharedKindDto::Project,
            id: Uuid::from_u128(3),
            goal_id: None,
        }),
    };
    Held::new(info)
}

fn live_record() -> Kept {
    Kept {
        version: 1,
        kid: "current".to_owned(),
        removed: false,
        usable: true,
        witness: None,
    }
}

#[test]
fn a_saved_name_follows_the_confirmed_group_key() {
    let held = project();
    let owner = held.info.owner.id;
    let contact = Uuid::from_u128(4);
    let account = contact.to_string();
    let ring = Ring::new(Keys::generate(&mut crate::random), &[]).expect("keys");
    let mut circle = Circle::new(&owner.to_string()).expect("owner");
    let key = Circle::new(&account).expect("contact").identity.public();
    circle.trust.accept(&account, &key, true).expect("accepted");
    let fingerprint = key.fingerprint(&account).expect("fingerprint");
    let mut state = State::new(owner, ring, Memory::new(), circle);
    let id = held.info.id.to_string();
    let people = People::from([(account.clone(), Some(key))]);
    let operations = [
        Operation::Create {
            group: id.clone(),
            parent: None,
        },
        Operation::Share {
            group: id,
            people: vec![account.clone()],
            inside: Vec::new(),
        },
    ];
    let caller = Caller {
        identity: &state.circle.identity,
        keys: &state.ring.current,
        access: Access::Server,
    };
    let Planned::Ready(plan) = state
        .groups
        .plan(
            &mut crate::random,
            caller,
            (&state.circle.trust, 0),
            &operations,
            &people,
        )
        .unwrap()
    else {
        panic!("expected a new group");
    };
    state.groups.done(
        &mut state.circle.trust,
        *plan,
        &Changed {
            history: Uuid::now_v7().to_string(),
            position: 1,
            revision: None,
        },
    );
    let id = held.info.target.expect("target").id;
    state.spaces.insert(held.info.id, held);
    let store = Store::default();
    assert!(state.saved_names(&store, Some(id)).is_empty());
    store
        .remember_contact(owner, fingerprint, "Morgan".to_owned())
        .expect("remembered");
    let names = state.saved_names(&store, Some(id));
    assert_eq!(names[&(Shared::Project(id), contact)], "Morgan");
    assert!(
        state
            .saved_names(&store, Some(Uuid::from_u128(9)))
            .is_empty()
    );
    let next = Circle::new(&account)
        .expect("replacement")
        .identity
        .public();
    state
        .circle
        .trust
        .accept(&account, &next, true)
        .expect("accepted");
    state.people.insert(account, Some(next));
    assert!(state.saved_names(&store, Some(id)).is_empty());
}

#[test]
fn a_space_waits_for_its_last_unreadable_row_before_retiring() {
    let mut held = project();
    let project = ("project", Uuid::from_u128(3));
    let task = ("work", Uuid::from_u128(4));
    held.records.insert(project, live_record());
    held.records.insert(task, live_record());
    held.records.get_mut(&task).expect("task").usable = false;
    held.records.get_mut(&project).expect("moved").removed = true;
    assert!(held.has_live_records());
    held.records.get_mut(&task).expect("removed").removed = true;
    assert!(!held.has_live_records());
}

#[test]
fn a_shared_project_needs_its_own_row_once_uploads_begin() {
    let account = Uuid::from_u128(5);
    let ring = Ring::new(Keys::generate(&mut crate::random), &[]).expect("keys");
    let circle = Circle::new(&account.to_string()).expect("sharing identity");
    let mut state = State::new(account, ring, Memory::new(), circle);
    let mut held = project();
    held.info.role = RoleDto::Viewer;
    let id = held.info.id;
    state.spaces.insert(id, held);
    state.check_targets();
    let held = state.spaces.get_mut(&id).expect("empty space");
    held.records
        .insert(("work", Uuid::from_u128(4)), live_record());
    state.check_targets();
    assert!(!state.spaces.contains_key(&id));
    assert_eq!(state.closed[0].code, "CLOSED");

    // The next complete read can open immediately. Moving the project later
    // keeps a record of the original target.
    state.closed.clear();
    let mut held = project();
    held.info.role = RoleDto::Viewer;
    let key = ("project", Uuid::from_u128(3));
    held.records.insert(key, live_record());
    held.records
        .insert(("work", Uuid::from_u128(4)), live_record());
    state.spaces.insert(id, held);
    state.check_targets();
    let held = state.spaces.get_mut(&id).expect("shared project");
    held.records.get_mut(&key).expect("moved").removed = true;
    state.check_targets();
    assert!(state.spaces.contains_key(&id));
    assert!(state.closed.is_empty());
}

#[test]
fn a_group_keeps_its_owner_kind_and_target_when_its_project_moves() {
    let held = project();
    let mut next = held.info.clone();
    next.target.as_mut().expect("project").goal_id = Some(Uuid::from_u128(4));
    assert!(held.continues_as(&next));
    next.owner.id = Uuid::from_u128(5);
    assert!(!held.continues_as(&next));
    let mut next = held.info.clone();
    next.target.as_mut().expect("project").kind = SharedKindDto::Goal;
    assert!(!held.continues_as(&next));
    let mut next = held.info.clone();
    next.target.as_mut().expect("project").id = Uuid::from_u128(6);
    assert!(!held.continues_as(&next));
}

#[test]
fn only_a_known_active_private_record_is_scheduled_for_repair() {
    let account = Uuid::now_v7();
    let key = ("work", Uuid::now_v7());
    let forged = SealedRecordDto {
        cached_history: None,
        kind: key.0.to_owned(),
        id: key.1,
        seq: 2,
        version: 2,
        content: EnvelopeDto {
            kid: "current".to_owned(),
            sealed: "forged".to_owned(),
        },
        removed: true,
        file_id: None,
    };
    let space = SpaceDto {
        id: account,
        history: Uuid::now_v7(),
        previous_history: None,
        restore_seq: 0,
        owner: PersonDto {
            id: account,
            name: "Owner".to_owned(),
            username: None,
        },
        target: None,
        role: RoleDto::Owner,
        seq: 2,
        members: Vec::new(),
    };
    let mut held = Held::new(space);
    let live = || Kept {
        version: 1,
        kid: "current".to_owned(),
        removed: false,
        usable: true,
        witness: None,
    };
    held.records.insert(key, live());
    let repair = held.unverified_removal(key, &forged, true).expect("repair");
    assert_eq!(
        (repair.space, repair.key, repair.version),
        (account, key, 2)
    );
    assert!(held.live(&key).is_some_and(|kept| kept.usable));
    assert!(held.copy == Copy::Dropped);

    held.info.id = Uuid::now_v7();
    held.info.target = Some(SpaceTargetDto {
        kind: SharedKindDto::Project,
        id: Uuid::now_v7(),
        goal_id: None,
    });
    held.records.insert(key, live());
    assert!(held.unverified_removal(key, &forged, false).is_none());
    assert!(held.live(&key).is_some_and(|kept| !kept.usable));

    held.copy = Copy::Preserved;
    held.records.insert(key, live());
    assert!(held.unverified_removal(key, &forged, true).is_none());
    assert!(held.has_preserved_copy());
}

#[test]
fn account_recovery_only_waits_for_owned_copies() {
    let account = Uuid::from_u128(20);
    let other = Uuid::from_u128(21);
    let first = Uuid::from_u128(22);
    let second = Uuid::from_u128(23);
    let ring = Ring::new(Keys::generate(&mut crate::random), &[]).expect("keys");
    let circle = Circle::new(&account.to_string()).expect("sharing identity");
    let mut state = State::new(account, ring, Memory::new(), circle);
    let held = |id, owner, role| {
        let mut copy = Held::new(SpaceDto {
            id,
            owner: PersonDto {
                id: owner,
                name: String::new(),
                username: None,
            },
            target: Some(SpaceTargetDto {
                kind: SharedKindDto::Project,
                id,
                goal_id: None,
            }),
            role,
            seq: 1,
            history: Uuid::from_u128(24),
            previous_history: None,
            restore_seq: 0,
            members: Vec::new(),
        });
        copy.copy = Copy::Preserved;
        copy
    };
    state
        .spaces
        .insert(first, held(first, other, RoleDto::Viewer));
    state
        .require_recovered()
        .expect("another owner’s copy cannot block this account");
    state
        .deferred
        .insert(second, held(second, account, RoleDto::Owner));
    let error = state
        .require_recovered()
        .expect_err("keep an unavailable owned copy");
    assert_eq!(error.code(), "RECOVERY_PENDING");
}

#[test]
fn an_earlier_owned_copy_requires_the_saved_ring_and_exact_rows() {
    let account = Uuid::from_u128(30);
    let group_history = Uuid::from_u128(31).to_string();
    let history = Uuid::from_u128(32);
    let account_id = account.to_string();
    let ring = Ring::new(Keys::generate(&mut crate::random), &[]).expect("account key");
    let circle = Circle::new(&account_id).expect("sharing identity");
    let mut state = State::new(account, ring, Memory::new(), circle);
    let mut held = project();
    held.info.owner.id = account;
    held.info.history = history;
    held.copy = Copy::Preserved;
    let id = held.info.id;
    let group = id.to_string();
    let mut round = state.groups.begin(Access::Server, &state.circle.trust);
    assert!(
        !round
            .add(
                &state.ring.current,
                rsauth::vault::GroupPage {
                    history: group_history.clone(),
                    kid: state.ring.current.kid().to_string(),
                    position: 0,
                    revision: 0,
                    more: false,
                    after_group: None,
                    groups: Vec::new(),
                    gone: Vec::new(),
                }
            )
            .unwrap()
    );
    state
        .groups
        .apply(
            Caller {
                identity: &state.circle.identity,
                keys: &state.ring.current,
                access: Access::Server,
            },
            &mut state.circle.trust,
            round,
        )
        .unwrap();
    let Planned::Ready(plan) = state
        .groups
        .plan(
            &mut crate::random,
            state.caller(),
            (&state.circle.trust, 0),
            &[Operation::Create {
                group: group.clone(),
                parent: None,
            }],
            &People::new(),
        )
        .unwrap()
    else {
        panic!("expected a new group");
    };
    state.groups.done(
        &mut state.circle.trust,
        *plan,
        &Changed {
            history: group_history,
            position: 1,
            revision: None,
        },
    );
    let plaintext = r#"{"title":"Reviewed project"}"#;
    let keys = state.groups.group(&group).unwrap().keys();
    let envelope = crate::keys::seal(keys, id, "project", id, 1, plaintext).unwrap();
    let snapshot = state
        .groups
        .record_snapshot(
            rsauth::vault::SnapshotScope {
                account: &account_id,
                group: &group,
                feed: &history.to_string(),
                boundary: "1//owned-project",
            },
            None,
            [rsauth::vault::SnapshotRecord {
                group: &group,
                kind: "project",
                id: &group,
                version: "1/1/false/",
                envelope: &envelope,
            }],
        )
        .unwrap();
    state.record_snapshots.insert(
        id,
        crate::keys::SpaceSnapshot {
            history,
            seq: 1,
            goal_id: None,
            owned_kind: Some(SharedKindDto::Project),
            sealed: snapshot
                .seal(&mut crate::random, &state.ring.current)
                .unwrap(),
        },
    );
    state.sealed_groups = Some(
        state
            .groups
            .seal(&mut crate::random, &state.ring.current, &account_id)
            .unwrap(),
    );
    state.spaces.insert(id, held);
    state.keep_earlier_group_ring();
    let earlier = EarlierRings::new();
    state.groups = rsauth::vault::KeyRing::new();
    let mut row = SealedRecordDto {
        cached_history: Some(history),
        kind: "project".to_owned(),
        id,
        version: 1,
        seq: 1,
        content: EnvelopeDto {
            kid: envelope.kid,
            sealed: envelope.sealed,
        },
        removed: false,
        file_id: None,
    };
    assert_eq!(
        state
            .open_earlier_group_copy(id, std::slice::from_ref(&row), &earlier)
            .unwrap(),
        [plaintext]
    );
    row.version += 1;
    assert!(
        state
            .open_earlier_group_copy(id, std::slice::from_ref(&row), &earlier)
            .is_err()
    );
    row.version -= 1;
    state.spaces.get_mut(&id).unwrap().info.owner.id = Uuid::from_u128(33);
    assert!(
        state
            .open_earlier_group_copy(id, std::slice::from_ref(&row), &earlier)
            .is_err()
    );

    state.spaces.remove(&id);
    state.restore_pull = true;
    state.preserve_missing(&HashSet::from([id]));
    assert!(state.lost_copies.is_empty());
    assert!(state.may_rewind_private_copy(true));
    state.preserve_missing(&HashSet::new());
    assert_eq!(state.earlier_copies(), [(id, Uuid::nil())]);
    assert!(state.seen().lost_copies.contains(&id));
    assert!(!state.may_rewind_private_copy(true));
    assert!(state.require_recovered().is_err());
    assert_eq!(
        state
            .open_earlier_group_copy(id, std::slice::from_ref(&row), &earlier)
            .unwrap(),
        [plaintext]
    );

    let mut newer = state.seen();
    newer.record_snapshots.get_mut(&id).unwrap().seq += 1;
    let mut unverified = row.clone();
    unverified.seq += 1;
    assert!(
        state
            .open_newer_local_copy(id, &[unverified], &newer, &EarlierRings::new())
            .is_err()
    );

    state.record_snapshots.get_mut(&id).unwrap().owned_kind = Some(SharedKindDto::Goal);
    assert!(state.owned_snapshot_target(id, &earlier).is_none());
    assert!(state.open_earlier_group_copy(id, &[row], &earlier).is_err());
}
