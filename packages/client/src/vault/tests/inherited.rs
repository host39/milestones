use std::cell::{Cell, RefCell};

use jiff::Timestamp;
use milestones_contracts::sealed::{
    EnvelopeDto, PersonDto, ReadRecordsRequest, SealedRecordDto, SpaceDto, SpaceMemberDto,
    SpaceTargetDto, SpacesDto,
};
use milestones_contracts::{RoleDto, SharedKindDto};
use milestones_core::{Goal, ProjectFields, ProjectHeader, Record};
use milestones_device::{Store, rows::ProjectRow};
use rsauth::vault::{
    Access, Caller, Changed, GroupPage, GroupState, Identity, KeyRing, Keys, Memory, Operation,
    PastKey, People, Person, Planned, Trust, VaultError,
};
use serde_json::json;
use uuid::Uuid;

use crate::fault::Fault;
use crate::keys::{Circle, GROUPS, Ring, Seen, seal};
use crate::random;
use crate::server::{Api, Call, Payload, Reply, Server};
use crate::state::State;
use crate::sync::SEALED;
use crate::vault::tests::{TestServer, header, run};
use crate::vault::{read_group_round, ready};

struct ParentedGroup {
    owner: Uuid,
    reader: Uuid,
    parent: Uuid,
    child: Uuid,
    circle: Circle,
    reader_keys: Keys,
    parent_keys: Keys,
    child_keys: Keys,
    previous_child_key: Option<String>,
    page: GroupPage,
}

fn parented_group(direct: bool, inherited: bool, rotated: bool) -> ParentedGroup {
    let owner = Uuid::now_v7().to_string();
    let reader = Uuid::now_v7().to_string();
    let parent = Uuid::now_v7().to_string();
    let child = Uuid::now_v7().to_string();
    let history = Uuid::now_v7().to_string();
    let owner_identity = Identity::generate(&mut random, &owner).unwrap();
    let mut circle = Circle::new(&reader).expect("reader sharing identity");
    let owner_keys = Keys::generate(&mut random);
    let reader_keys = Keys::generate(&mut random);
    let owner_caller = Caller {
        identity: &owner_identity,
        keys: &owner_keys,
        access: Access::Server,
    };
    let mut owner_trust = Trust::new();
    let mut owner_ring = KeyRing::new();
    let mut people = People::new();
    let mut invited = Vec::new();
    if inherited {
        people.insert(reader.clone(), Some(circle.identity.public()));
        invited.push(reader.clone());
    }
    let operations = [
        Operation::Create {
            group: parent.clone(),
            parent: None,
        },
        Operation::Share {
            group: parent.clone(),
            people: invited,
            inside: Vec::new(),
        },
    ];
    let Planned::Ready(plan) = owner_ring
        .plan(
            &mut random,
            owner_caller,
            (&owner_trust, 0),
            &operations,
            &people,
        )
        .expect("share parent")
    else {
        panic!("expected a new parent");
    };
    let parent_keys = plan.group(&parent).unwrap().keys().clone();
    let shared = plan.request().groups[0].clone();
    owner_ring.done(
        &mut owner_trust,
        *plan,
        &Changed {
            history: history.clone(),
            position: 1,
            revision: None,
        },
    );
    let parent_state = |account: &str| GroupState {
        id: parent.clone(),
        own: None,
        headers: shared.headers.clone(),
        grant: shared
            .grants
            .iter()
            .find(|grant| grant.account == account)
            .map(|grant| grant.sealed.clone()),
        slot: None,
        accepted: true,
        members: vec![
            Person {
                account: owner.clone(),
                accepted: true,
                open: true,
                signing: owner_identity.public().signing,
                fingerprint: owner_identity.public().fingerprint(&owner).unwrap(),
                vouch: None,
            },
            Person {
                account: reader.clone(),
                accepted: true,
                open: false,
                signing: circle.identity.public().signing,
                fingerprint: circle.identity.public().fingerprint(&reader).unwrap(),
                vouch: None,
            },
        ],
        past: Vec::new(),
        rest: None,
    };
    let page = |keys: &Keys, groups: Vec<GroupState>| GroupPage {
        history: history.clone(),
        kid: keys.kid().to_string(),
        position: 1,
        revision: 0,
        more: false,
        after_group: None,
        groups,
        gone: Vec::new(),
    };
    let mut operations = vec![Operation::Create {
        group: child.clone(),
        parent: Some(parent.clone()),
    }];
    let mut people = People::new();
    if direct {
        people.insert(reader.clone(), Some(circle.identity.public()));
        operations.push(Operation::Add {
            group: child.clone(),
            people: vec![reader.clone()],
        });
    }
    let Planned::Ready(plan) = owner_ring
        .plan(
            &mut random,
            owner_caller,
            (&owner_trust, 0),
            &operations,
            &people,
        )
        .expect("create a group under the shared parent")
    else {
        panic!("an owned parent permits a new child");
    };
    let edit = &plan.request().groups[0];
    assert_eq!(edit.id, child);
    let grant = edit
        .grants
        .iter()
        .find(|grant| grant.account == reader)
        .map(|grant| grant.sealed.clone());
    assert_eq!(grant.is_some(), direct);
    assert!(edit.slot.is_some());
    let members = if direct {
        vec![Person {
            account: reader.clone(),
            accepted: true,
            open: false,
            signing: circle.identity.public().signing,
            fingerprint: circle.identity.public().fingerprint(&reader).unwrap(),
            vouch: None,
        }]
    } else {
        Vec::new()
    };
    let mut child_state = GroupState {
        id: child.clone(),
        own: None,
        headers: edit.headers.clone(),
        grant,
        slot: edit.slot.clone(),
        accepted: true,
        members,
        past: Vec::new(),
        rest: None,
    };
    let mut child_keys = plan.group(&child).expect("planned child").keys().clone();
    let mut previous_child_key = None;
    if rotated {
        owner_ring.done(
            &mut owner_trust,
            *plan,
            &Changed {
                history: history.clone(),
                position: 2,
                revision: None,
            },
        );
        let Planned::Ready(next) = owner_ring
            .plan(
                &mut random,
                owner_caller,
                (&owner_trust, 0),
                &[Operation::Renew {
                    group: child.clone(),
                }],
                &people,
            )
            .expect("renew the child")
        else {
            panic!("the owner can renew the child");
        };
        let changed = &next.request().groups[0];
        let past = changed.past.as_ref().expect("retained child key");
        previous_child_key = Some(child_keys.kid().to_string());
        child_keys = next.group(&child).expect("renewed child").keys().clone();
        child_state.past.push(PastKey {
            kid: past.kid.clone(),
            next_kid: child_keys.kid().to_string(),
            wrap: past.wrap.clone(),
        });
        child_state.headers.extend(changed.headers.clone());
        child_state.slot.clone_from(&changed.slot);
    }
    circle
        .trust
        .accept(&owner, &owner_identity.public(), true)
        .expect("accept owner");
    let mut groups = vec![child_state];
    if inherited {
        groups.push(parent_state(&reader));
    }
    let mut reader_page = page(&reader_keys, groups);
    if rotated {
        reader_page.position = 3;
    }
    ParentedGroup {
        owner: owner.parse().unwrap(),
        reader: reader.parse().unwrap(),
        parent: parent.parse().unwrap(),
        child: child.parse().unwrap(),
        circle,
        parent_keys,
        child_keys,
        previous_child_key,
        page: reader_page,
        reader_keys,
    }
}

