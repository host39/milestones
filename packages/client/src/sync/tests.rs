use jiff::Timestamp;
use milestones_contracts::sealed::{EnvelopeDto, PersonDto, SpaceMemberDto};
use milestones_core::domains::sealed::{MAX_CHANGES, MAX_SEALED_BODY};
use milestones_core::{Goal, Record};
use rsauth::vault::Keys;

use super::*;
use crate::keys::{Circle, Ring};
use crate::sync::send::MAX_UPLOAD;

#[test]
fn matching_foreign_rows_cannot_replace_or_remove_an_owned_goal() {
    let owner = Uuid::from_u128(1);
    let guest = Uuid::from_u128(2);
    let owned_space = Uuid::from_u128(3);
    let foreign_space = Uuid::from_u128(4);
    let record = Record::new(owner, None, Timestamp::UNIX_EPOCH).expect("goal record");
    let key = ("goal", record.id());
    let store = Store::default();
    let ring = Ring::new(Keys::generate(&mut crate::random), &[]).expect("keys");
    let circle = Circle::new(&owner.to_string()).expect("sharing identity");
    let mut state = State::new(owner, ring, 1, circle);
    for (space, account, target, role) in [
        (owned_space, owner, record.id(), RoleDto::Owner),
        (foreign_space, guest, Uuid::from_u128(5), RoleDto::Viewer),
    ] {
        let mut held = Held::new(
            SpaceDto {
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
            },
            None,
        );
        held.records.insert(
            key,
            Kept {
                version: 1,
                kid: space.to_string(),
                removed: false,
                usable: true,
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
    Held::new(info, None)
}

fn live_record() -> Kept {
    Kept {
        version: 1,
        kid: "current".to_owned(),
        removed: false,
        usable: true,
    }
}

#[test]
fn a_saved_name_follows_the_confirmed_group_key() {
    let mut held = project();
    let owner = held.info.owner.id;
    let contact = Uuid::from_u128(4);
    let account = contact.to_string();
    let ring = Ring::new(Keys::generate(&mut crate::random), &[]).expect("keys");
    let mut circle = Circle::new(&owner.to_string()).expect("owner");
    let key = Circle::new(&account).expect("contact").identity.public();
    circle.trust.accept(&account, &key, true).expect("accepted");
    let fingerprint = key.fingerprint(&account).expect("fingerprint");
    let seats = [
        rsauth::vault::Seat {
            account: owner.to_string(),
            key: circle.identity.public(),
            manager: true,
        },
        rsauth::vault::Seat {
            account: account.clone(),
            key,
            manager: false,
        },
    ];
    let (group, _) = circle
        .identity
        .create_group(
            &mut crate::random,
            &ring.current,
            &mut circle.trust,
            &held.info.id.to_string(),
            &seats,
        )
        .expect("group");
    held.group = Some(group);
    let mut state = State::new(owner, ring, 1, circle);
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
    let mut state = State::new(account, ring, 1, circle);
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
fn an_open_group_keeps_its_owner_kind_and_target_when_its_project_moves() {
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
fn a_direct_invitation_waits_for_the_target_in_its_own_space() {
    let mut held = project();
    let key = ("project", Uuid::from_u128(3));
    assert!(held.ready_to_invite(&key, true));
    held.info.members.push(SpaceMemberDto {
        person: PersonDto {
            id: Uuid::from_u128(4),
            name: "Reader".to_owned(),
            username: None,
        },
        role: RoleDto::Viewer,
        joined: false,
        inherited: false,
    });
    assert!(!held.ready_to_invite(&key, false));
    held.records.insert(key, live_record());
    assert!(!held.ready_to_invite(&key, true));
    assert!(held.ready_to_invite(&key, false));
    held.records.get_mut(&key).expect("target").usable = false;
    assert!(!held.ready_to_invite(&key, false));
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
    let mut held = Held::new(space, None);
    let live = || Kept {
        version: 1,
        kid: "current".to_owned(),
        removed: false,
        usable: true,
    };
    held.records.insert(key, live());
    let repair = held.unverified_removal(key, &forged).expect("repair");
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
    assert!(held.unverified_removal(key, &forged).is_none());
    assert!(held.live(&key).is_some_and(|kept| !kept.usable));
}
