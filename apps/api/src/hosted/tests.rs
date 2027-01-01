use std::collections::HashSet;

use milestones_core::Role;
use milestones_core::domains::sealed::{Space, SpaceScope};
use rsauth::ports::Kid;
use rsauth::{GroupId, GroupItem, GroupPage};
use uuid::Uuid;

use crate::hosted::scope_group_page;

fn group(id: GroupId) -> GroupItem {
    GroupItem {
        id,
        own: None,
        headers: Vec::new(),
        grant: None,
        slot: None,
        past: Vec::new(),
        accepted: true,
        members: Vec::new(),
        rest: None,
    }
}

#[test]
fn hosted_group_pages_only_expose_owned_groups_and_keep_provider_pagination() {
    let owner = Uuid::now_v7();
    let [owned, owned_gone, guest, unknown] = [(); 4].map(|()| GroupId::from(Uuid::now_v7()));
    let space = |id: GroupId, owner, role| Space {
        id: id.as_uuid(),
        owner,
        scope: SpaceScope::Goal(id.as_uuid()),
        role,
        history: Uuid::now_v7(),
        previous_history: None,
        restore_seq: 0,
        seq: 0,
    };
    let mut spaces = vec![
        space(owned, owner, Role::Owner),
        space(owned_gone, owner, Role::Owner),
        space(guest, Uuid::now_v7(), Role::Editor),
    ];
    let mut page = GroupPage {
        history: Uuid::now_v7(),
        kid: Kid::parse("AAAAAAAAAAAAAAAAAAAAAA", "kid").unwrap(),
        position: 17,
        revision: 3,
        more: true,
        after_group: Some(guest),
        groups: vec![group(owned), group(guest)],
        gone: vec![owned_gone, guest, unknown],
    };
    let mut expected = page.clone();
    expected.groups = vec![group(owned)];
    expected.gone = vec![owned_gone];

    let mut seen = HashSet::new();
    scope_group_page(&mut page, owner, &spaces, &mut seen);
    assert_eq!(page, expected);

    // After deletion, the job still needs to forget the group it previously received.
    spaces.retain(|space| space.id != owned.as_uuid());
    page.position = 18;
    page.after_group = Some(unknown);
    page.groups = vec![group(guest)];
    page.gone = vec![guest, owned, unknown];
    let mut expected = page.clone();
    expected.groups.clear();
    expected.gone = vec![owned];
    scope_group_page(&mut page, owner, &spaces, &mut seen);
    assert_eq!(page, expected);

    // A page can be empty after filtering and still need its provider cursor.
    expected.gone.clear();
    scope_group_page(&mut page, owner, &spaces, &mut seen);
    assert_eq!(page, expected);
}