#[test]
fn a_reader_opens_a_child_from_its_parent_without_a_direct_grant() {
    let ParentedGroup {
        owner,
        reader,
        parent,
        child,
        circle,
        reader_keys,
        child_keys,
        page,
        ..
    } = parented_group(false, true, false);
    let reader_caller = Caller {
        identity: &circle.identity,
        keys: &reader_keys,
        access: Access::Server,
    };
    let reader_state = TestServer::new(json!(page));
    let mut reader_ring = KeyRing::new();
    assert!(
        run(read_group_round(
            &Api(&reader_state),
            reader_caller,
            0,
            &mut reader_ring,
            &mut Trust::new(),
        ))
        .unwrap()
        .is_empty()
    );
    let opened = reader_ring
        .group(&child.to_string())
        .expect("inherited access");
    assert_eq!(opened.parent(), Some(parent.to_string().as_str()));
    assert_eq!(opened.keys().kid(), child_keys.kid());

    let sealed = reader_ring
        .seal(&mut random, &reader_keys, &reader.to_string())
        .unwrap();
    let mut account_keys = Ring::new(reader_keys, &[]).unwrap();
    account_keys.replace(Keys::generate(&mut random));
    let reopened = account_keys.cached_groups(reader, Some(&sealed));
    assert_eq!(
        reopened
            .group(&child.to_string())
            .expect("restored child")
            .keys()
            .kid(),
        opened.keys().kid()
    );
    let other = account_keys.cached_groups(owner, Some(&sealed));
    assert!(other.group(&child.to_string()).is_none());
}

const PROJECT_TITLE: &str = "Rhubarb shed";

struct PullServer {
    initial: SpacesDto,
    authoritative: SpacesDto,
    page: GroupPage,
    parent: Uuid,
    child: Uuid,
    goal: SealedRecordDto,
    project: SealedRecordDto,
    beyond_snapshot: Option<SealedRecordDto>,
    provider_read: Cell<bool>,
    groups_after_listing: bool,
    spaces_read: Cell<usize>,
    child_read: Cell<bool>,
    keep_child: bool,
    omit_child_end: bool,
    omit_child_start: bool,
    child_cache: RefCell<Vec<SealedRecordDto>>,
    child_checkpoint: Vec<SealedRecordDto>,
    remember: bool,
    seen: RefCell<Option<Seen>>,
}

