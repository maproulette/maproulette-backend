//! Challenges: `GET` and `POST /challenges`, and `GET`, `PATCH` and `DELETE /challenges/:id`.

use std::collections::{BTreeMap, HashMap};

use axum::Json;
use axum::extract::State;
use axum::http::{StatusCode, header};
use axum::response::IntoResponse;
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use utoipa::{IntoParams, ToSchema};

use super::challenge_settings::{ChallengePatch, NewChallenge, metadata_limits};
use super::extract::{JsonBody, Path, Query};
use super::pagination::{Cursor, Limit, ListUrl, Page};
use super::users::UserDto;
use crate::AppState;
use crate::auth::{Principal, public_cache};
use crate::authz;
use crate::db;
use crate::db::challenges::{ChallengeFilter, Position};
use crate::error::{Error, FieldError, Problem};
use crate::model::{
    Challenge, ChallengeId, CooperativeType, Difficulty, Owner, Role, TaskCounts, Visibility,
};
use crate::service;
use crate::service::challenges::{CreateError, DeleteError, UpdateError};

#[derive(Serialize, ToSchema)]
pub struct ChallengeDto {
    id: ChallengeId,
    name: String,
    /// What the challenge is about, in Markdown. Empty on a few challenges from before API v3.
    description: String,
    /// What mappers should do on each task, in Markdown. `{{property}}` is replaced with the
    /// task's value for that property. Empty on a few challenges from before API v3.
    instruction: String,
    difficulty: Difficulty,
    /// A suggested changeset comment for changesets that fix this challenge's tasks. Empty on a
    /// few challenges from before API v3.
    changeset_comment: String,
    /// A suggested `source` tag for those changesets.
    #[schema(required = true)]
    changeset_source: Option<String>,
    /// A link to more information, such as an organized editing page.
    #[schema(required = true)]
    info_url: Option<String>,
    /// The recommended imagery to use when working on this challenge. The string must either
    /// be an [editor layer index](https://github.com/osmlab/editor-layer-index) id, or a URL
    /// template for a raster tile server (XYZ, TMS, WMS) using ELI's placeholder syntax.
    #[schema(required = true)]
    imagery: Option<String>,
    /// Metadata that authors can add to the challenge for clients to read. These fields
    /// are not interpreted by the backend. Keys should be namespaced to avoid collisions
    /// (e.g. `maproulette.org/overpass_query` or `example.com/internal_mr_challenge_type`).
    metadata: BTreeMap<String, String>,
    visibility: Visibility,
    /// Whether work on the challenge is paused (prevents anyone from resolving tasks).
    paused: bool,
    /// Whether the challenge was ended without being completed. Archiving cannot be undone.
    archived: bool,
    /// Whether the challenge has tasks, none of them is open, and it isn't archived.
    complete: bool,
    /// Who the challenge belongs to.
    owner: OwnerDto,
    counts: CountsDto,
    /// Whether the challenge's tasks have priorities, set by the latest upload's `mr:priority`.
    prioritized: bool,
    /// The bounding box of the challenge's tasks, as `[west, south, east, north]`.
    #[schema(required = true)]
    bbox: Option<[f64; 4]>,
    /// The kind of OSM edit the challenge's tasks propose, if it's a cooperative challenge.
    #[schema(required = true)]
    cooperative: Option<CooperativeDto>,
    #[serde(with = "time::serde::rfc3339")]
    created_at: OffsetDateTime,
    /// When the challenge last changed: its settings, its archiving or its tasks' states.
    /// Changes to its project and to its owner don't count.
    #[serde(with = "time::serde::rfc3339")]
    modified_at: OffsetDateTime,
    /// When tasks were last uploaded, or null if they never were.
    #[serde(with = "time::serde::rfc3339::option")]
    #[schema(required = true)]
    tasks_refreshed_at: Option<OffsetDateTime>,
    /// When someone last resolved, skipped or commented on one of its tasks, or commented on
    /// the challenge. Null if nobody has.
    #[serde(with = "time::serde::rfc3339::option")]
    #[schema(required = true)]
    last_activity_at: Option<OffsetDateTime>,
    /// What the caller can do with the challenge. Null for anonymous requests and for tokens
    /// without `challenges:read`.
    #[schema(required = true)]
    viewer: Option<ViewerDto>,
}

#[derive(Serialize, ToSchema)]
pub struct ViewerDto {
    /// The caller's role on the challenge, or null if they have none. Unlike `role=` on
    /// `GET /challenges`, this counts a superuser's access to every challenge.
    #[schema(required = true)]
    role: Option<RoleDto>,
}

