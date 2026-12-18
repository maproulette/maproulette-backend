//! The activity feed: `GET /events`.

use axum::extract::State;
use serde::de::{Error as _, IntoDeserializer};
use serde::{Deserialize, Deserializer, Serialize};
use time::OffsetDateTime;
use utoipa::{IntoParams, ToSchema};

use super::challenge_tasks::UploadSummary;
use super::extract::{CommaSeparated, Query};
use super::pagination::{Cursor, Limit, ListUrl, Page};
use super::users::UserDto;
use crate::AppState;
use crate::auth::Principal;
use crate::authz;
use crate::db;
use crate::db::events::{EventFilter, WatermarkError};
use crate::error::{Error, FieldError, Problem};
use crate::model::{
    ChallengeId, Event, EventDetails, EventType, Resolution, TaskId, UserId, Visibility,
};

/// The max number of arguments for the `?challenge_id` query parameter
const MAX_CHALLENGES: usize = 100;

/// Something that happened to a challenge or one of its tasks. `type` says what, and which
/// other fields the event has.
#[derive(Serialize, ToSchema)]
pub struct EventDto {
    /// Unique ID of the event. IDs aren't guaranteed to be in chronological order; sort by `at`
    /// instead if you need that.
    id: i64,
    #[serde(with = "time::serde::rfc3339")]
    at: OffsetDateTime,
    challenge_id: ChallengeId,
    /// Null for an event about the challenge itself.
    #[schema(required = true)]
    task_id: Option<TaskId>,
    /// Null for the system, a deleted account, or an OSM user who never signed in to MapRoulette.
    #[schema(required = true)]
    user: Option<UserDto>,
    #[serde(flatten)]
    details: EventDetailsDto,
}

#[derive(Serialize, ToSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum EventDetailsDto {
    /// A mapper resolved the task.
    Resolved {
        /// The mapper's verdict.
        resolution: Resolution,
        /// When the mapper's claim on the task began, if they had one.
        #[serde(with = "time::serde::rfc3339::option")]
        #[schema(required = true)]
        started_at: Option<OffsetDateTime>,
    },
    /// A mapper skipped the task. It stays open for everyone else.
    Skipped {
        /// When the mapper's claim on the task began, if they had one.
        #[serde(with = "time::serde::rfc3339::option")]
        #[schema(required = true)]
        started_at: Option<OffsetDateTime>,
    },
    /// Someone commented on the task, or on the challenge if there's no task.
    Commented {
        /// The comment, or null if it was deleted.
        #[schema(required = true)]
        comment: Option<String>,
    },
    /// The task was put back in the queue by hand.
    Reopened,
    /// The task was taken out of the queue by hand.
    Closed,
    /// The challenge's author uploaded its tasks.
    TasksUploaded {
        /// What the upload changed.
        upload: UploadSummary,
    },
    /// The challenge was created.
    ChallengeCreated {
        /// The challenge's name when it was created.
        name: String,
    },
    /// Some of the challenge's settings changed.
    SettingsChanged {
        /// The names of the settings that changed, as in the challenge's representation
        /// (`name`, `instruction`, `metadata`, ...).
        fields: Vec<String>,
    },
    /// The challenge was made public or unlisted.
    VisibilityChanged {
        /// The new visibility.
        visibility: Visibility,
    },
    /// Work on the challenge was paused.
    Paused,
    /// Work on the challenge was resumed after a pause.
    Resumed,
    /// The challenge was archived.
    Archived,
}