#[async_trait::async_trait(?Send)]
impl Server for PullServer {
    async fn kept(&self, space: Uuid) -> Vec<SealedRecordDto> {
        if space == self.child {
            self.child_cache.borrow().clone()
        } else {
            Vec::new()
        }
    }

    async fn kept_checkpoint(&self, space: Uuid, history: Uuid, seq: i64) -> Vec<SealedRecordDto> {
        if space == self.child
            && self
                .child_checkpoint
                .last()
                .is_some_and(|row| row.seq == seq && row.cached_history == Some(history))
        {
            self.child_checkpoint.clone()
        } else {
            Vec::new()
        }
    }

    async fn keep(&self, space: Uuid, after: i64, page: &[SealedRecordDto]) -> bool {
        if space != self.child || !self.keep_child {
            return false;
        }
        assert_eq!(after, 0);
        assert_eq!(page.first().map(|record| record.id), Some(self.project.id));
        assert_eq!(page.last().map(|record| record.seq), Some(self.project.seq));
        self.child_cache.replace(page.to_vec());
        true
    }

    async fn remember(&self, seen: &Seen) -> Result<(), Fault> {
        if self.beyond_snapshot.is_none() {
            assert_eq!(!self.child_cache.borrow().is_empty(), self.keep_child);
        }
        if !self.remember {
            return Err(Fault::Offline);
        }
        self.seen.replace(Some(seen.clone()));
        Ok(())
    }

    async fn send(&self, call: Call) -> Option<Reply> {
        let path = call.path.as_str();
        let reply = match (call.method.as_str(), path) {
            ("GET", path) if path == format!("{SEALED}/spaces") => {
                let read = self.spaces_read.get();
                self.spaces_read.set(read + 1);
                assert_eq!(read, 0);
                assert!(self.provider_read.get());
                let spaces = &self.authoritative;
                json!({ "data": spaces })
            }
            ("GET", path) if path.starts_with(&format!("{GROUPS}?")) => {
                let mut page = self.page.clone();
                if self.provider_read.replace(true) {
                    assert!(
                        self.groups_after_listing,
                        "unexpected second provider round"
                    );
                    assert_eq!(self.spaces_read.get(), 1);
                } else {
                    assert_eq!(self.spaces_read.get(), 0);
                    if self.groups_after_listing {
                        page.position = 0;
                        page.groups.clear();
                    }
                }
                if path != format!("{GROUPS}?since=0&seen=0") {
                    let position = page.position;
                    assert_eq!(path, format!("{GROUPS}?since={position}&seen={position}"));
                    page.groups.clear();
                }
                json!({ "data": page })
            }
            ("GET", path)
                if path == format!("{GROUPS}/{}", self.parent)
                    || path == format!("{GROUPS}/{}?from=1", self.parent) =>
            {
                json!({ "data": self.page.groups[1] })
            }
            ("POST", "/api/v1/sealed/records") => {
                assert_eq!(self.spaces_read.get(), 1);
                let Payload::Json(payload) = call.payload else {
                    panic!("record positions")
                };
                let request: ReadRecordsRequest = serde_json::from_str(&payload).unwrap();
                let mut pages = Vec::new();
                for position in request.spaces {
                    if self.omit_child_end
                        && position.id == self.child
                        && position.after == self.project.seq
                    {
                        continue;
                    }
                    if position.id == self.parent {
                        assert_eq!(position.after, 0);
                        pages.push(json!({ "spaceId": self.parent, "records": [self.goal] }));
                    } else {
                        assert_eq!(position.id, self.child);
                        assert_eq!(position.after, self.project.seq - 1);
                        self.child_read.set(true);
                        if self.omit_child_start && position.after == 0 {
                            continue;
                        }
                        let records: Vec<_> = std::iter::once(&self.project)
                            .chain(self.beyond_snapshot.as_ref())
                            .collect();
                        pages.push(json!({ "spaceId": self.child, "records": records }));
                    }
                }
                json!({ "total": pages.len(), "items": pages })
            }
            ("PUT", "/api/auth/sharing") => {
                json!({ "data": { "revision": self.page.revision + 1 } })
            }
            (_, path) => panic!("unexpected {} {path}", call.method),
        };
        Some(Reply::json(200, &reply))
    }
}

