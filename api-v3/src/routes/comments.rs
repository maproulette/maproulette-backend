//! Comments: `GET` and `POST /challenges/:id/comments`, and `GET /tasks/:id/comments`.

use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use utoipa::{IntoParams, ToSchema};

use super::extract::{JsonBody, Path, Query};
use super::pagination::{Cursor, Limit, ListUrl, Page};
use super::users::UserDto;
use crate::AppState;
use crate::auth::{Principal, public_cache};
use crate::authz;
use crate::db;
use crate::db::comments::{CommentsOn, Position};
use crate::error::{Error, FieldError, Problem};
use crate::model::{ChallengeId, Comment, CommentId, TaskId};
use crate::service;

const MAX_COMMENT_CHARS: usize = 10_000;

/// A comment on a challenge or on one of its tasks.
#[derive(Serialize, ToSchema)]
pub struct CommentDto {
    /// The comment's id. Challenge comments and task comments are numbered separately, so
    /// the id is unique only together with `task_id`.
    id: CommentId,
    /// The task it's on, or null for a comment on the challenge itself.
    #[schema(required = true)]
    task_id: Option<TaskId>,
    #[serde(with = "time::serde::rfc3339")]
    created_at: OffsetDateTime,
    /// Null for a deleted account, or an OSM user who never signed in to MapRoulette.
    #[schema(required = true)]
    user: Option<UserDto>,
    /// The comment, in Markdown, or null if it was deleted.
    #[schema(required = true)]
    comment: Option<String>,
}

impl From<Comment> for CommentDto {
    fn from(c: Comment) -> CommentDto {
        CommentDto {
            id: c.id,
            task_id: c.task_id,
            created_at: c.created_at,
            user: c.user.map(UserDto::from),
            comment: c.comment,
        }
    }
}

/// A comment's place in the list: when it was made, whether it's on a task, and its id.
#[derive(Serialize, Deserialize)]
struct Key(
    #[serde(with = "time::serde::rfc3339")] OffsetDateTime,
    bool,
    i32,
);

impl From<Key> for Position {
    fn from(Key(created_at, on_task, id): Key) -> Position {
        Position {
            created_at,
            on_task,
            id: CommentId(id),
        }
    }
}

#[derive(Deserialize, IntoParams)]
#[serde(deny_unknown_fields)]
#[into_params(parameter_in = Query)]
pub struct ChallengeCommentsQuery {
    /// Include the comments on the challenge's tasks too.
    #[serde(default)]
    #[param(default = false)]
    tasks: bool,
    #[param(value_type = Option<String>)]
    cursor: Option<Cursor<Key>>,
    #[serde(default)]
    #[param(value_type = Option<u32>, minimum = 1, maximum = 100, default = 50)]
    limit: Limit<50, 100>,
}

#[derive(Deserialize, IntoParams)]
#[serde(deny_unknown_fields)]
#[into_params(parameter_in = Query)]
pub struct TaskCommentsQuery {
    #[param(value_type = Option<String>)]
    cursor: Option<Cursor<Key>>,
    #[serde(default)]
    #[param(value_type = Option<u32>, minimum = 1, maximum = 100, default = 50)]
    limit: Limit<50, 100>,
}

/// Lists the comments on a challenge, oldest first. Anyone can read them.
#[utoipa::path(
    get,
    path = "/challenges/{id}/comments",
    tag = "comments",
    security((), ("session" = []), ("bearer" = [])),
    params(("id" = ChallengeId, Path, description = "The challenge's id"), ChallengeCommentsQuery),
    responses(
        (status = 200, description = "A page of comments", body = [CommentDto], headers(("link" = String, description = "`<url>; rel=\"next\"`: the next page. Absent on the last page."))),
        (status = 401, description = "An invalid token", body = Problem, content_type = "application/problem+json"),
        (status = 404, description = "No such challenge", body = Problem, content_type = "application/problem+json"),
        (status = 422, description = "An invalid query parameter", body = Problem, content_type = "application/problem+json"),
    ),
)]
pub async fn list_on_challenge(
    State(state): State<AppState>,
    Path(id): Path<ChallengeId>,
    Query(query): Query<ChallengeCommentsQuery>,
    url: ListUrl,
) -> Result<impl IntoResponse, Error> {
    let on = CommentsOn::Challenge {
        id,
        tasks: query.tasks,
    };
    list(&state, on, query.cursor, query.limit.0, &url).await
}