#[derive(Serialize, ToSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum OwnerDto {
    User(UserDto),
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

impl ChallengeDto {
    fn new(c: Challenge, viewer: Option<ViewerDto>) -> ChallengeDto {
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
            imagery: c.imagery,
            metadata: c.metadata,
            visibility: c.visibility,
            paused: c.paused,
            archived: c.archived,
            owner: match c.owner {
                Owner::User(u) => OwnerDto::User(u.into()),
            },
            counts: c.counts.into(),
            prioritized: c.prioritized,
            bbox: c.bbox,
            cooperative: c.cooperative.map(|t| match t {
                CooperativeType::TagFix => CooperativeDto::TagFix,
                CooperativeType::ChangeFile => CooperativeDto::ChangeFile,
            }),
            created_at: c.created_at,
            modified_at: c.modified_at,
            tasks_refreshed_at: c.tasks_refreshed_at,
            last_activity_at: c.last_activity_at,
            viewer,
        }
    }
}

async fn viewer(
    db: impl sqlx::PgExecutor<'_>,
    principal: Option<&Principal>,
    id: ChallengeId,
) -> Result<Option<ViewerDto>, Error> {
    let Some(user) = authz::viewer(principal) else {
        return Ok(None);
    };
    let access = db::authz::challenge_access(db, user, id).await?;
    Ok(Some(ViewerDto {
        role: authz::viewer_role(access).map(RoleDto::from),
    }))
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
    principal: Option<Principal>,
    Path(id): Path<ChallengeId>,
) -> Result<impl IntoResponse, Error> {
    let challenge = db::challenges::get(&state.db, id)
        .await?
        .ok_or(Error::NotFound)?;
    let viewer = viewer(&state.db, principal.as_ref(), id).await?;
    Ok((public_cache(), Json(ChallengeDto::new(challenge, viewer))))
}

/// Creates a challenge owned by the caller. It starts unlisted by default, and has no
/// tasks until the user uploads some (see `PUT /api/v3/challenges/:id/tasks`).
#[utoipa::path(
    post,
    path = "/challenges",
    operation_id = "create_challenge",
    tag = "challenges",
    security(("session" = []), ("bearer" = ["challenges:write"])),
    request_body = NewChallenge,
    responses(
        (status = 201, description = "The new challenge", body = ChallengeDto,
         headers(("Location" = String, description = "The challenge's URL"))),
        (status = 400, description = "The body isn't JSON", body = Problem, content_type = "application/problem+json"),
        (status = 401, description = "Not authenticated", body = Problem, content_type = "application/problem+json"),
        (status = 403, description = "A token without `challenges:write`, or an untrusted origin", body = Problem, content_type = "application/problem+json"),
        (status = 415, description = "The body isn't `application/json`", body = Problem, content_type = "application/problem+json"),
        (status = 422, description = "The body is invalid", body = Problem, content_type = "application/problem+json"),
    ),
)]
pub async fn create(
    State(state): State<AppState>,
    principal: Principal,
    JsonBody(body): JsonBody<NewChallenge>,
) -> Result<impl IntoResponse, Error> {
    authz::create_challenge(&principal)?;
    let settings = body.parse()?;
    let mut tx = state.db.begin().await?;
    let id = service::challenges::create(&mut tx, principal.user_id, &settings).await?;
    let challenge = db::challenges::get(&mut *tx, id)
        .await?
        .expect("the challenge was just created");
    let viewer = viewer(&mut *tx, Some(&principal), id).await?;
    tx.commit().await?;
    tracing::info!(challenge_id = %id, "created challenge");
    Ok((
        StatusCode::CREATED,
        [(header::LOCATION, format!("/api/v3/challenges/{id}"))],
        Json(ChallengeDto::new(challenge, viewer)),
    ))
}

impl From<CreateError> for Error {
    fn from(e: CreateError) -> Error {
        match e {
            CreateError::Database(e) => e.into(),
            e @ CreateError::NoHomeProject(_) => Error::Unexpected(e.into()),
        }
    }
}