fn record<T: serde::Serialize>(
    keys: &Keys,
    space: Uuid,
    kind: &str,
    id: Uuid,
    content: &T,
) -> SealedRecordDto {
    let content = serde_json::to_string(content).expect("record JSON");
    let sealed = seal(keys, space, kind, id, 1, &content).expect("sealed record");
    SealedRecordDto {
        cached_history: None,
        kind: kind.to_owned(),
        id,
        version: 1,
        seq: 1,
        content: EnvelopeDto {
            kid: sealed.kid,
            sealed: sealed.sealed,
        },
        removed: false,
        file_id: None,
    }
}

fn inherited_pull(
    direct: bool,
    changed_placement: bool,
    rotated: bool,
) -> (State, PullServer, Store, Option<String>) {
    pull_with_grants(direct, !direct, changed_placement, rotated)
}

fn pull_with_grants(
    direct: bool,
    inherited: bool,
    changed_placement: bool,
    rotated: bool,
) -> (State, PullServer, Store, Option<String>) {
    let ParentedGroup {
        owner,
        reader,
        parent,
        child,
        circle,
        reader_keys,
        parent_keys,
        child_keys,
        previous_child_key,
        page,
    } = parented_group(direct, inherited, rotated);
    let goal = Goal::new(
        Record::new(owner, Some(parent), Timestamp::UNIX_EPOCH).expect("goal record"),
        "In the garden",
    )
    .expect("goal");
    let goal_id = goal.record().id();
    let project = ProjectRow {
        header: ProjectHeader::new(
            Record::new(owner, Some(child), Timestamp::UNIX_EPOCH).expect("project record"),
            Some(&goal),
            ProjectFields {
                title: PROJECT_TITLE.to_owned(),
                ..ProjectFields::default()
            },
        )
        .expect("project header"),
        assistant_excluded: false,
        samples: Default::default(),
    };
    let project_id = project.header.record().id();
    let goal_record = record(&parent_keys, parent, "goal", goal_id, &goal);
    let project_record = record(&child_keys, child, "project", project_id, &project);

    let person = |id, name: &str| PersonDto {
        id,
        name: name.to_owned(),
        username: Some(name.to_owned()),
    };
    let owner = person(owner, "owner");
    let member = |inherited| SpaceMemberDto {
        person: person(reader, "reader"),
        role: RoleDto::Viewer,
        joined: true,
        inherited,
    };
    let shared = |id, kind, target, goal_id, inherited| SpaceDto {
        id,
        owner: owner.clone(),
        role: RoleDto::Viewer,
        target: Some(SpaceTargetDto {
            kind,
            id: target,
            goal_id,
        }),
        history: Uuid::now_v7(),
        previous_history: None,
        restore_seq: 0,
        seq: 1,
        members: vec![member(inherited)],
    };
    let mut before = vec![
        SpaceDto {
            id: reader,
            owner: person(reader, "reader"),
            role: RoleDto::Owner,
            target: None,
            history: Uuid::now_v7(),
            previous_history: None,
            restore_seq: 0,
            seq: 0,
            members: Vec::new(),
        },
        shared(
            child,
            SharedKindDto::Project,
            project_id,
            Some(goal_id),
            !direct,
        ),
    ];
    if inherited {
        if direct {
            before[1].members.push(member(true));
        }
        before.push(shared(parent, SharedKindDto::Goal, goal_id, None, false));
    }
    let mut after = before.clone();
    if changed_placement {
        after[1].target.as_mut().expect("project").goal_id = Some(Uuid::now_v7());
    }

    let header = header(reader, &reader_keys, None, 1);
    let memory = ready(&reader_keys, &Memory::new(), Some(&header), &[]).expect("checked vault");
    let state = State::new(
        reader,
        Ring::new(reader_keys, &[]).expect("reader keys"),
        memory,
        circle,
    );
    let server = PullServer {
        initial: SpacesDto { spaces: before },
        authoritative: SpacesDto { spaces: after },
        page,
        parent,
        child,
        goal: goal_record,
        project: project_record,
        beyond_snapshot: None,
        provider_read: Cell::new(false),
        groups_after_listing: false,
        spaces_read: Cell::new(0),
        child_read: Cell::new(false),
        keep_child: false,
        omit_child_end: false,
        omit_child_start: false,
        child_cache: RefCell::new(Vec::new()),
        child_checkpoint: Vec::new(),
        remember: true,
        seen: RefCell::new(None),
    };
    (state, server, Store::default(), previous_child_key)
}

#[test]
fn ordinary_pull_opens_an_inherited_project_without_joining_its_provider_group() {
    assert_child_reads(false);
}

#[test]
fn ordinary_pull_opens_a_directly_shared_project_without_access_to_its_goal() {
    assert_child_reads(true);
}

#[test]
fn a_reader_can_have_both_a_direct_and_an_inherited_grant() {
    let (mut state, server, store, _) = pull_with_grants(true, true, false, false);
    run(state.pull(&Api(&server), &store)).expect("read the child through its verified goal");
    assert!(server.child_read.get());
    assert!(
        store
            .content("project", server.project.id)
            .expect("project content")
            .is_some()
    );
}

