use std::str::FromStr;

use serde::Serialize;
use time::OffsetDateTime;
use utoipa::ToSchema;

use super::{ChallengeId, TaskId, UploadCounts, UserRef, Visibility};

/// Something that happened to a challenge or one of its tasks, from the `events` table.
#[derive(Clone, Debug, PartialEq)]
pub struct Event {
    pub id: i64,
    /// The id of the transaction that recorded it. Events are ordered by `(xid, id)`.
    pub xid: i64,
    pub at: OffsetDateTime,
    pub challenge_id: ChallengeId,
    pub task_id: Option<TaskId>,
    /// None for the system, an erased user, or an OSM user with no MapRoulette account.
    pub user: Option<UserRef>,
    pub details: EventDetails,
}

/// What kind of event it was, and what's recorded only for that kind.
#[derive(Clone, Debug, PartialEq)]
pub enum EventDetails {
    Resolved {
        resolution: Resolution,
        started_at: Option<OffsetDateTime>,
    },
    Skipped {
        started_at: Option<OffsetDateTime>,
    },
    /// The comment is None if it was deleted.
    Commented {
        comment: Option<String>,
    },
    Reopened,
    Closed,
    TasksUploaded(UploadCounts),
    ChallengeCreated {
        name: String,
    },
    SettingsChanged {
        fields: Vec<String>,
    },
    VisibilityChanged {
        visibility: Visibility,
    },
    Paused,
    Resumed,
    Archived,
}

/// The kinds of event, as stored in `events.type` and named in the feed's `type` filter.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EventType {
    Resolved,
    Skipped,
    Commented,
    Reopened,
    Closed,
    TasksUploaded,
    ChallengeCreated,
    SettingsChanged,
    VisibilityChanged,
    Paused,
    Resumed,
    Archived,
}

impl EventType {
    pub fn parse(s: &str) -> Option<EventType> {
        Some(match s {
            "resolved" => EventType::Resolved,
            "skipped" => EventType::Skipped,
            "commented" => EventType::Commented,
            "reopened" => EventType::Reopened,
            "closed" => EventType::Closed,
            "tasks_uploaded" => EventType::TasksUploaded,
            "challenge_created" => EventType::ChallengeCreated,
            "settings_changed" => EventType::SettingsChanged,
            "visibility_changed" => EventType::VisibilityChanged,
            "paused" => EventType::Paused,
            "resumed" => EventType::Resumed,
            "archived" => EventType::Archived,
            _ => return None,
        })
    }

    pub fn as_str(self) -> &'static str {
        match self {
            EventType::Resolved => "resolved",
            EventType::Skipped => "skipped",
            EventType::Commented => "commented",
            EventType::Reopened => "reopened",
            EventType::Closed => "closed",
            EventType::TasksUploaded => "tasks_uploaded",
            EventType::ChallengeCreated => "challenge_created",
            EventType::SettingsChanged => "settings_changed",
            EventType::VisibilityChanged => "visibility_changed",
            EventType::Paused => "paused",
            EventType::Resumed => "resumed",
            EventType::Archived => "archived",
        }
    }
}

impl FromStr for EventType {
    type Err = &'static str;

    fn from_str(s: &str) -> Result<EventType, &'static str> {
        EventType::parse(s).ok_or("not an event type")
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum Resolution {
    Fixed,
    NotAnIssue,
    AlreadyFixed,
    CantComplete,
}

impl Resolution {
    pub fn parse(s: &str) -> Option<Resolution> {
        Some(match s {
            "fixed" => Resolution::Fixed,
            "not_an_issue" => Resolution::NotAnIssue,
            "already_fixed" => Resolution::AlreadyFixed,
            "cant_complete" => Resolution::CantComplete,
            _ => return None,
        })
    }
}