impl From<Event> for EventDto {
    fn from(e: Event) -> EventDto {
        EventDto {
            id: e.id,
            at: e.at,
            challenge_id: e.challenge_id,
            task_id: e.task_id,
            user: e.user.map(UserDto::from),
            details: match e.details {
                EventDetails::Resolved {
                    resolution,
                    started_at,
                } => EventDetailsDto::Resolved {
                    resolution,
                    started_at,
                },
                EventDetails::Skipped { started_at } => EventDetailsDto::Skipped { started_at },
                EventDetails::Commented { comment } => EventDetailsDto::Commented { comment },
                EventDetails::Reopened => EventDetailsDto::Reopened,
                EventDetails::Closed => EventDetailsDto::Closed,
                EventDetails::TasksUploaded(counts) => EventDetailsDto::TasksUploaded {
                    upload: counts.into(),
                },
                EventDetails::ChallengeCreated { name } => {
                    EventDetailsDto::ChallengeCreated { name }
                }
                EventDetails::SettingsChanged { fields } => {
                    EventDetailsDto::SettingsChanged { fields }
                }
                EventDetails::VisibilityChanged { visibility } => {
                    EventDetailsDto::VisibilityChanged { visibility }
                }
                EventDetails::Paused => EventDetailsDto::Paused,
                EventDetails::Resumed => EventDetailsDto::Resumed,
                EventDetails::Archived => EventDetailsDto::Archived,
            },
        }
    }
}

impl From<WatermarkError> for Error {
    fn from(e: WatermarkError) -> Error {
        match e {
            WatermarkError::Db(e) => e.into(),
            e @ WatermarkError::XidsBehind { .. } => Error::Unexpected(e.into()),
        }
    }
}

/// `user_id`: `me`, or a user's id.
#[derive(Clone, Copy)]
enum UserParam {
    Me,
    Id(UserId),
}

impl<'de> Deserialize<'de> for UserParam {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        match s.as_str() {
            "me" => Ok(UserParam::Me),
            _ => s
                .parse()
                .map(|id| UserParam::Id(UserId(id)))
                .map_err(|_| D::Error::custom("must be `me` or a user id")),
        }
    }
}

/// The `cursor` parameter, either `now` or an opaque base64-encoded value returned in a
/// `Link` header which the client follows. Cursor values are JSON arrays so they all begin
/// with `W` when base64-encoded, and thus can't collide with the special value `now`.
enum FeedCursor {
    Now,
    At(Cursor<(i64, i64)>),
}

impl<'de> Deserialize<'de> for FeedCursor {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        match s.as_str() {
            "now" => Ok(FeedCursor::Now),
            _ => Cursor::deserialize(IntoDeserializer::<D::Error>::into_deserializer(s))
                .map(FeedCursor::At),
        }
    }
}

#[derive(Deserialize, IntoParams)]
#[serde(deny_unknown_fields)]
#[into_params(parameter_in = Query)]
pub struct EventQuery {
    /// Only events on these challenges, comma-separated. The caller needs a role on each.
    #[serde(default)]
    #[param(value_type = Option<String>)]
    challenge_id: CommaSeparated<i32>,
    /// Only events on this task. The caller needs a role on its challenge.
    #[param(value_type = Option<i32>)]
    task_id: Option<TaskId>,
    /// Only events by this user: `me`, or a user id. With `me`, events on any challenge.
    #[param(value_type = Option<String>)]
    user_id: Option<UserParam>,
    /// Only events of these types, comma-separated.
    #[serde(default, rename = "type")]
    #[param(rename = "type", value_type = Option<String>)]
    kind: CommaSeparated<EventType>,
    /// Where to start returning events from. If omitted, starts at the beginning. Use `now`
    /// to skip history and start at the present. Responses include a `Link` header with the
    /// cursor value for the next page.
    #[param(value_type = Option<String>)]
    cursor: Option<FeedCursor>,
    #[serde(default)]
    #[param(value_type = Option<u32>, minimum = 1, maximum = 1000, default = 100)]
    limit: Limit<100, 1000>,
}

