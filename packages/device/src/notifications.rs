//! What the account is told about shared work. The server cannot read who is mentioned, so the
//! devices find it in the records that they read. Only what was read and chosen is stored.

use async_trait::async_trait;
use jiff::{SignedDuration, Timestamp};
use milestones_core::{
    DomainResult, NOTIFICATION_DAYS, Notification, NotificationKind, NotificationRepository,
    NotificationSettings, PaginatedResult, PaginationOptions, Shared, WorkScope, mentions,
};
use std::collections::BTreeMap;
use uuid::Uuid;

use crate::rows::{Choice, Concerned, DirectGrant, Inbox, Share};
use crate::store::{Data, Store, page};

/// Something that somebody else did.
struct Occurrence<'a> {
    id: Uuid,
    actor: Uuid,
    work: Uuid,
    at: Timestamp,
    concerned: &'a Concerned,
    /// What it is for someone who is assigned.
    kind: NotificationKind,
}

/// Records keep microseconds.
fn now() -> Timestamp {
    let now = milestones_core::clock::now();
    Timestamp::from_microsecond(now.as_microsecond()).unwrap_or(now)
}

fn oldest() -> Timestamp {
    milestones_core::clock::now() - SignedDuration::from_hours(24 * NOTIFICATION_DAYS)
}

fn is_expired(id: Uuid, oldest: Timestamp) -> bool {
    id.get_timestamp()
        .is_none_or(|at| i64::try_from(at.to_unix().0).is_ok_and(|at| at < oldest.as_second()))
}

impl Occurrence<'_> {
    fn told(&self, account: Uuid, choice: Option<&Choice>) -> Option<NotificationKind> {
        let wants = |kind| {
            choice.is_none_or(|choice| match kind {
                NotificationKind::Assigned => choice.assigned,
                NotificationKind::Mentioned => choice.mentioned,
                NotificationKind::Commented => choice.commented,
            })
        };
        let Concerned {
            assigned,
            mentioned,
        } = self.concerned;
        if mentioned.contains(&account) && wants(NotificationKind::Mentioned) {
            return Some(NotificationKind::Mentioned);
        }
        (assigned.contains(&account) && wants(self.kind)).then_some(self.kind)
    }
}

impl Inbox {
    fn choice(&self, at: Timestamp) -> Option<&Choice> {
        self.choices.iter().rfind(|choice| choice.since <= at)
    }
}

impl Data {
    /// The people in the project whose `@username` is in the text but was not in the previous one.
    pub fn mentioned(&self, owner: Uuid, project: Uuid, text: &str, previous: &str) -> Vec<Uuid> {
        let known = mentions(previous);
        mentions(text)
            .into_iter()
            .filter(|name| !known.contains(name))
            .filter_map(|name| self.people.get(&name).copied())
            .filter(|account| self.is_in(*account, owner, Shared::Project(project)))
            .collect()
    }

    /// What concerns the account, whether it wants to be told or not.
    fn occurrences(&self, account: Uuid) -> impl Iterator<Item = Occurrence<'_>> {
        let events = self.events.iter().map(|(id, event)| Occurrence {
            id,
            actor: event.actor,
            work: event.record,
            at: event.at,
            concerned: &event.concerned,
            kind: NotificationKind::Assigned,
        });
        let comments = self.comments.iter().map(|(id, comment)| Occurrence {
            id,
            actor: comment.author,
            work: comment.task,
            at: comment.created_at,
            concerned: &comment.concerned,
            kind: NotificationKind::Commented,
        });
        let oldest = oldest();
        events.chain(comments).filter(move |found| {
            let Concerned {
                assigned,
                mentioned,
            } = found.concerned;
            found.actor != account
                && found.at >= oldest
                && (assigned.contains(&account) || mentioned.contains(&account))
        })
    }

    fn notification(
        &self,
        account: Uuid,
        found: &Occurrence<'_>,
        inbox: &Inbox,
    ) -> Option<Notification> {
        let choice = inbox.choice(found.at);
        let kind = found.told(account, choice)?;
        let row = self.work.get(found.work)?;
        let project = row.parent.project_id();
        if choice.is_some_and(|choice| choice.muted.contains(&project)) {
            return None;
        }
        let (owner, _) = self.access(account, Shared::Project(project))?;
        let scope = WorkScope {
            parent: row.parent,
            item_id: found.work,
        };
        let work = self.live_work(owner, scope)?;
        Some(Notification {
            id: found.id,
            kind,
            actor: found.actor,
            project,
            project_title: self.projects.get(project)?.header.fields().title.clone(),
            work: found.work,
            work_title: work.item.fields().title.clone(),
            read: inbox.read.contains(&found.id),
            created_at: found.at,
        })
    }

    /// Newest first.
    fn notifications(&self, account: Uuid) -> Vec<Notification> {
        let inbox = self.inbox(account);
        let mut found: Vec<Notification> = self
            .occurrences(account)
            .filter_map(|found| self.notification(account, &found, &inbox))
            .collect();
        found.sort_by_key(|item| std::cmp::Reverse((item.created_at, item.id)));
        found
    }

    fn inbox(&self, account: Uuid) -> Inbox {
        self.inboxes.get(account).cloned().unwrap_or_default()
    }

    fn save_inbox(&mut self, account: Uuid, mut inbox: Inbox) {
        let oldest = oldest();
        inbox.read.retain(|id| !is_expired(*id, oldest));
        // The one that was in effect back then still counts.
        let past = inbox
            .choices
            .partition_point(|choice| choice.since <= oldest);
        inbox.choices.drain(..past.saturating_sub(1));
        self.inboxes.set(account, inbox);
    }
}

