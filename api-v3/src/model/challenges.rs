use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use utoipa::ToSchema;

use super::{ChallengeId, CooperativeType, UserRef};

#[derive(Clone, Debug, PartialEq)]
pub struct Challenge {
    pub id: ChallengeId,
    pub name: String,
    pub description: Option<String>,
    pub instruction: Option<String>,
    pub difficulty: Option<Difficulty>,
    pub changeset_comment: Option<String>,
    pub changeset_source: Option<String>,
    pub info_url: Option<String>,
    pub imagery: Option<String>,
    pub metadata: BTreeMap<String, String>,
    pub visibility: Visibility,
    pub paused: bool,
    pub archived: bool,
    pub owner: Owner,
    pub counts: TaskCounts,
    pub prioritized: bool,
    pub bbox: Option<[f64; 4]>,
    pub cooperative: Option<CooperativeType>,
    pub created_at: OffsetDateTime,
    pub modified_at: OffsetDateTime,
    pub tasks_refreshed_at: Option<OffsetDateTime>,
    pub last_activity_at: Option<OffsetDateTime>,
}

impl Challenge {
    /// Returns true if the challenge is completed, false otherwise
    /// (if it still has open tasks, has zero tasks, or was archived).
    pub fn complete(&self) -> bool {
        let c = &self.counts;
        c.open == 0 && c.resolved() + c.closed > 0 && !self.archived
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum Visibility {
    /// Discoverable in search and on the explore page
    Public,
    /// Not listed, but anyone with the link can find it
    Unlisted,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum Difficulty {
    Easy,
    Normal,
    Expert,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Owner {
    User(UserRef),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TaskCounts {
    pub open: i64,
    pub closed: i64,
    pub fixed: i64,
    pub not_an_issue: i64,
    pub already_fixed: i64,
    pub cant_complete: i64,
}

impl TaskCounts {
    pub fn resolved(&self) -> i64 {
        self.fixed + self.not_an_issue + self.already_fixed + self.cant_complete
    }
}
