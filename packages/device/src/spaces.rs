//! Which key a record is sealed with. A space is everything that one key opens: the account itself,
//! and each goal or project that is shared (ADR-006).

use std::collections::{BTreeMap, BTreeSet};

use async_trait::async_trait;
use jiff::Timestamp;
use milestones_core::{
    AttachmentTarget, DependencyId, DomainResult, Edit, Invitation, LabelScope, Member, Role,
    Shared,
};
use milestones_middleware::{Directory, HttpError, Person};
use uuid::Uuid;

use crate::rows::{Comment, Event, WorkRow};
use crate::store::{Data, Store};

/// A shared goal or project that the account of this device can open.
#[derive(Clone, Debug)]
pub struct Space {
    pub id: Uuid,
    pub owner: Uuid,
    /// The account of this device, and what it may do.
    pub account: Uuid,
    pub role: Role,
    /// `None` for the account's own space.
    pub target: Option<Shared>,
    pub members: Vec<Member>,
}

/// Placement changes authorized by the current edit.
#[derive(Clone, Copy)]
pub struct Move {
    pub project: Uuid,
    /// Moving a task does not authorize a change to the project.
    pub task: bool,
    /// The person confirmed this audience. A conflict requires another confirmation.
    pub confirmed: bool,
}

/// A row and the spaces it belongs in.
pub struct Placed {
    pub kind: &'static str,
    pub id: Uuid,
    /// `None` when the record it hangs on is unknown: it stays where it is.
    pub spaces: Option<Vec<Uuid>>,
}

/// A row as it is sealed.
pub struct Content {
    pub bytes: Vec<u8>,
    /// The encrypted file of an attachment.
    pub file: Option<Uuid>,
}

impl Data {
    fn home(&self, target: Shared) -> Option<Uuid> {
        let record = match target {
            Shared::Goal(id) => self.goals.get(id)?.record(),
            Shared::Project(id) => self.projects.get(id)?.record(),
        };
        Some(if record.is_deleted() {
            record.owner()
        } else {
            target.id()
        })
    }

    fn owns_home(&self, home: Uuid, account: Uuid) -> bool {
        if home == account {
            return true;
        }
        let mut owners = [
            self.goals.get(home).map(|row| row.record().owner()),
            self.projects.get(home).map(|row| row.record().owner()),
        ]
        .into_iter()
        .flatten();
        owners.next() == Some(account) && owners.all(|owner| owner == account)
    }

    fn home_of_work(&self, id: Uuid) -> Option<Uuid> {
        let row = self.work.get(id)?;
        self.home(Shared::Project(row.parent.project_id()))
    }

    fn home_of_record(&self, id: Uuid) -> Option<Uuid> {
        // Older activity rows have only an ID. Keep their history in place if
        // that ID has more than one possible home.
        let mut homes = [
            self.home_of_work(id),
            self.home(Shared::Project(id)),
            self.home(Shared::Goal(id)),
        ]
        .into_iter()
        .flatten();
        let home = homes.next()?;
        homes.all(|other| other == home).then_some(home)
    }

    fn home_of_work_row(&self, row: &WorkRow) -> Option<Uuid> {
        self.home(Shared::Project(row.parent.project_id()))
    }

    /// An account label travels only with the live work that uses it.
    fn homes_of_label(&self, id: Uuid, owner: Uuid, scope: LabelScope) -> Option<Vec<Uuid>> {
        let LabelScope::Project(project) = scope else {
            let projects: BTreeSet<_> = self
                .assignments
                .values()
                .filter(|row| {
                    row.label_id() == id
                        && row.record().owner() == owner
                        && !row.record().is_deleted()
                })
                .filter_map(|row| self.live_work(owner, row.scope()))
                .map(|work| work.parent.project_id())
                .collect();
            return Some(
                std::iter::once(owner)
                    .chain(projects.into_iter().filter_map(|project| {
                        self.home(Shared::Project(project))
                            .filter(|home| *home != owner)
                    }))
                    .collect(),
            );
        };
        Some(vec![self.home(Shared::Project(project))?])
    }

    /// In each shared project it touches, or with the account.
    fn homes_of_dependency(&self, ends: [DependencyId; 2], owner: Uuid) -> Option<Vec<Uuid>> {
        let mut homes: Vec<Uuid> = ends
            .into_iter()
            .filter_map(|end| {
                // A reference in another account's dependency grants no place in our space.
                let project = match end {
                    DependencyId::Project(id) => id,
                    DependencyId::Task(id) | DependencyId::Subtask(id) => {
                        let task = self.work.get(id)?;
                        if task.record().owner() != owner {
                            return None;
                        }
                        task.parent.project_id()
                    }
                };
                if self.projects.get(project)?.record().owner() != owner {
                    return None;
                }
                self.home(Shared::Project(project))
            })
            .collect();
        homes.dedup();
        if homes.len() > 1 {
            homes.retain(|home| *home != owner);
        }
        (!homes.is_empty()).then_some(homes)
    }

