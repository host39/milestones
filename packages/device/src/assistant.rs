use std::cmp::Reverse;

use async_trait::async_trait;
use milestones_core::{AssistantReply, AssistantReplyRepository, DomainResult, RETAINED_REPLIES};
use uuid::Uuid;

use crate::store::{Data, Store};

impl Data {
    /// Newest first.
    fn replies(&self) -> Vec<&AssistantReply> {
        let mut replies: Vec<&AssistantReply> = self.chats.values().collect();
        replies.sort_by_key(|reply| Reverse((reply.created_at, reply.id)));
        replies
    }

    fn remove_replies(&mut self, keep: usize) {
        let old: Vec<Uuid> = self.replies().iter().skip(keep).map(|old| old.id).collect();
        for id in old {
            self.chats.remove(id);
        }
    }
}

#[async_trait]
impl AssistantReplyRepository for Store {
    async fn list(&self, _owner: Uuid) -> DomainResult<Vec<AssistantReply>> {
        Ok(self.read(|data| {
            let replies = data.replies().into_iter();
            replies.take(RETAINED_REPLIES).cloned().collect()
        }))
    }

    async fn save(&self, _owner: Uuid, reply: AssistantReply) -> DomainResult<()> {
        self.write(|data| {
            if !data.chats.contains(reply.id) {
                data.require_new_id(reply.id)?;
                data.chats.set(reply.id, reply);
                data.remove_replies(RETAINED_REPLIES);
            }
            Ok(())
        })
    }

    async fn clear(&self, _owner: Uuid) -> DomainResult<()> {
        self.write(|data| {
            data.remove_replies(0);
            Ok(())
        })
    }
}
