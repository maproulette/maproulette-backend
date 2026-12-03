//! Challenges: `GET /challenges/:id`.

use axum::Json;
use axum::extract::State;
use serde::Serialize;
use time::OffsetDateTime;
use utoipa::ToSchema;

use super::extract::Path;
use crate::AppState;
use crate::db;
use crate::error::{Error, Problem};
use crate::model::{
    Challenge, ChallengeId, CooperativeType, Difficulty, Owner, TaskCounts, UserId, Visibility,
};

#[derive(Serialize, ToSchema)]
pub struct ChallengeDto {
    id: ChallengeId,
    name: String,
    /// What the challenge is about, in Markdown.
    #[schema(required = true)]
    description: Option<String>,
    /// What mappers should do on each task, in Markdown. `{{property}}` is replaced with the
    /// task's value for that property.
    #[schema(required = true)]
    instruction: Option<String>,
    #[schema(required = true)]
    difficulty: Option<Difficulty>,
    /// A suggested changeset comment for changesets that fix this challenge's tasks.
    #[schema(required = true)]
    changeset_comment: Option<String>,
    /// A suggested `source` tag for those changesets.
    #[schema(required = true)]
    changeset_source: Option<String>,
    /// A link to more information, such as an organized editing page.
    #[schema(required = true)]
    info_url: Option<String>,
    visibility: Visibility,
    /// Whether work on the challenge is paused (prevents anyone from resolving tasks).
    paused: bool,
    /// Whether the challenge was ended without being completed. Archiving cannot be undone.
    archived: bool,
    /// Whether the challenge has tasks, none of them is open, and it isn't archived.
    complete: bool,
    /// Whether the challenge has had no upload and no mapper activity for 6 months.
    stale: bool,
    /// Who the challenge belongs to.
    #[schema(required = true)]
    owner: Option<OwnerDto>,
    counts: CountsDto,
    /// The bounding box of the challenge's tasks, as `[west, south, east, north]`.
    #[schema(required = true)]
    bbox: Option<[f64; 4]>,
    /// The kind of OSM edit the challenge's tasks propose, if it's a cooperative challenge.
    #[schema(required = true)]
    cooperative: Option<CooperativeDto>,
    #[serde(with = "time::serde::rfc3339")]
    created_at: OffsetDateTime,
    /// When the challenge last changed: its settings, its archiving or its tasks' states.
    /// Changes to its project (including the project's visibility) and to its owner don't
    /// count.
    #[serde(with = "time::serde::rfc3339")]
    modified_at: OffsetDateTime,
    /// When tasks were last uploaded, or null if they never were.
    #[serde(with = "time::serde::rfc3339::option")]
    #[schema(required = true)]
    tasks_refreshed_at: Option<OffsetDateTime>,
}

#[derive(Serialize, ToSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum OwnerDto {
    User { id: UserId, name: String },
}

/// How many of the challenge's tasks are in each state.
#[derive(Serialize, ToSchema)]
pub struct CountsDto {
    open: i64,
    resolved: i64,
    closed: i64,
    by_resolution: ResolutionCountsDto,
}

#[derive(Serialize, ToSchema)]
pub struct ResolutionCountsDto {
    fixed: i64,
    not_an_issue: i64,
    already_fixed: i64,
    cant_complete: i64,
}

#[derive(Serialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum CooperativeDto {
    /// Tag changes, made in the MapRoulette UI.
    TagFix,
    /// An osmChange file, opened in JOSM.
    ChangeFile,
}

impl From<Challenge> for ChallengeDto {
    fn from(c: Challenge) -> ChallengeDto {
        ChallengeDto {
            complete: c.complete(),
            id: c.id,
            name: c.name,
            description: c.description,
            instruction: c.instruction,
            difficulty: c.difficulty,
            changeset_comment: c.changeset_comment,
            changeset_source: c.changeset_source,
            info_url: c.info_url,
            visibility: c.visibility,
            paused: c.paused,
            archived: c.archived,
            stale: c.stale,
            owner: c
                .owner
                .map(|Owner::User { id, name }| OwnerDto::User { id, name }),
            counts: c.counts.into(),
            bbox: c.bbox,
            cooperative: c.cooperative.map(|t| match t {
                CooperativeType::TagFix => CooperativeDto::TagFix,
                CooperativeType::ChangeFile => CooperativeDto::ChangeFile,
            }),
            created_at: c.created_at,
            modified_at: c.modified_at,
            tasks_refreshed_at: c.tasks_refreshed_at,
        }
    }
}

impl From<TaskCounts> for CountsDto {
    fn from(c: TaskCounts) -> CountsDto {
        CountsDto {
            open: c.open,
            resolved: c.resolved(),
            closed: c.closed,
            by_resolution: ResolutionCountsDto {
                fixed: c.fixed,
                not_an_issue: c.not_an_issue,
                already_fixed: c.already_fixed,
                cant_complete: c.cant_complete,
            },
        }
    }
}

/// Returns a challenge. Anyone can read any challenge, including unlisted and archived ones.
#[utoipa::path(
    get,
    path = "/challenges/{id}",
    tag = "challenges",
    security((), ("session" = []), ("bearer" = [])),
    params(("id" = ChallengeId, Path, description = "The challenge's id")),
    responses(
        (status = 200, description = "The challenge", body = ChallengeDto),
        (status = 401, description = "An invalid token", body = Problem, content_type = "application/problem+json"),
        (status = 404, description = "No such challenge", body = Problem, content_type = "application/problem+json"),
    ),
)]
pub async fn get(
    State(state): State<AppState>,
    Path(id): Path<ChallengeId>,
) -> Result<Json<ChallengeDto>, Error> {
    let challenge = db::challenges::get(&state.db, id)
        .await?
        .ok_or(Error::NotFound)?;
    Ok(Json(challenge.into()))
}
