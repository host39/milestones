use rsauth::vault::{
    Access, Caller, Group, GroupPage, GroupState, Identity, KeyRing, Keys, Operation, People,
    Person, Planned, Seat, SignedHeader, Trust,
};
use serde_json::json;
use uuid::Uuid;

use crate::keys::Ring;
use crate::random;
use crate::server::Api;
use crate::vault::read_group_round;
use crate::vault::tests::{TestServer, run};

#[test]
fn a_reader_opens_a_child_from_its_parent_without_a_direct_grant() {
    let owner = Uuid::now_v7().to_string();
    let reader = Uuid::now_v7().to_string();
    let parent = Uuid::now_v7().to_string();
    let child = Uuid::now_v7().to_string();
    let history = Uuid::now_v7().to_string();
    let owner_identity = Identity::generate(&mut random, &owner).unwrap();
    let reader_identity = Identity::generate(&mut random, &reader).unwrap();
    let owner_keys = Keys::generate(&mut random);
    let reader_keys = Keys::generate(&mut random);
    let owner_caller = Caller {
        identity: &owner_identity,
        keys: &owner_keys,
        access: Access::Server,
    };
    let reader_caller = Caller {
        identity: &reader_identity,
        keys: &reader_keys,
        access: Access::Server,
    };
    let seats = [
        Seat {
            account: owner.clone(),
            key: owner_identity.public(),
            manager: true,
        },
        Seat {
            account: reader.clone(),
            key: reader_identity.public(),
            manager: false,
        },
    ];
    let mut owner_trust = Trust::new();
    let (_, shared) = Group::create(&mut random, owner_caller, &mut owner_trust, &parent, &seats)
        .expect("parent share");
    let parent_state = |account: &str| GroupState {
        id: parent.clone(),
        own: None,
        headers: vec![SignedHeader {
            header: shared.header.clone(),
            signature: shared.signature.clone(),
        }],
        grant: shared
            .grants
            .iter()
            .find(|grant| grant.account == account)
            .map(|grant| grant.sealed.clone()),
        slot: None,
        accepted: true,
        members: seats
            .iter()
            .map(|seat| Person {
                account: seat.account.clone(),
                accepted: true,
                open: true,
                signing: seat.key.signing.clone(),
            })
            .collect(),
        past: Vec::new(),
    };
    let page = |keys: &Keys, groups: Vec<GroupState>| {
        TestServer::new(json!(GroupPage {
            history: history.clone(),
            kid: keys.kid().to_string(),
            position: 1,
            revision: 0,
            more: false,
            groups,
            gone: Vec::new(),
        }))
    };
    let mut owner_ring = KeyRing::new();
    let owner_state = page(&owner_keys, vec![parent_state(&owner)]);
    assert!(
        run(read_group_round(
            &Api(&owner_state),
            owner_caller,
            0,
            &mut owner_ring,
            &mut owner_trust,
        ))
        .unwrap()
        .is_empty()
    );

    let Planned::Ready(plan) = owner_ring
        .plan(
            &mut random,
            owner_caller,
            (&owner_trust, 0),
            &[Operation::Create {
                group: child.clone(),
                parent: Some(parent.clone()),
            }],
            &People::new(),
        )
        .expect("create a group under the shared parent")
    else {
        panic!("an owned parent permits a new child");
    };
    let edit = &plan.request().groups[0];
    assert_eq!(edit.id, child);
    assert!(edit.grants.is_empty());
    let child_state = GroupState {
        id: child.clone(),
        own: None,
        headers: edit.headers.clone(),
        grant: None,
        slot: edit.slot.clone(),
        accepted: true,
        members: Vec::new(),
        past: Vec::new(),
    };
    let reader_state = page(&reader_keys, vec![child_state, parent_state(&reader)]);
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
    let opened = reader_ring.group(&child).expect("inherited access");
    assert_eq!(opened.parent(), Some(parent.as_str()));
    assert_eq!(
        opened.keys().kid(),
        plan.group(&child).expect("planned child").keys().kid()
    );

    let sealed = reader_ring
        .seal(&mut random, &reader_keys, &reader)
        .unwrap();
    let mut account_keys = Ring::new(reader_keys, &[]).unwrap();
    account_keys.replace(Keys::generate(&mut random));
    let reopened = account_keys.open_groups(reader.parse().unwrap(), Some(&sealed));
    assert_eq!(
        reopened.group(&child).expect("restored child").keys().kid(),
        opened.keys().kid()
    );
    let other = account_keys.open_groups(owner.parse().unwrap(), Some(&sealed));
    assert!(other.group(&child).is_none());
}