/// Changes a challenge's settings and lifecycle. Fields left out of the body are left unchanged.
/// Archiving the challenge requires admin access (it's irreversible), after which the challenge
/// and its tasks are read-only.
#[utoipa::path(
    patch,
    path = "/challenges/{id}",
    tag = "challenges",
    security(("session" = []), ("bearer" = ["challenges:write"])),
    params(("id" = ChallengeId, Path, description = "The challenge's id")),
    request_body = ChallengePatch,
    responses(
        (status = 200, description = "The updated challenge", body = ChallengeDto),
        (status = 400, description = "The body isn't JSON", body = Problem, content_type = "application/problem+json"),
        (status = 401, description = "Not authenticated", body = Problem, content_type = "application/problem+json"),
        (status = 403, description = "Insufficient permissions to make the requested changes", body = Problem, content_type = "application/problem+json"),
        (status = 404, description = "No such challenge", body = Problem, content_type = "application/problem+json"),
        (status = 409, description = "The challenge is archived", body = Problem, content_type = "application/problem+json"),
        (status = 415, description = "The body isn't `application/json`", body = Problem, content_type = "application/problem+json"),
        (status = 422, description = "The body is invalid", body = Problem, content_type = "application/problem+json"),
    ),
)]
pub async fn update(
    State(state): State<AppState>,
    principal: Principal,
    Path(id): Path<ChallengeId>,
    JsonBody(body): JsonBody<ChallengePatch>,
) -> Result<Json<ChallengeDto>, Error> {
    let mut tx = state.db.begin().await?;
    let access = db::authz::challenge_access(&mut *tx, principal.user_id, id).await?;
    authz::update_challenge(&principal, access)?;
    let change = body.parse()?;
    let current = db::challenges::for_update(&mut *tx, id)
        .await?
        .ok_or(Error::NotFound)?;
    let new = current.apply(change);
    if new.lifecycle.archived && !current.lifecycle.archived {
        authz::archive_challenge(&principal, access)?;
    }
    // existing challenges can be over the limits, so they apply only to changes
    if new.settings.metadata != current.settings.metadata {
        let errors = metadata_limits(&new.settings.metadata);
        if !errors.is_empty() {
            return Err(Error::Validation(errors));
        }
    }
    service::challenges::update(&mut tx, id, principal.user_id, &current, &new).await?;
    let challenge = db::challenges::get(&mut *tx, id)
        .await?
        .ok_or(Error::NotFound)?;
    let viewer = viewer(&mut *tx, Some(&principal), id).await?;
    tx.commit().await?;
    if new != current {
        tracing::info!(
            challenge_id = %id,
            settings = ?current.settings.changed_fields(&new.settings),
            lifecycle = ?new.lifecycle,
            "changed challenge"
        );
    }
    Ok(Json(ChallengeDto::new(challenge, viewer)))
}

impl From<UpdateError> for Error {
    fn from(e: UpdateError) -> Error {
        match e {
            UpdateError::Archived => Error::Conflict(
                "The challenge is archived, and archived challenges can't be changed".into(),
            ),
            UpdateError::Database(e) => e.into(),
        }
    }
}

/// Deletes a challenge, with its tasks and its activity. This is meant for undoing a mistaken
/// create, so it's allowed only while no one has worked on the challenge's tasks. After that,
/// archive the challenge instead.
#[utoipa::path(
    delete,
    path = "/challenges/{id}",
    tag = "challenges",
    security(("session" = []), ("bearer" = ["challenges:write"])),
    params(("id" = ChallengeId, Path, description = "The challenge's id")),
    responses(
        (status = 204, description = "The challenge was deleted"),
        (status = 401, description = "Not authenticated", body = Problem, content_type = "application/problem+json"),
        (status = 403, description = "No admin access to the challenge, or an insufficient token scope", body = Problem, content_type = "application/problem+json"),
        (status = 404, description = "No such challenge", body = Problem, content_type = "application/problem+json"),
        (status = 409, description = "Can't delete the challenge because its tasks have been worked on", body = Problem, content_type = "application/problem+json"),
    ),
)]
pub async fn delete(
    State(state): State<AppState>,
    principal: Principal,
    Path(id): Path<ChallengeId>,
) -> Result<StatusCode, Error> {
    let mut tx = state.db.begin().await?;
    let access = db::authz::challenge_access(&mut *tx, principal.user_id, id).await?;
    authz::delete_challenge(&principal, access)?;
    service::challenges::delete(&mut tx, id).await?;
    tx.commit().await?;
    tracing::info!(challenge_id = %id, "deleted challenge");
    Ok(StatusCode::NO_CONTENT)
}

impl From<DeleteError> for Error {
    fn from(e: DeleteError) -> Error {
        match e {
            DeleteError::NotFound => Error::NotFound,
            DeleteError::Worked => Error::Conflict(
                "Tasks in this challenge have been worked on, so it can't be deleted. Archive it instead."
                    .into(),
            ),
            DeleteError::Database(e) => e.into(),
        }
    }
}

/// A role on a challenge. Each includes the ones before it: `read`, `write`, `admin`.
#[derive(Clone, Copy, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum RoleDto {
    Read,
    Write,
    Admin,
}

