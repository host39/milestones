//! Who is in a space, and what an invitation says.

use std::collections::HashMap;

use milestones_contracts::sealed::{EnvelopeDto, NamesRequest, PersonDto, SpaceInvitationDto};
use milestones_contracts::{ListResponse, SharedKindDto};
use milestones_core::domains::sealed::MAX_INVITATION_TITLE;
use milestones_core::{Invitation, Shared};
use milestones_device::Store;
use milestones_middleware::Person;
use milestones_planning::sharing::{SavedNames, role};
use rsauth::vault::{Envelope, Group};
use uuid::Uuid;

use crate::fault::Fault;
use crate::keys::open;
use crate::problem::Problem;
use crate::server::{Api, Server};
use crate::state::State;
use crate::sync::{INVITATION, PAGE, SEALED, shared, space_order};

fn person(person: &PersonDto) -> Option<(Uuid, Person)> {
    let username = person.username.clone()?;
    let name = person.name.clone();
    Some((person.id, Person { name, username }))
}

impl State {
    pub(super) async fn name_authors<S: Server>(
        &mut self,
        api: &Api<'_, S>,
        store: &Store,
    ) -> Result<(), Fault> {
        let mut accounts: Vec<Uuid> = store.unknown_authors().into_iter().collect();
        accounts.retain(|account| !self.authors.contains_key(account));
        for page in accounts.chunks(PAGE) {
            let request = NamesRequest {
                accounts: page.to_vec(),
            };
            let reply = api
                .send("POST", format!("{SEALED}/names"), &request)
                .await?;
            let found: ListResponse<PersonDto> = serde_json::from_slice(&reply.body)?;
            self.authors.extend(page.iter().map(|id| (*id, None)));
            let found = found.items.iter().filter_map(person);
            self.authors
                .extend(found.map(|(id, name)| (id, Some(name))));
        }
        if !accounts.is_empty() {
            self.show_spaces(store);
        }
        Ok(())
    }

    pub(crate) fn show_spaces(&self, store: &Store) {
        let people = self.spaces.values().flat_map(|held| {
            let members = held.info.members.iter().map(|member| &member.person);
            members.chain([&held.info.owner])
        });
        let people = people.chain(self.inviters.values());
        let me = Person {
            name: self.name.clone(),
            username: self.username.clone(),
        };
        let authors = self.authors.iter();
        store.set_known(
            people.filter_map(person).chain([(self.account, me)]),
            authors.filter_map(|(id, author)| Some((*id, author.clone()?))),
        );
        let mut spaces: Vec<_> = self
            .spaces
            .values()
            .filter(|held| !self.ending.contains(&held.info.id))
            .map(|held| held.space(self.account))
            .collect();
        spaces.sort_by_key(|space| space_order(self.account, space.owner, space.id));
        store.set_spaces(spaces, self.invitations.clone());
    }

    /// Only our own seats and the manager of a group we opened identify a contact.
    /// Another manager's description of an ordinary member cannot supply a saved name.
    fn add_names(
        &self,
        store: &Store,
        group: &Group,
        owner: Uuid,
        target: Shared,
        names: &mut HashMap<(Shared, Uuid), String>,
    ) {
        if self.inbox_unreadable() {
            return;
        }
        let header = group.header();
        let changed = self.circle.trust.changed(header);
        for member in &header.members {
            if changed.contains(&member.account.as_str())
                || !group.members().contains(&member.account)
            {
                continue;
            }
            let Ok(account) = member.account.parse::<Uuid>() else {
                continue;
            };
            if account == self.account
                || (owner != self.account && (!member.manager || account != owner))
            {
                continue;
            }
            if let Some(name) = store.contact_name(self.account, &member.fingerprint) {
                names.insert((target, account), name);
            }
        }
    }

    /// Restrict member labels to this project or goal. Notifications can span projects.
    pub(crate) fn saved_names(&self, store: &Store, requested: Option<Uuid>) -> SavedNames {
        let mut names = HashMap::new();
        for held in self.spaces.values() {
            let (Some(target), Some(group)) = (held.info.target, &held.group) else {
                continue;
            };
            if requested.is_some_and(|id| id != target.id) || self.ending.contains(&held.info.id) {
                continue;
            }
            self.add_names(store, group, held.info.owner.id, shared(target), &mut names);
        }
        names.into()
    }

    /// Fetch pending offers only when requested. A failed inbox must not block opening
    /// or synchronizing the account's own records.
    pub(crate) async fn read_invitations<S: Server>(
        &mut self,
        api: &Api<'_, S>,
        store: &Store,
    ) -> Result<SavedNames, Fault> {
        let invitations: Vec<SpaceInvitationDto> =
            api.list(format!("{SEALED}/invitations")).await?;
        let mut shown = Vec::new();
        let mut names = HashMap::new();
        self.invitation_problems.clear();
        self.inviters.clear();
        for invitation in invitations {
            let title = match &invitation.title {
                Some(title) if title.sealed.len() <= MAX_INVITATION_TITLE => {
                    self.title(api, store, &invitation, title, &mut names).await
                }
                _ => None,
            };
            shown.push(Invitation {
                id: invitation.space_id,
                target: shared(invitation.target),
                owner: invitation.owner.id,
                title: title.unwrap_or_else(|| match invitation.target.kind {
                    SharedKindDto::Goal => "An encrypted goal".to_owned(),
                    SharedKindDto::Project => "An encrypted project".to_owned(),
                }),
                role: role(invitation.role),
            });
            self.inviters
                .insert(invitation.space_id, invitation.owner.clone());
        }
        self.invitations = shown;
        self.show_spaces(store);
        if let Err(fault) = self.circle.save(api, &self.ring).await {
            self.stale = true;
            tracing::warn!(code = fault.code(), "client.invitation.unfinished");
        }
        Ok(names.into())
    }

    /// Readable once the person accepted the key of the owner.
    async fn title<S: Server>(
        &mut self,
        api: &Api<'_, S>,
        store: &Store,
        invitation: &SpaceInvitationDto,
        title: &EnvelopeDto,
        names: &mut HashMap<(Shared, Uuid), String>,
    ) -> Option<String> {
        let access = self.access();
        let group = self
            .circle
            .preview_group(api, invitation.space_id, invitation.owner.id, access)
            .await;
        let group = match group {
            Ok(group) => group,
            Err(Fault::Vault(error)) => {
                self.invitation_problems.push(Problem::closed(
                    Some(invitation.target),
                    &invitation.owner,
                    &error,
                ));
                return None;
            }
            Err(_) => return None,
        };
        self.add_names(
            store,
            &group,
            invitation.owner.id,
            shared(invitation.target),
            names,
        );
        let key = group.key(&title.kid).ok()?;
        let envelope = Envelope {
            kid: title.kid.clone(),
            sealed: title.sealed.clone(),
        };
        let json = open(
            &key,
            invitation.space_id,
            INVITATION,
            invitation.target.id,
            1,
            &envelope,
        )
        .ok()?;
        serde_json::from_str::<String>(&json)
            .ok()
            .filter(|name| !name.trim().is_empty() && name.chars().count() <= 160)
    }
}