impl Store {
    /// The local label of a sharing key, if confirmed from this account.
    pub fn contact_name(&self, account: Uuid, fingerprint: &str) -> Option<String> {
        self.read(|data| {
            data.inboxes
                .get(account)?
                .contacts
                .get(fingerprint)
                .cloned()
        })
    }

    /// Keep the original label even if the server gives this account another name later.
    pub fn remember_contact(
        &self,
        account: Uuid,
        fingerprint: String,
        name: String,
    ) -> DomainResult<()> {
        self.write(|data| {
            let mut inbox = data.inbox(account);
            inbox.contacts.entry(fingerprint).or_insert(name);
            data.save_inbox(account, inbox);
            Ok(())
        })
    }

    /// Every group that the account made to share something.
    pub fn shares(&self, owner: Uuid) -> BTreeMap<Uuid, Share> {
        self.read(|data| data.inbox(owner).shares)
    }

    /// Notes what a new group is for. An earlier attempt for the same thing no longer counts.
    pub fn begin_share(&self, owner: Uuid, space: Uuid, target: Shared) -> DomainResult<()> {
        self.write(|data| {
            let mut inbox = data.inbox(owner);
            for share in inbox.shares.values_mut() {
                share.ended |= share.target == target;
            }
            let share = Share {
                target,
                ended: false,
            };
            inbox.shares.insert(space, share);
            data.save_inbox(owner, inbox);
            Ok(())
        })
    }

    pub fn end_share(&self, owner: Uuid, space: Uuid) -> DomainResult<()> {
        self.write(|data| {
            let mut inbox = data.inbox(owner);
            if let Some(share) = inbox.shares.get_mut(&space) {
                share.ended = true;
            }
            data.save_inbox(owner, inbox);
            Ok(())
        })
    }

    pub fn direct_grant(&self, owner: Uuid, space: Uuid, member: Uuid) -> Option<DirectGrant> {
        self.read(|data| {
            data.inboxes
                .get(owner)?
                .grants
                .get(&space)?
                .get(&member)
                .copied()
        })
    }

    /// Record the choice and its consequences for projects in a single private row.
    pub fn decide_grant(
        &self,
        owner: Uuid,
        space: Uuid,
        member: Uuid,
        grant: DirectGrant,
        projects: &[Uuid],
    ) -> DomainResult<()> {
        self.write(|data| {
            let mut inbox = data.inbox(owner);
            inbox.grants.entry(space).or_default().insert(member, grant);
            if grant == DirectGrant::Removed {
                for project in projects {
                    // A separately confirmed project invitation survives leaving its goal.
                    inbox
                        .grants
                        .entry(*project)
                        .or_default()
                        .entry(member)
                        .or_insert(DirectGrant::Confirm);
                }
            }
            data.save_inbox(owner, inbox);
            Ok(())
        })
    }
}

#[async_trait]
impl NotificationRepository for Store {
    async fn list(
        &self,
        account: Uuid,
        unread: bool,
        options: PaginationOptions,
    ) -> DomainResult<PaginatedResult<Notification>> {
        let mut found = self.read(|data| data.notifications(account));
        found.retain(|item| !unread || !item.read);
        Ok(page(found, options, |item| item))
    }

    async fn set_read(&self, account: Uuid, id: Uuid, read: bool) -> DomainResult<bool> {
        self.write(|data| {
            let mut found = data.notifications(account).into_iter();
            let Some(item) = found.find(|item| item.id == id) else {
                return Ok(false);
            };
            if item.read != read {
                let mut inbox = data.inbox(account);
                if read {
                    inbox.read.insert(id);
                } else {
                    inbox.read.remove(&id);
                }
                data.save_inbox(account, inbox);
            }
            Ok(true)
        })
    }