#[test]
fn a_direct_member_requires_the_verified_goal_when_the_provider_supplies_it() {
    let (mut state, mut server, store, _) = pull_with_grants(true, true, false, false);
    let wrong_goal = Uuid::now_v7();
    for spaces in [&mut server.initial, &mut server.authoritative] {
        spaces.spaces[1].target.as_mut().expect("project").goal_id = Some(wrong_goal);
    }
    run(state.pull(&Api(&server), &store)).expect("read the signed goal");
    assert!(server.provider_read.get());
    assert!(server.child_read.get());
    assert_eq!(
        state.spaces[&server.child].info.target.unwrap().goal_id,
        Some(server.parent)
    );
}

fn assert_child_reads(direct: bool) {
    let (mut state, server, store, _) = inherited_pull(direct, false, false);
    run(state.pull(&Api(&server), &store)).expect("read the shared project");
    let row = store
        .content("project", server.project.id)
        .expect("project content")
        .expect("inherited project");
    assert_eq!(
        crate::sync::read_title(&row.bytes).as_deref(),
        Some(PROJECT_TITLE)
    );
    assert_eq!(server.spaces_read.get(), 1);
    assert!(state.spaces.contains_key(&server.child));
}

#[test]
fn ordinary_pull_uses_the_signed_goal_when_the_server_changes_placement() {
    let (mut state, server, store, _) = inherited_pull(false, true, false);
    let reported = server.authoritative.spaces[1].target.expect("project");
    assert_eq!(reported.id, server.child);
    assert_ne!(reported.goal_id, Some(server.parent));
    run(state.pull(&Api(&server), &store)).expect("read the signed goal");
    assert!(server.child_read.get());
    assert!(state.closed.is_empty());
    assert_eq!(server.spaces_read.get(), 1);
    assert!(
        store
            .content("project", server.project.id)
            .expect("project content")
            .is_some()
    );
    assert_eq!(
        state.spaces[&server.child].info.target.unwrap().goal_id,
        Some(server.parent)
    );
}

#[test]
fn ordinary_pull_marks_only_a_complete_saved_child() {
    for saved in [false, true] {
        let (mut state, mut server, store, previous) = inherited_pull(false, false, true);
        let previous = previous.expect("an earlier child key");
        server.keep_child = saved;
        run(state.pull(&Api(&server), &store)).expect("read the renewed child");
        let observed = server.seen.borrow();
        let sealed = observed
            .as_ref()
            .and_then(|seen| seen.sealed_groups.as_deref())
            .expect("stored group observation");
        let ring = KeyRing::unseal(&state.ring.current, &state.account.to_string(), sealed)
            .expect("reopen the stored ring");
        let child = server.child.to_string();
        assert!(
            ring.group(&child)
                .expect("retained child")
                .key(&previous)
                .is_ok()
        );
        assert_eq!(ring.admit(&child, &previous).is_err(), saved);
    }
}