    fn one(home: Option<Uuid>) -> Option<Vec<Uuid>> {
        home.map(|home| vec![home])
    }

    /// Where a row belongs. `None` when that cannot be told.
    pub fn homes(&self, kind: &str, id: Uuid) -> Option<Vec<Uuid>> {
        match kind {
            "goal" => Self::one(self.home(Shared::Goal(id))),
            "project" | "progress" => Self::one(self.home(Shared::Project(id))),
            "work" => Self::one(self.home_of_work_row(self.work.get(id)?)),
            "field" => {
                Self::one(self.home(Shared::Project(self.fields.get(id)?.field.project_id())))
            }
            "view" => Self::one(self.home(Shared::Project(self.views.get(id)?.view.project_id()))),
            "label" => {
                let label = self.labels.get(id)?;
                self.homes_of_label(id, label.record().owner(), label.scope())
            }
            "label_assignment" => {
                Self::one(self.home_of_work(self.assignments.get(id)?.scope().item_id))
            }
            "dependency" => {
                let row = self.dependencies.get(id)?;
                self.homes_of_dependency([row.blocker(), row.blocked()], row.record().owner())
            }
            "attachment" => Self::one(match self.attachments.get(id)?.item.target() {
                AttachmentTarget::Goal(id) => self.home(Shared::Goal(id)),
                AttachmentTarget::Task(id) | AttachmentTarget::Subtask(id) => self.home_of_work(id),
            }),
            "comment" => {
                let Comment { task, .. } = self.comments.get(id)?;
                Self::one(self.home_of_work(*task))
            }
            "status_update" => Self::one(self.home(self.updates.get(id)?.target)),
            "activity" => {
                let Event { record, .. } = self.events.get(id)?;
                Self::one(self.home_of_record(*record))
            }
            "chat" | "inbox" | "work_links" => self
                .spaces
                .iter()
                .find(|space| space.target.is_none())
                .map(|space| vec![space.id]),
            _ => None,
        }
    }

    /// Whether the row is about itself, and names `owner` where it names an owner.
    fn is_of(&self, kind: &str, id: Uuid, owner: Uuid) -> Option<bool> {
        let record = match kind {
            "goal" => self.goals.get(id)?.record(),
            "project" => self.projects.get(id)?.record(),
            "work" => self.work.get(id)?.record(),
            "field" => self.fields.get(id)?.record(),
            "view" => self.views.get(id)?.record(),
            "label" => self.labels.get(id)?.record(),
            "label_assignment" => self.assignments.get(id)?.record(),
            "dependency" => self.dependencies.get(id)?.record(),
            "attachment" => self.attachments.get(id)?.record(),
            "comment" => return Some(self.comments.get(id)?.id == id),
            "status_update" => return Some(self.updates.get(id)?.id == id),
            _ => return None,
        };
        Some(record.id() == id && record.owner() == owner)
    }
}

impl Store {
    /// Discard private references to work that was removed from every space.
    pub fn forget_removed_links(&self, removed: impl Iterator<Item = Uuid>) -> DomainResult<()> {
        self.write(|data| {
            // An editor can delete a shared task without access to the owner's links.
            // A move also leaves a marker, but the task still exists in another space.
            for id in removed {
                if !data.work.contains(id) {
                    data.work_links.remove(id);
                }
            }
            Ok(())
        })
    }

    /// The spaces that the account can open now, and its open invitations.
    pub fn set_spaces(&self, spaces: Vec<Space>, invitations: Vec<Invitation>) -> bool {
        let mut data = self.lock();
        let placement = |space: &Space| (space.id, space.owner, space.target, space.role);
        let changed = data
            .spaces
            .iter()
            .map(placement)
            .ne(spaces.iter().map(placement));
        data.set_spaces(spaces);
        data.invitations = invitations;
        changed
    }

    /// The accounts that the server named: the people the account shares something with, and the
    /// authors who left since.
    pub fn set_known(
        &self,
        people: impl IntoIterator<Item = (Uuid, Person)>,
        authors: impl IntoIterator<Item = (Uuid, Person)>,
    ) {
        let mut people: BTreeMap<Uuid, Person> = people.into_iter().collect();
        self.set_people(
            people
                .iter()
                .map(|(id, person)| (person.username.clone(), *id)),
        );
        for (id, author) in authors {
            people.entry(id).or_insert(author);
        }
        self.lock().known = people;
    }

    /// Everyone whose name some record needs and who is not known.
    pub fn unknown_authors(&self) -> BTreeSet<Uuid> {
        self.read(|data| {
            let comments = data.comments.values().map(|comment| comment.author);
            let updates = data.updates.values().map(|update| update.author);
            let events = data.events.values().map(|event| event.actor);
            comments
                .chain(updates)
                .chain(events)
                .filter(|author| !data.known.contains_key(author))
                .collect()
        })
    }