impl From<RoleDto> for Role {
    fn from(r: RoleDto) -> Role {
        match r {
            RoleDto::Read => Role::Read,
            RoleDto::Write => Role::Write,
            RoleDto::Admin => Role::Admin,
        }
    }
}

impl From<Role> for RoleDto {
    fn from(r: Role) -> RoleDto {
        match r {
            // the API has no separate owner or superuser role
            Role::SuperUser | Role::Owner | Role::Admin => RoleDto::Admin,
            Role::Write => RoleDto::Write,
            Role::Read => RoleDto::Read,
        }
    }
}

#[derive(Deserialize, IntoParams)]
#[serde(deny_unknown_fields)]
#[into_params(parameter_in = Query)]
pub struct ListQuery {
    /// Only return challenges the caller has been granted at least this role on.
    role: Option<RoleDto>,
    /// Only return challenges with this visibility.
    visibility: Option<Visibility>,
    /// Only return archived challenges (`true`), or only unarchived ones (`false`).
    archived: Option<bool>,
    /// Search challenge names. Each word of the query has to appear in the name, or be a
    /// close match to a word that appears. Order and case don't matter. Results are sorted
    /// with the best matches first.
    q: Option<String>,
    #[param(value_type = Option<String>)]
    cursor: Option<Cursor<(bool, bool, f32, i32)>>,
    #[serde(default)]
    #[param(value_type = Option<u32>, minimum = 1, maximum = 100, default = 50)]
    limit: Limit<50, 100>,
}

/// Lists challenges. This returns public challenges and unlisted ones that the user
/// has been granted a role on. They are returned newest first unless `q` is used, in
/// which case the best matches are returned first.
#[utoipa::path(
    get,
    path = "/challenges",
    operation_id = "list_challenges",
    tag = "challenges",
    security((), ("session" = []), ("bearer" = ["challenges:read"])),
    params(ListQuery),
    responses(
        (status = 200, description = "A page of challenges", body = [ChallengeDto], headers(("link" = String, description = "`<url>; rel=\"next\"`: the next page. Absent on the last page."))),
        (status = 401, description = "No credential with `role`, or an invalid token", body = Problem, content_type = "application/problem+json"),
        (status = 403, description = "A token without `challenges:read`, with `role`", body = Problem, content_type = "application/problem+json"),
        (status = 422, description = "An invalid query parameter", body = Problem, content_type = "application/problem+json"),
    ),
)]
pub async fn list(
    State(state): State<AppState>,
    principal: Option<Principal>,
    Query(query): Query<ListQuery>,
    url: ListUrl,
) -> Result<impl IntoResponse, Error> {
    let role = query.role.map(Role::from);
    let user = authz::list_challenges(principal.as_ref(), role)?;
    if query.q.as_deref().is_some_and(|q| q.trim().is_empty()) {
        return Err(Error::Validation(vec![FieldError::parameter(
            "q",
            "must have at least one word",
        )]));
    }
    let filter = ChallengeFilter {
        user,
        role,
        visibility: query.visibility,
        archived: query.archived,
        search: query.q,
    };
    let after = query
        .cursor
        .map(|Cursor((exact, all_words, score, id))| Position {
            exact,
            all_words,
            score,
            id: ChallengeId(id),
        });
    let limit = query.limit.0;
    let positions = db::challenges::list(&state.db, &filter, after, limit + 1).await?;
    let page = Page::new(positions, limit, &url, |p| {
        (p.exact, p.all_words, p.score, p.id.0)
    });
    let ids: Vec<ChallengeId> = page.items.iter().map(|p| p.id).collect();
    let mut viewers: HashMap<ChallengeId, ViewerDto> = match authz::viewer(principal.as_ref()) {
        Some(user) => ids
            .iter()
            .copied()
            .zip(db::authz::challenges_access(&state.db, user, &ids).await?)
            .map(|(id, access)| {
                let role = authz::viewer_role(access).map(RoleDto::from);
                (id, ViewerDto { role })
            })
            .collect(),
        None => HashMap::new(),
    };
    let mut challenges: HashMap<ChallengeId, Challenge> = db::challenges::by_ids(&state.db, &ids)
        .await?
        .into_iter()
        .map(|c| (c.id, c))
        .collect();
    // a challenge deleted between the two queries is left out of the page
    let mut items = Vec::new();
    for id in ids {
        if let Some(c) = challenges.remove(&id) {
            items.push(ChallengeDto::new(c, viewers.remove(&id)));
        }
    }
    Ok((
        public_cache(),
        Page {
            items,
            next: page.next,
        },
    ))
}