#[test]
fn a_restarted_device_commits_only_a_complete_exact_cache_repair() {
    #[derive(Debug)]
    enum Case {
        Intact,
        Exact,
        Displaced,
        Moved,
        Different,
        Incomplete,
        SaveFailed,
    }
    for case in [
        Case::Intact,
        Case::Exact,
        Case::Displaced,
        Case::Moved,
        Case::Different,
        Case::Incomplete,
        Case::SaveFailed,
    ] {
        let (mut state, mut server, store, previous) = inherited_pull(false, false, true);
        let previous = previous.expect("an earlier child key");
        let id = server.child.to_string();
        server.keep_child = true;

        let provider = TestServer::new(json!(server.page));
        let mut groups = KeyRing::new();
        run(read_group_round(
            &Api(&provider),
            Caller {
                identity: &state.circle.identity,
                keys: &state.ring.current,
                access: Access::Server,
            },
            0,
            &mut groups,
            &mut Trust::new(),
        ))
        .expect("verify the shared group");
        let group = groups.group(&id).unwrap();
        let historical = group.key(&previous).unwrap();
        let row = &mut server.project;
        let plaintext = crate::sync::open_record(group.keys(), server.child, row).unwrap();
        let original = seal(
            &historical,
            server.child,
            "project",
            row.id,
            row.version,
            &plaintext,
        )
        .unwrap();
        row.content = EnvelopeDto {
            kid: original.kid,
            sealed: original.sealed,
        };
        server.provider_read.set(false);
        run(state.pull(&Api(&server), &store)).expect("save the verified historical record");
        assert!(state.groups.admit(&id, &previous).is_err());
        let mut seen = server.seen.borrow().clone().unwrap();
        assert!(seen.record_snapshots.contains_key(&server.child));
        if matches!(case, Case::Displaced | Case::Moved) {
            server.child_checkpoint = server.child_cache.borrow().clone();
            if matches!(case, Case::Moved) {
                let old = &mut server.child_checkpoint[0];
                let old_goal = Uuid::now_v7();
                let history = old.cached_history.unwrap();
                let mut prior: serde_json::Value = serde_json::from_str(&plaintext).unwrap();
                prior["header"]["goal_id"] = json!(old_goal);
                let envelope = seal(
                    &historical,
                    server.child,
                    "project",
                    old.id,
                    old.version,
                    &prior.to_string(),
                )
                .unwrap();
                let snapshot = groups
                    .record_snapshot(
                        rsauth::vault::SnapshotScope {
                            account: &state.account.to_string(),
                            group: &id,
                            feed: &history.to_string(),
                            boundary: &format!("1/{old_goal}"),
                        },
                        None,
                        [rsauth::vault::SnapshotRecord {
                            group: &id,
                            kind: "project",
                            id: &old.id.to_string(),
                            version: "1/1/false/",
                            envelope: &envelope,
                        }],
                    )
                    .unwrap();
                let prior = seen.record_snapshots.get_mut(&server.child).unwrap();
                prior.goal_id = Some(old_goal);
                prior.sealed = snapshot.seal(&mut random, &state.ring.current).unwrap();
                old.content = EnvelopeDto {
                    kid: envelope.kid,
                    sealed: envelope.sealed,
                };
            }
            let row = &mut server.project;
            row.seq += 1;
            row.version += 1;
            let changed = seal(
                group.keys(),
                server.child,
                "project",
                row.id,
                row.version,
                &plaintext,
            )
            .unwrap();
            row.content = EnvelopeDto {
                kid: changed.kid,
                sealed: changed.sealed,
            };
            server.authoritative.spaces[1].seq = row.seq;
            let mut active = row.clone();
            active.cached_history = server.child_checkpoint[0].cached_history;
            server.child_cache.replace(vec![active]);
        } else if !matches!(case, Case::Intact) {
            server.child_cache.borrow_mut().clear();
        }
        server.omit_child_start = matches!(case, Case::Incomplete);
        if matches!(case, Case::Incomplete | Case::SaveFailed) {
            server.keep_child = false;
        }
        if matches!(case, Case::Different) {
            let row = &mut server.project;
            row.version += 1;
            let changed = seal(
                &historical,
                server.child,
                "project",
                row.id,
                row.version,
                &plaintext,
            )
            .unwrap();
            row.content = EnvelopeDto {
                kid: changed.kid,
                sealed: changed.sealed,
            };
        }

        state = State::new(state.account, state.ring, seen.memory, state.circle);
        state.groups = state
            .ring
            .checked_groups(state.account, seen.sealed_groups.as_deref().unwrap())
            .unwrap();
        state.sealed_groups = seen.sealed_groups;
        state.record_snapshots = seen.record_snapshots;
        server.page.revision = state.circle.vault_state().revision;
        server.spaces_read.set(0);
        server.provider_read.set(false);
        server.child_read.set(false);
        let reopened = Store::default();
        let result = run(state.pull(&Api(&server), &reopened));
        assert_eq!(
            server.child_read.get(),
            !matches!(case, Case::Intact),
            "{case:?}"
        );
        match case {
            Case::Intact | Case::Exact | Case::Displaced | Case::Moved => {
                result.expect("open the exact reviewed record");
                assert_eq!(
                    server.child_cache.borrow()[0].content,
                    server.project.content
                );
                assert!(
                    reopened
                        .content("project", server.project.id)
                        .unwrap()
                        .is_some()
                );
            }
            Case::Different | Case::Incomplete | Case::SaveFailed => {
                if matches!(case, Case::Different) {
                    assert!(matches!(result, Err(Fault::Vault(VaultError::Restored))));
                } else {
                    result.expect("isolate the unfinished guest repair");
                    assert_eq!(state.closed.len(), 1);
                }
                assert!(server.child_cache.borrow().is_empty());
                assert!(
                    reopened
                        .content("project", server.project.id)
                        .unwrap()
                        .is_none()
                );
            }
        }
    }
}

