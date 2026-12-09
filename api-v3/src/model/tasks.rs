use serde_json::Value;

/// A task definition in the form that gets uploaded to the /challenges/:id/tasks endpoint
#[derive(Clone, Debug, PartialEq)]
pub struct NewTask {
    /// The line of the NDJSON upload that this task came from (counting from 1)
    pub line: u64,
    /// The Feature's `id`, which identifies the task within its challenge.
    pub key: String,
    /// The Feature's geometry, as uploaded.
    pub geometry: Value,
    /// The Feature's properties, including `@id` for a key that names an OSM element.
    pub properties: serde_json::Map<String, Value>,
    /// The Feature's `cooperativeWork`, if it has any.
    pub cooperative_work: Option<CooperativeWork>,
    /// The Feature's `mr:priority` property, if it has one.
    pub priority: Option<Priority>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Priority {
    High,
    Medium,
    Low,
}

impl Priority {
    pub fn parse(s: &str) -> Option<Priority> {
        Some(match s {
            "high" => Priority::High,
            "medium" => Priority::Medium,
            "low" => Priority::Low,
            _ => return None,
        })
    }

    pub fn code(self) -> i32 {
        match self {
            Priority::High => 0,
            Priority::Medium => 1,
            Priority::Low => 2,
        }
    }
}

/// What kind of OSM edit a cooperative challenge's tasks propose.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CooperativeType {
    /// Tag changes, made in the MapRoulette UI.
    TagFix,
    /// An osmChange file, opened in JOSM.
    ChangeFile,
}

impl CooperativeType {
    pub fn name(self) -> &'static str {
        match self {
            CooperativeType::TagFix => "tag fix",
            CooperativeType::ChangeFile => "change file",
        }
    }
}

/// A task's proposed OSM edit, in v2's `cooperativeWork` format, which is stored verbatim.
#[derive(Clone, Debug, PartialEq)]
pub struct CooperativeWork {
    pub kind: CooperativeType,
    pub json: Value,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UploadTarget {
    /// The kind of cooperative work the challenge's tasks carry, if any.
    pub cooperative_type: Option<CooperativeType>,
    /// The challenge has tasks, open or not.
    pub has_tasks: bool,
    /// Archived by its owner. An archive by v2's stale job doesn't count.
    pub archived: bool,
}

/// Summary of what an upload changed. Every uploaded task is counted exactly
/// once in `created`, `updated`, `unchanged` or `reopened`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct UploadCounts {
    pub created: u64,
    pub updated: u64,
    pub unchanged: u64,
    pub reopened: u64,
    /// Open tasks that weren't in the upload.
    pub closed: u64,
    /// Open tasks in the challenge afterwards.
    pub open_tasks: u64,
}

/// A feature that the database found a problem with, after the upload was parsed.
#[derive(Clone, Debug, PartialEq)]
pub struct InvalidTask {
    pub line: u64,
    pub key: String,
    /// A JSON Pointer to the problem field, within the line's Feature
    pub pointer: String,
    pub message: String,
}