    /// Every row that changed since the last upload.
    pub fn changed(&self) -> Vec<Placed> {
        self.read(|data| {
            let changed = data.changed();
            changed.into_iter().map(|row| data.placed(row)).collect()
        })
    }

    pub fn moves_others(&self) -> bool {
        self.read(|data| {
            data.work.replaced().any(|(before, after)| {
                after.is_none_or(|after| {
                    after.parent.project_id() != before.parent.project_id()
                        || after.record().is_deleted() != before.record().is_deleted()
                })
            }) || data.projects.replaced().any(|(before, after)| {
                after.is_none_or(|after| {
                    after.header.goal_id() != before.header.goal_id()
                        || after.record().is_deleted() != before.record().is_deleted()
                })
            }) || data.goals.replaced().any(|(before, after)| {
                after
                    .is_none_or(|after| after.record().is_deleted() != before.record().is_deleted())
            })
        })
    }

    pub fn edited(&self) -> Vec<Placed> {
        self.read(|data| {
            let mut rows: BTreeSet<_> = data.changed().into_iter().collect();
            let assignment_labels = data
                .assignments
                .replaced()
                .map(|(before, _)| before)
                .chain(data.assignments.pending().filter_map(|(_, after)| after))
                .map(|assignment| ("label", assignment.label_id()));
            rows.extend(assignment_labels);
            rows.into_iter().map(|row| data.placed(row)).collect()
        })
    }

    /// Every row.
    pub fn placed(&self) -> Vec<Placed> {
        self.read(|data| {
            let rows = data.ids();
            rows.into_iter().map(|row| data.placed(row)).collect()
        })
    }

    /// Rows of the replacement snapshot. Incoming spaces are outside the archive.
    pub fn replacement_rows(&self, owner: Uuid) -> Vec<(&'static str, Uuid)> {
        self.read(|data| {
            data.ids()
                .into_iter()
                .filter(|&(kind, id)| {
                    let own_home = data.homes(kind, id).is_some_and(|homes| {
                        homes.into_iter().any(|home| data.owns_home(home, owner))
                    });
                    own_home
                        || (!matches!(kind, "comment" | "status_update")
                            && data.is_of(kind, id, owner) == Some(true))
                })
                .collect()
        })
    }

    pub fn owns_home(&self, home: Uuid, account: Uuid) -> bool {
        self.read(|data| data.owns_home(home, account))
    }

    pub fn has(&self, kind: &str, id: Uuid) -> bool {
        self.read(|data| data.has(kind, id))
    }

    /// Recovery can run before normal placement. Never replay a private row into an old space.
    pub fn may_reshare(&self, kind: &'static str, id: Uuid, space: Uuid) -> bool {
        self.read(|data| {
            data.placed((kind, id))
                .spaces
                .is_some_and(|homes| homes.contains(&space))
        })
    }

    /// `None` when the row is gone.
    pub fn content(&self, kind: &str, id: Uuid) -> DomainResult<Option<Content>> {
        self.read(|data| {
            let Some(bytes) = data.row(kind, id)? else {
                return Ok(None);
            };
            let file = (kind == "attachment")
                .then(|| data.attachments.get(id))
                .flatten()
                .filter(|row| row.key.is_some() && !row.record().is_deleted())
                .map(|row| row.item.file_id());
            Ok(Some(Content { bytes, file }))
        })
    }

    /// Whether the row belongs in this space and to its owner. A member could otherwise put a
    /// record of their own making in the place of one that was never shared with them.
    pub fn belongs(&self, kind: &str, id: Uuid, space: Uuid, owner: Uuid) -> bool {
        self.read(|data| {
            data.is_of(kind, id, owner).unwrap_or(true)
                && data.homes(kind, id).is_none_or(|homes| {
                    homes.contains(&space)
                        || (space == owner
                            && homes.iter().any(|home| data.owns_home(*home, owner))
                            && !data.spaces.iter().any(|known| homes.contains(&known.id)))
                })
        })
    }

    /// Confirmations belong only to the current pending move and never travel with a record.
    pub fn pending_moves(&self) -> Vec<Move> {
        self.read(|data| data.moves.clone())
    }

    /// Missing records can still arrive later. Only an observed deletion ends a space.
    pub fn is_deleted(&self, account: Uuid, target: Shared) -> bool {
        self.read(|data| {
            let record = match target {
                Shared::Goal(id) => data.goals.get(id).map(|row| row.record()),
                Shared::Project(id) => data.projects.get(id).map(|row| row.record()),
            };
            record.is_some_and(|record| record.owner() == account && record.is_deleted())
        })
    }