#[test]
fn a_record_below_the_mark_never_replaces_the_saved_copy() {
    for version in [1, 2] {
        let (mut state, mut server, store, previous) = inherited_pull(false, false, true);
        server.keep_child = true;
        run(state.pull(&Api(&server), &store)).expect("save the current project and mark");
        let id = server.child.to_string();
        let previous = previous.expect("an earlier child key");
        let group = state.groups.group(&id).unwrap();
        let old = group.key(&previous).expect("still opens earlier records");
        let project = &mut server.project;
        let plain = crate::sync::open_record(group.keys(), server.child, project).unwrap();
        let envelope = seal(&old, server.child, "project", project.id, version, &plain).unwrap();
        project.content = EnvelopeDto {
            kid: envelope.kid,
            sealed: envelope.sealed,
        };
        project.version = version;
        project.seq = 2;
        server.authoritative.spaces[1].seq = 2;

        // A repeated version must pass admission too. Even after another restart
        // the only row eligible for a local read is the original one.
        for _ in 0..2 {
            let seen = server.seen.borrow().clone().unwrap();
            state = State::new(state.account, state.ring, seen.memory, state.circle);
            state.groups = state
                .ring
                .checked_groups(state.account, seen.sealed_groups.as_deref().unwrap())
                .unwrap();
            state.sealed_groups = seen.sealed_groups;
            assert!(state.groups.admit(&id, &previous).is_err());
            server.page.revision = state.circle.vault_state().revision;
            server.spaces_read.set(0);
            server.provider_read.set(false);
            server.child_read.set(false);
            run(state.pull(&Api(&server), &Store::default())).expect("quarantine the project");
            assert!(server.child_read.get());
            assert_eq!(state.closed.len(), 1);
            assert_eq!(server.child_cache.borrow()[0].seq, 1);
        }
    }
}

#[test]
fn a_group_first_seen_after_listing_positions_waits_for_the_next_mark() {
    let (mut state, mut server, store, previous) = inherited_pull(false, false, true);
    let previous = previous.expect("an earlier child key");
    let child = server.child.to_string();
    server.keep_child = true;
    server.groups_after_listing = true;
    run(state.pull(&Api(&server), &store)).expect("read a newly listed project");
    assert!(!server.child_cache.borrow().is_empty());
    assert!(state.groups.admit(&child, &previous).is_ok());

    server.groups_after_listing = false;
    server.page.revision = state.circle.vault_state().revision;
    server.spaces_read.set(0);
    server.provider_read.set(false);
    server.child_read.set(false);
    run(state.pull(&Api(&server), &store)).expect("check the positions against the known group");
    assert!(!server.child_read.get());
    assert!(state.groups.admit(&child, &previous).is_err());
}

#[test]
fn a_cached_prefix_does_not_finish_a_renewed_group() {
    let (mut state, mut server, store, previous) = inherited_pull(false, false, true);
    let previous = previous.expect("an earlier child key");
    server.keep_child = true;
    server.omit_child_end = true;
    server
        .authoritative
        .spaces
        .iter_mut()
        .find(|space| space.id == server.child)
        .expect("listed child")
        .seq += 1;

    run(state.pull(&Api(&server), &store)).expect("retain the partial group read");
    assert_eq!(server.child_cache.borrow().len(), 1);
    let sealed = state.sealed_groups.as_deref().expect("stored observation");
    let ring = KeyRing::unseal(&state.ring.current, &state.account.to_string(), sealed)
        .expect("reopen the stored ring");
    assert!(ring.admit(&server.child.to_string(), &previous).is_ok());
}

#[test]
fn ordinary_pull_caches_only_through_the_verified_group_snapshot() {
    let (mut state, mut server, store, _) = inherited_pull(false, false, false);
    server.keep_child = true;
    let mut beyond = server.project.clone();
    beyond.seq += 1;
    beyond.version += 1;
    server.beyond_snapshot = Some(beyond);
    run(state.pull(&Api(&server), &store)).expect("read through the verified snapshot");
    assert!(
        !server.child_cache.borrow().is_empty(),
        "cached the verified prefix"
    );
    assert_eq!(state.spaces[&server.child].info.seq, server.project.seq);
    assert!(state.sealed_groups.is_some());
}

