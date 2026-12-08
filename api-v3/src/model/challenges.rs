use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use utoipa::ToSchema;

use super::{ChallengeId, CooperativeType, UserRef};

#[derive(Clone, Debug, PartialEq)]
pub struct Challenge {
    pub id: ChallengeId,
    pub name: String,
    pub description: String,
    pub instruction: String,
    pub difficulty: Difficulty,
    pub changeset_comment: String,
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

/// Settings provided when creating a challenge.
#[derive(Clone, Debug, PartialEq)]
pub struct ChallengeSettings {
    pub name: String,
    pub description: String,
    pub instruction: String,
    pub difficulty: Difficulty,
    pub changeset_comment: String,
    pub changeset_source: Option<String>,
    pub info_url: Option<String>,
    pub imagery: Option<String>,
    pub metadata: BTreeMap<String, String>,
}

impl ChallengeSettings {
    /// Returns the settings with the change applied.
    pub fn apply(&self, change: SettingsChange) -> ChallengeSettings {
        let mut metadata = self.metadata.clone();
        for (key, value) in change.metadata {
            match value {
                Some(v) => metadata.insert(key, v),
                None => metadata.remove(&key),
            };
        }
        let s = self.clone();
        ChallengeSettings {
            name: change.name.unwrap_or(s.name),
            description: change.description.unwrap_or(s.description),
            instruction: change.instruction.unwrap_or(s.instruction),
            difficulty: change.difficulty.unwrap_or(s.difficulty),
            changeset_comment: change.changeset_comment.unwrap_or(s.changeset_comment),
            changeset_source: change.changeset_source.unwrap_or(s.changeset_source),
            info_url: change.info_url.unwrap_or(s.info_url),
            imagery: change.imagery.unwrap_or(s.imagery),
            metadata,
        }
    }

    /// The names of the fields whose values differ in `other`, in the DTO's order.
    pub fn changed_fields(&self, other: &ChallengeSettings) -> Vec<&'static str> {
        let (a, b) = (self, other);
        [
            ("name", a.name != b.name),
            ("description", a.description != b.description),
            ("instruction", a.instruction != b.instruction),
            ("difficulty", a.difficulty != b.difficulty),
            (
                "changeset_comment",
                a.changeset_comment != b.changeset_comment,
            ),
            ("changeset_source", a.changeset_source != b.changeset_source),
            ("info_url", a.info_url != b.info_url),
            ("imagery", a.imagery != b.imagery),
            ("metadata", a.metadata != b.metadata),
        ]
        .into_iter()
        .filter_map(|(name, differs)| differs.then_some(name))
        .collect()
    }
}

/// Settings provided when updating a challenge via PATCH. If a field
/// is set to `None` (absent in the request JSON), we leave it unchanged;
/// if it's `Some(None)` (explicitly nulled in the JSON), we clear it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SettingsChange {
    pub name: Option<String>,
    pub description: Option<String>,
    pub instruction: Option<String>,
    pub difficulty: Option<Difficulty>,
    pub changeset_comment: Option<String>,
    pub changeset_source: Option<Option<String>>,
    pub info_url: Option<Option<String>>,
    pub imagery: Option<Option<String>>,
    /// merged into the stored metadata (a value of `None` deletes the key)
    pub metadata: BTreeMap<String, Option<String>>,
}

/// Whether a challenge is listed, paused and archived.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Lifecycle {
    pub visibility: Visibility,
    pub paused: bool,
    pub archived: bool,
}

impl Lifecycle {
    pub fn apply(self, change: LifecycleChange) -> Lifecycle {
        Lifecycle {
            visibility: change.visibility.unwrap_or(self.visibility),
            paused: change.paused.unwrap_or(self.paused),
            archived: change.archived.unwrap_or(self.archived),
        }
    }
}

/// Lifecycle changes from a PATCH. None leaves a field unchanged.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct LifecycleChange {
    pub visibility: Option<Visibility>,
    pub paused: Option<bool>,
    pub archived: Option<bool>,
}

/// A challenge's settings and lifecycle, as stored. `db::challenges::for_update` reads it
/// with the row locked, so a PATCH can compare against it.
#[derive(Clone, Debug, PartialEq)]
pub struct ChallengeState {
    pub settings: ChallengeSettings,
    pub lifecycle: Lifecycle,
}

impl ChallengeState {
    pub fn apply(&self, change: ChallengeChange) -> ChallengeState {
        ChallengeState {
            settings: self.settings.apply(change.settings),
            lifecycle: self.lifecycle.apply(change.lifecycle),
        }
    }
}

/// Everything a PATCH can change.
#[derive(Clone, Debug, PartialEq)]
pub struct ChallengeChange {
    pub settings: SettingsChange,
    pub lifecycle: LifecycleChange,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum Visibility {
    /// Discoverable in search and on the explore page
    Public,
    /// Not listed, but anyone with the link can find it
    Unlisted,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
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

#[cfg(test)]
mod tests {
    use super::*;

    fn settings() -> ChallengeSettings {
        ChallengeSettings {
            name: "Fix websites".into(),
            description: "About".into(),
            instruction: "Check {{website}}".into(),
            difficulty: Difficulty::Easy,
            changeset_comment: "#maproulette".into(),
            changeset_source: Some("survey".into()),
            info_url: None,
            imagery: None,
            metadata: [("a".into(), "1".into()), ("b".into(), "2".into())].into(),
        }
    }

    /// Applies the change, and returns the new settings with the fields that changed.
    fn apply(change: SettingsChange) -> (ChallengeSettings, Vec<&'static str>) {
        let old = settings();
        let new = old.apply(change);
        let changed = old.changed_fields(&new);
        (new, changed)
    }

    #[test]
    fn an_empty_change_changes_nothing() {
        let (s, changed) = apply(SettingsChange::default());
        assert_eq!(s, settings());
        assert!(changed.is_empty());
    }

    #[test]
    fn names_only_the_fields_whose_values_changed() {
        let (s, changed) = apply(SettingsChange {
            name: Some("Fix websites".into()),
            difficulty: Some(Difficulty::Expert),
            changeset_source: Some(None),
            info_url: Some(None),
            imagery: Some(Some("Bing".into())),
            ..SettingsChange::default()
        });
        assert_eq!(changed, ["difficulty", "changeset_source", "imagery"]);
        assert_eq!(s.difficulty, Difficulty::Expert);
        assert_eq!(s.changeset_source, None);
        assert_eq!(s.imagery.as_deref(), Some("Bing"));
    }

    #[test]
    fn merges_metadata_by_key() {
        let (s, changed) = apply(SettingsChange {
            metadata: [
                ("a".into(), None),
                ("c".into(), Some("3".into())),
                ("missing".into(), None),
            ]
            .into(),
            ..SettingsChange::default()
        });
        assert_eq!(changed, ["metadata"]);
        assert_eq!(
            s.metadata,
            [("b".into(), "2".into()), ("c".into(), "3".into())].into()
        );

        let (_, changed) = apply(SettingsChange {
            metadata: [("a".into(), Some("1".into())), ("x".into(), None)].into(),
            ..SettingsChange::default()
        });
        assert!(changed.is_empty());
    }
}