/// Lists what happened to challenges and their tasks, in chronological order.
///
/// By default, this returns every event on every challenge where the caller has been granted
/// a role. Optional filters can narrow to events matching specific criteria.
///
/// Unlike other lists, a feed has no last page. Every response has a `Link` header which
/// callers can follow to get events that happened since their last request. Use `cursor=now`
/// if you want to start at the present (it returns no events, and a link to the current
/// position). If `Link` returns no items (or fewer than `limit` items), it means you're
/// caught up; wait a while before fetching the next `Link`.
///
/// Events are ordered by when their transaction started, and an event shows up only once no
/// running transaction could still add one before it, so a cursor never skips an event. The
/// feed can therefore lag by as long as the oldest write in progress.
#[utoipa::path(
    get,
    path = "/events",
    operation_id = "list_events",
    tag = "events",
    security(("session" = []), ("bearer" = ["challenges:read"])),
    params(EventQuery),
    responses(
        (status = 200, description = "A page of events", body = [EventDto], headers(("link" = String, description = "`<url>; rel=\"next\"`: where the next poll starts. Always present."))),
        (status = 401, description = "Not authenticated", body = Problem, content_type = "application/problem+json"),
        (status = 403, description = "No role on a challenge in `challenge_id`, or a token without `challenges:read`", body = Problem, content_type = "application/problem+json"),
        (status = 404, description = "A challenge in `challenge_id`, or the task in `task_id`, doesn't exist", body = Problem, content_type = "application/problem+json"),
        (status = 422, description = "An invalid query parameter", body = Problem, content_type = "application/problem+json"),
    ),
)]
pub async fn list(
    State(state): State<AppState>,
    principal: Principal,
    Query(query): Query<EventQuery>,
    url: ListUrl,
) -> Result<Page<EventDto>, Error> {
    let challenges: Vec<ChallengeId> = query.challenge_id.0.into_iter().map(ChallengeId).collect();
    if challenges.len() > MAX_CHALLENGES {
        return Err(Error::Validation(vec![FieldError::parameter(
            "challenge_id",
            format!("can name at most {MAX_CHALLENGES} challenges"),
        )]));
    }
    let user = query.user_id.map(|u| match u {
        UserParam::Me => principal.user_id,
        UserParam::Id(id) => id,
    });

    // You can read your own events on all challenges. For other users' events,
    // you need a role on every named challenge in the query. If none are named,
    // the endpoint returns events from all challenges you have a role grant on.
    let roles_of = if user == Some(principal.user_id) {
        authz::read_feed(&principal)?;
        None
    } else if challenges.is_empty() && query.task_id.is_none() {
        authz::read_feed(&principal)?;
        Some(principal.user_id)
    } else {
        let mut named = challenges.clone();
        if let Some(task) = query.task_id {
            named.push(
                db::challenges::of_task(&state.db, task)
                    .await?
                    .ok_or(Error::NotFound)?,
            );
        }
        for access in db::authz::challenges_access(&state.db, principal.user_id, &named).await? {
            authz::read_challenge_events(&principal, access)?;
        }
        None
    };

    let filter = EventFilter {
        challenges,
        task: query.task_id,
        user,
        types: query.kind.0,
        roles_of,
    };
    let limit = query.limit.0;
    let watermark = db::events::watermark(&state.db).await?;
    let after = match query.cursor {
        None => None,
        Some(FeedCursor::Now) => Some((watermark, 0)),
        Some(FeedCursor::At(Cursor(position))) => Some(position),
    };
    let events = db::events::list(&state.db, &filter, after, watermark, limit).await?;
    let next = match events.last() {
        Some(e) if events.len() == limit as usize => (e.xid, e.id),
        // A short page has seen every event below the watermark, so the next poll can start
        // there. Otherwise a filter that matches nothing recent would rescan everything since
        // its last match on every poll. Id 0 sorts before any event with the watermark's xid.
        _ => after.map_or((watermark, 0), |a| a.max((watermark, 0))),
    };
    Ok(Page {
        items: events.into_iter().map(EventDto::from).collect(),
        next: Some(url.next(&Cursor(next))),
    })
}
