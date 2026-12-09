use sqlx::PgExecutor;
use time::OffsetDateTime;

use crate::model::{ChallengeId, Comment, CommentId, OsmUserId, TaskId, UserId, UserRef};

/// Which comments to list.
#[derive(Clone, Copy, Debug)]
pub enum CommentsOn {
    /// The challenge's own comments, and with `tasks`, the comments on all of its tasks too.
    Challenge {
        id: ChallengeId,
        tasks: bool,
    },
    Task(TaskId),
}

/// A comment's place in a list, which is ordered by time. Challenge comments come before task
/// comments made at the same moment, since the two tables' ids overlap.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Position {
    pub created_at: OffsetDateTime,
    pub on_task: bool,
    pub id: CommentId,
}

/// Whether the challenge, or the task's challenge, exists and neither it nor its project is
/// deleted.
pub async fn readable(db: impl PgExecutor<'_>, on: CommentsOn) -> Result<bool, sqlx::Error> {
    let (challenge, task) = match on {
        CommentsOn::Challenge { id, .. } => (Some(id.0), None),
        CommentsOn::Task(id) => (None, Some(id.0)),
    };
    sqlx::query_scalar!(
        r#"
        SELECT EXISTS (
            SELECT FROM challenges c
            JOIN projects p ON p.id = c.parent_id
            WHERE c.id = coalesce($1, (SELECT parent_id FROM tasks WHERE id = $2))
              AND NOT coalesce(c.deleted, false) AND NOT coalesce(p.deleted, false)
        ) AS "exists!"
        "#,
        challenge,
        task,
    )
    .fetch_one(db)
    .await
}

/// Returns up to `limit` comments, oldest first, starting after `after`.
pub async fn list(
    db: impl PgExecutor<'_>,
    on: CommentsOn,
    after: Option<Position>,
    limit: u32,
) -> Result<Vec<Comment>, sqlx::Error> {
    let (challenge, tasks_of, task) = match on {
        CommentsOn::Challenge { id, tasks } => (Some(id.0), tasks.then_some(id.0), None),
        CommentsOn::Task(id) => (None, None, Some(id.0)),
    };
    // v2 replaces the text of an erased user's comments with '*COMMENT DELETED*'
    let rows = sqlx::query!(
        r#"
        SELECT
            c.id AS "id!", c.task_id, c.created_at AS "created_at!",
            nullif(c.comment, '*COMMENT DELETED*') AS comment,
            u.id AS "user_id?", u.osm_id AS "osm_id?", u.name AS "user_name?"
        FROM (
            SELECT id, NULL::int AS task_id, created AT TIME ZONE 'UTC' AS created_at, comment,
                osm_id
            FROM challenge_comments
            WHERE challenge_id = $1
            UNION ALL
            SELECT id, task_id, created AT TIME ZONE 'UTC', comment, osm_id
            FROM task_comments
            WHERE challenge_id = $2 OR task_id = $3
        ) c
        LEFT JOIN users u ON u.osm_id = c.osm_id
        WHERE $4::timestamptz IS NULL
           OR (c.created_at, c.task_id IS NOT NULL, c.id) > ($4, $5::bool, $6::int)
        ORDER BY c.created_at, c.task_id IS NOT NULL, c.id
        LIMIT $7
        "#,
        challenge,
        tasks_of,
        task,
        after.map(|a| a.created_at),
        after.map(|a| a.on_task),
        after.map(|a| a.id.0),
        i64::from(limit),
    )
    .fetch_all(db)
    .await?;
    Ok(rows
        .into_iter()
        .map(|r| Comment {
            id: CommentId(r.id),
            task_id: r.task_id.map(TaskId),
            created_at: r.created_at,
            user: match (r.user_id, r.osm_id, r.user_name) {
                (Some(id), Some(osm_id), Some(name)) => Some(UserRef {
                    id: UserId(id),
                    osm_id: OsmUserId(osm_id),
                    name,
                }),
                _ => None,
            },
            comment: r.comment,
        })
        .collect())
}

/// Adds the user's comment to the challenge, and returns it.
pub async fn insert_on_challenge(
    db: impl PgExecutor<'_>,
    challenge: ChallengeId,
    user: UserId,
    comment: &str,
) -> Result<Comment, sqlx::Error> {
    let r = sqlx::query!(
        r#"
        WITH c AS (
            INSERT INTO challenge_comments (osm_id, challenge_id, project_id, comment)
            SELECT u.osm_id, ch.id, ch.parent_id, $3
            FROM users u, challenges ch
            WHERE u.id = $1 AND ch.id = $2
            RETURNING id, created
        )
        SELECT c.id, c.created AT TIME ZONE 'UTC' AS "created_at!", u.osm_id, u.name
        FROM c, users u
        WHERE u.id = $1
        "#,
        user.0,
        challenge.0,
        comment,
    )
    .fetch_one(db)
    .await?;
    Ok(Comment {
        id: CommentId(r.id),
        task_id: None,
        created_at: r.created_at,
        user: Some(UserRef {
            id: user,
            osm_id: OsmUserId(r.osm_id),
            name: r.name,
        }),
        comment: Some(comment.to_owned()),
    })
}
