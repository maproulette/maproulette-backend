use time::OffsetDateTime;

use super::{CommentId, TaskId, UserRef};

/// A comment on a challenge, or on one of its tasks.
#[derive(Clone, Debug, PartialEq)]
pub struct Comment {
    pub id: CommentId,
    /// None for a comment on the challenge itself.
    pub task_id: Option<TaskId>,
    pub created_at: OffsetDateTime,
    /// None for an erased user, or an OSM user with no MapRoulette account.
    pub user: Option<UserRef>,
    /// None if it was deleted.
    pub comment: Option<String>,
}