    /// Live goals and projects of the account, a project with its goal.
    pub fn owned(&self, account: Uuid) -> Vec<(Shared, Option<Uuid>)> {
        self.read(|data| {
            let goals = data
                .goals
                .values()
                .filter(|goal| !goal.record().is_deleted() && goal.record().owner() == account)
                .map(|goal| (Shared::Goal(goal.record().id()), None));
            let projects = data
                .projects
                .values()
                .filter(|row| !row.record().is_deleted() && row.record().owner() == account)
                .map(|row| (Shared::Project(row.id()), row.header.goal_id()));
            goals.chain(projects).collect()
        })
    }

    /// Takes tasks away from people who left. Reports tasks that cannot advance, by project.
    pub fn unassign_departed(
        &self,
        account: Uuid,
        at: Timestamp,
    ) -> DomainResult<BTreeMap<Uuid, usize>> {
        let at = Timestamp::from_microsecond(at.as_microsecond()).unwrap_or(at);
        self.write(|data| {
            let mut edits = Vec::new();
            let mut skipped = BTreeMap::new();
            for row in data.work.values().filter(|row| row.is_live()) {
                let record = row.record();
                if record.owner() != account || row.item.assignees().iter().all(|id| *id == account)
                {
                    continue;
                }
                let target = Shared::Project(row.parent.project_id());
                let staying: Vec<Uuid> = row
                    .item
                    .assignees()
                    .iter()
                    .copied()
                    .filter(|id| data.is_in(*id, account, target))
                    .collect();
                if staying.len() < row.item.assignees().len() {
                    // No revision remains for this one task. Leave the original intact and
                    // continue cleaning up assignments on the other tasks.
                    if record.revision() == i64::MAX {
                        *skipped.entry(row.parent.project_id()).or_default() += 1;
                        continue;
                    }
                    edits.push((row.id(), record.revision(), staying));
                }
            }
            for (id, expected_revision, staying) in edits {
                let Some(row) = data.work.edit(id) else {
                    continue;
                };
                let edit = Edit {
                    owner: account,
                    actor: account,
                    id,
                    expected_revision,
                    at,
                };
                row.item.assign(edit, staying)?;
                let record = *row.record();
                data.log(&record, account, &["assignees"]);
            }
            Ok(skipped)
        })
    }
}

impl Data {
    /// An owner keeps the deleted text privately. An editor can only send a removal.
    /// Check this on placement, so owners can still read and move older shared copies.
    fn deleted_owner(&self, kind: &str, id: Uuid) -> Option<Uuid> {
        let record = match kind {
            "work" => self.work.get(id)?.record(),
            "field" => self.fields.get(id)?.record(),
            "view" => self.views.get(id)?.record(),
            "label" => self.labels.get(id)?.record(),
            "label_assignment" => self.assignments.get(id)?.record(),
            "comment" => self.work.get(self.comments.get(id)?.task)?.record(),
            "activity" => self.work.get(self.events.get(id)?.record)?.record(),
            _ => return None,
        };
        record.is_deleted().then_some(record.owner())
    }

    fn placed(&self, (kind, id): (&'static str, Uuid)) -> Placed {
        // An editor may remove a dependency but not change it, and an attachment needs its file: a
        // deleted one leaves no trace.
        let gone = match kind {
            "attachment" => self
                .attachments
                .get(id)
                .is_none_or(|row| row.record().is_deleted()),
            "dependency" => self
                .dependencies
                .get(id)
                .is_none_or(|row| row.record().is_deleted()),
            _ => !self.has(kind, id),
        };
        Placed {
            kind,
            id,
            spaces: if gone {
                Some(Vec::new())
            } else if let Some(owner) = self.deleted_owner(kind, id) {
                Some(
                    self.spaces
                        .iter()
                        .filter(|space| space.target.is_none() && space.owner == owner)
                        .map(|space| space.id)
                        .collect(),
                )
            } else {
                self.homes(kind, id)
            },
        }
    }

    /// Whether an account works in a project: its owner and everyone who joined.
    pub fn is_in(&self, account: Uuid, owner: Uuid, target: Shared) -> bool {
        account == owner
            || self
                .people_in(target)
                .iter()
                .any(|member| member.account == account && member.invited_as.is_none())
    }
}

#[async_trait]
impl Directory for Store {
    async fn find(&self, handle: &str) -> Result<Option<Uuid>, HttpError> {
        Ok(self.read(|data| data.people.get(&handle.to_lowercase()).copied()))
    }

    async fn known(&self, accounts: &[Uuid]) -> Result<BTreeMap<Uuid, Person>, HttpError> {
        Ok(self.read(|data| {
            accounts
                .iter()
                .filter_map(|id| Some((*id, data.known.get(id)?.clone())))
                .collect()
        }))
    }
}