#[test]
fn ordinary_pull_keeps_the_last_observation_if_saving_the_ring_fails() {
    let (mut state, mut server, store, previous) = inherited_pull(false, false, true);
    let previous = previous.expect("an earlier child key");
    let group = server.child.to_string();
    let mut old = KeyRing::new();
    let provider = TestServer::new(json!(server.page));
    let caller = Caller {
        identity: &state.circle.identity,
        keys: &state.ring.current,
        access: state.access(),
    };
    run(read_group_round(
        &Api(&provider),
        caller,
        0,
        &mut old,
        &mut state.circle.trust,
    ))
    .expect("verify the old observation");
    assert!(old.admit(&group, &previous).is_ok());
    let old = old
        .seal(&mut random, &state.ring.current, &state.account.to_string())
        .expect("seal the old observation");
    state.groups = state.ring.checked_groups(state.account, &old).unwrap();
    state.sealed_groups = Some(old.clone());
    server.seen.replace(Some(state.seen()));
    server.keep_child = true;
    server.remember = false;
    let fault = run(state.pull(&Api(&server), &store)).expect_err("observation write failed");
    assert_eq!(fault.code(), "OFFLINE");
    assert!(!server.child_cache.borrow().is_empty());
    assert_eq!(state.sealed_groups.as_deref(), Some(old.as_str()));
    let observed = server
        .seen
        .borrow()
        .clone()
        .expect("previous durable observation");
    assert_eq!(observed.sealed_groups.as_deref(), Some(old.as_str()));

    server.remember = true;
    server.spaces_read.set(0);
    server.provider_read.set(false);
    server.child_read.set(false);
    server.page.revision = state.circle.vault_state().revision;
    let mut reopened = State::new(state.account, state.ring, observed.memory, state.circle);
    reopened.groups = reopened
        .ring
        .checked_groups(reopened.account, observed.sealed_groups.as_deref().unwrap())
        .unwrap();
    reopened.sealed_groups = observed.sealed_groups;
    run(reopened.pull(&Api(&server), &Store::default())).expect("publish the saved cache position");
    assert!(!server.child_read.get());
    let observed = server.seen.borrow();
    let sealed = observed
        .as_ref()
        .and_then(|seen| seen.sealed_groups.as_deref())
        .expect("new durable observation");
    let ring = KeyRing::unseal(
        &reopened.ring.current,
        &reopened.account.to_string(),
        sealed,
    )
    .expect("reopen the new observation");
    assert!(ring.admit(&group, &previous).is_err());
}

#[test]
fn ordinary_pull_refuses_to_reset_a_private_group_observation() {
    let (mut state, server, _, _) = inherited_pull(false, false, false);
    state.sealed_groups = Some("invalid local observation".to_owned());
    assert!(matches!(
        state
            .ring
            .checked_groups(state.account, state.sealed_groups.as_deref().unwrap()),
        Err(VaultError::Damaged)
    ));
    assert!(!server.provider_read.get());
    assert!(state.sealed_groups.is_some());
}

#[test]
fn the_ring_excludes_unsigned_members() {
    let (mut state, mut server, store, _) = inherited_pull(false, false, false);
    let extra = Uuid::now_v7().to_string();
    let parent = &mut server.page.groups[1];
    parent.members.push(Person {
        account: extra.clone(),
        ..parent.members[0].clone()
    });
    run(state.pull(&Api(&server), &store)).unwrap();
    let parent = state.groups.group(&server.parent.to_string()).unwrap();
    assert!(
        parent
            .members()
            .iter()
            .all(|member| member.account != extra)
    );
}

#[test]
fn a_space_must_match_its_group_identity() {
    let (mut state, mut server, store, _) = inherited_pull(false, false, false);
    server.authoritative.spaces[1].target.as_mut().unwrap().id = Uuid::now_v7();
    let error = run(state.pull(&Api(&server), &store)).unwrap_err();
    assert_eq!(error.code(), "ENCRYPTION_MIXED_UP");
    assert!(!server.child_read.get());
}

#[test]
fn editor_privileges_require_an_accepted_route() {
    for (direct, inherited, editor_inherited, expected) in [
        (true, false, true, RoleDto::Viewer),
        (false, true, false, RoleDto::Viewer),
        (true, true, false, RoleDto::Editor),
        (true, true, true, RoleDto::Editor),
    ] {
        let (mut state, mut server, store, _) = pull_with_grants(direct, inherited, false, false);
        let child = &mut server.authoritative.spaces[1];
        child.role = RoleDto::Editor;
        child.members = [false, true]
            .map(|inherited| SpaceMemberDto {
                role: if editor_inherited == inherited {
                    RoleDto::Editor
                } else {
                    RoleDto::Viewer
                },
                inherited,
                ..child.members[0].clone()
            })
            .to_vec();
        run(state.pull(&Api(&server), &store)).unwrap();
        let held = &state.spaces[&server.child];
        assert_eq!(held.info.role, expected);
        assert_eq!(state.writing(held).is_some(), expected == RoleDto::Editor);
    }
}

#[test]
fn a_pending_project_invitation_preserves_the_accepted_goal_role() {
    let (mut state, mut server, store, _) = pull_with_grants(true, true, false, false);
    let account = state.account.to_string();
    let direct = &mut server.page.groups[0];
    assert_eq!(direct.id, server.child.to_string());
    direct.accepted = false;
    direct
        .members
        .iter_mut()
        .find(|member| member.account == account)
        .unwrap()
        .accepted = false;
    let child = &mut server.authoritative.spaces[1];
    child.role = RoleDto::Editor;
    child.members[0].role = RoleDto::Editor;
    child.members[0].joined = false;
    run(state.pull(&Api(&server), &store)).unwrap();
    let held = &state.spaces[&server.child];
    assert_eq!(held.info.role, RoleDto::Viewer);
    assert!(state.writing(held).is_none());
}
