use jiff::Timestamp;
use uuid::Uuid;

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ActivityAction {
    Created,
    Updated,
    Deleted,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Activity {
    pub revision: i64,
    pub user_id: Uuid,
    pub occurred_at: Timestamp,
    pub action: ActivityAction,
    pub changed_fields: Vec<&'static str>,
}