    async fn read_all(&self, account: Uuid) -> DomainResult<()> {
        self.write(|data| {
            let mut found = data.notifications(account);
            found.retain(|item| !item.read);
            if !found.is_empty() {
                let mut inbox = data.inbox(account);
                inbox.read.extend(found.iter().map(|item| item.id));
                data.save_inbox(account, inbox);
            }
            Ok(())
        })
    }

    async fn settings(&self, account: Uuid) -> DomainResult<NotificationSettings> {
        let last = self.read(|data| data.inbox(account).choices.pop());
        Ok(match last {
            Some(choice) => NotificationSettings {
                assigned: choice.assigned,
                mentioned: choice.mentioned,
                commented: choice.commented,
                muted: choice.muted,
            },
            None => NotificationSettings {
                assigned: true,
                mentioned: true,
                commented: true,
                muted: Vec::new(),
            },
        })
    }

    async fn save_settings(
        &self,
        account: Uuid,
        settings: &NotificationSettings,
    ) -> DomainResult<()> {
        self.write(|data| {
            let mut muted = settings.muted.clone();
            muted.sort_unstable();
            muted.dedup();
            muted.retain(|id| data.access(account, Shared::Project(*id)).is_some());
            let mut inbox = data.inbox(account);
            let mut since = now();
            if let Some(last) = inbox.choices.last() {
                // The clock of another device may be ahead.
                since = since.max(last.since);
                // Nothing happened under the last choice, so nobody misses it.
                if data.occurrences(account).all(|found| found.at < last.since) {
                    inbox.choices.pop();
                }
            }
            inbox.choices.push(Choice {
                since,
                assigned: settings.assigned,
                mentioned: settings.mentioned,
                commented: settings.commented,
                muted,
            });
            data.save_inbox(account, inbox);
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_confirmed_name_stays_in_the_accounts_own_inbox() {
        let account = Uuid::from_u128(1);
        let first = Store::default();
        let before = br#"{"choices":[],"read":[]}"#;
        first
            .load([("inbox", account, Some(before.as_slice()))])
            .expect("an inbox without contacts");
        for name in ["Morgan", "Robin"] {
            first
                .remember_contact(account, "key".to_owned(), name.to_owned())
                .expect("saved");
        }
        let pending = first.pending().expect("pending");
        assert_eq!(pending.len(), 1);
        let row = &pending[0];
        assert_eq!((row.kind, row.id), ("inbox", account));
        let next = Store::default();
        next.load([(row.kind, row.id, row.content.as_deref())])
            .expect("restored");
        assert_eq!(next.contact_name(account, "key").as_deref(), Some("Morgan"));
        assert_eq!(next.contact_name(account, "new key"), None);
        assert_eq!(next.contact_name(Uuid::from_u128(2), "key"), None);
    }

    #[test]
    fn removing_goal_access_preserves_a_separate_project_invitation() {
        let [owner, member, goal, direct, inherited] = [1, 2, 3, 4, 5].map(Uuid::from_u128);
        let first = Store::default();
        first
            .decide_grant(owner, direct, member, DirectGrant::Invited, &[])
            .expect("direct");
        first
            .remember_contact(owner, "key".to_owned(), "Morgan".to_owned())
            .expect("contact");
        first
            .decide_grant(
                owner,
                goal,
                member,
                DirectGrant::Removed,
                &[direct, inherited],
            )
            .expect("remove");
        let records = first.pending().expect("private row");
        assert_eq!(records.len(), 1);
        let row = &records[0];
        assert_eq!((row.kind, row.id), ("inbox", owner));

        let next = Store::default();
        next.load([(row.kind, row.id, row.content.as_deref())])
            .expect("second device");
        assert_eq!(next.contact_name(owner, "key").as_deref(), Some("Morgan"));
        assert_eq!(
            next.direct_grant(owner, goal, member),
            Some(DirectGrant::Removed)
        );
        assert_eq!(
            next.direct_grant(owner, direct, member),
            Some(DirectGrant::Invited)
        );
        assert_eq!(
            next.direct_grant(owner, inherited, member),
            Some(DirectGrant::Confirm)
        );
        assert_eq!(next.direct_grant(member, goal, owner), None);
        next.decide_grant(owner, goal, member, DirectGrant::Invited, &[])
            .expect("invite again");
        assert_eq!(
            next.direct_grant(owner, goal, member),
            Some(DirectGrant::Invited)
        );
    }
}