/// Lists the comments on a task, oldest first. Anyone can read them.
#[utoipa::path(
    get,
    path = "/tasks/{id}/comments",
    tag = "comments",
    security((), ("session" = []), ("bearer" = [])),
    params(("id" = TaskId, Path, description = "The task's id"), TaskCommentsQuery),
    responses(
        (status = 200, description = "A page of comments", body = [CommentDto], headers(("link" = String, description = "`<url>; rel=\"next\"`: the next page. Absent on the last page."))),
        (status = 401, description = "An invalid token", body = Problem, content_type = "application/problem+json"),
        (status = 404, description = "No such task", body = Problem, content_type = "application/problem+json"),
        (status = 422, description = "An invalid query parameter", body = Problem, content_type = "application/problem+json"),
    ),
)]
pub async fn list_on_task(
    State(state): State<AppState>,
    Path(id): Path<TaskId>,
    Query(query): Query<TaskCommentsQuery>,
    url: ListUrl,
) -> Result<impl IntoResponse, Error> {
    list(
        &state,
        CommentsOn::Task(id),
        query.cursor,
        query.limit.0,
        &url,
    )
    .await
}

#[derive(Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct NewComment {
    /// The comment, in Markdown. Leading and trailing whitespace is removed.
    #[schema(min_length = 1, max_length = 10000)]
    comment: String,
}

impl NewComment {
    fn parse(self) -> Result<String, Error> {
        let comment = self.comment.trim();
        let message = if comment.is_empty() {
            "must not be empty".to_owned()
        } else if comment.chars().count() > MAX_COMMENT_CHARS {
            format!("must be at most {MAX_COMMENT_CHARS} characters")
        } else {
            return Ok(comment.to_owned());
        };
        Err(Error::Validation(vec![FieldError::pointer(
            "/comment", message,
        )]))
    }
}

/// Comments on a challenge, as the signed-in user. The challenge's owner and admins are
/// notified. This needs a browser session: tokens can't post comments yet.
#[utoipa::path(
    post,
    path = "/challenges/{id}/comments",
    tag = "comments",
    security(("session" = [])),
    params(("id" = ChallengeId, Path, description = "The challenge's id")),
    request_body = NewComment,
    responses(
        (status = 201, description = "The new comment", body = CommentDto),
        (status = 400, description = "The body isn't JSON", body = Problem, content_type = "application/problem+json"),
        (status = 401, description = "Not authenticated", body = Problem, content_type = "application/problem+json"),
        (status = 403, description = "A token rather than a session, or an untrusted origin", body = Problem, content_type = "application/problem+json"),
        (status = 404, description = "No such challenge", body = Problem, content_type = "application/problem+json"),
        (status = 415, description = "The body isn't `application/json`", body = Problem, content_type = "application/problem+json"),
        (status = 422, description = "The body is invalid", body = Problem, content_type = "application/problem+json"),
    ),
)]
pub async fn post_on_challenge(
    State(state): State<AppState>,
    principal: Principal,
    Path(id): Path<ChallengeId>,
    JsonBody(body): JsonBody<NewComment>,
) -> Result<impl IntoResponse, Error> {
    let text = body.parse()?;
    let mut tx = state.db.begin().await?;
    let access = db::authz::challenge_access(&mut *tx, principal.user_id, id).await?;
    authz::comment_on_challenge(&principal, access)?;
    let comment =
        service::comments::post_on_challenge(&mut tx, id, principal.user_id, &text).await?;
    tx.commit().await?;
    Ok((StatusCode::CREATED, Json(CommentDto::from(comment))))
}

async fn list(
    state: &AppState,
    on: CommentsOn,
    cursor: Option<Cursor<Key>>,
    limit: u32,
    url: &ListUrl,
) -> Result<impl IntoResponse + use<>, Error> {
    if !db::comments::readable(&state.db, on).await? {
        return Err(Error::NotFound);
    }
    let after = cursor.map(|Cursor(key)| key.into());
    let comments = db::comments::list(&state.db, on, after, limit + 1).await?;
    let page = Page::new(comments, limit, url, |c| {
        Key(c.created_at, c.task_id.is_some(), c.id.0)
    });
    Ok((public_cache(), page.map(CommentDto::from)))
}
