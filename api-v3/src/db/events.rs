use sqlx::PgExecutor;

use crate::model::{
    ChallengeId, Event, EventDetails, EventType, OsmUserId, Resolution, TaskId, UploadCounts,
    UserId, UserRef, Visibility,
};

/// Records a `tasks_uploaded` event for an upload to the challenge, with its counts.
pub async fn tasks_uploaded(
    db: impl PgExecutor<'_>,
    challenge: ChallengeId,
    user: UserId,
    counts: &UploadCounts,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        r#"
        INSERT INTO events (challenge_id, user_id, type, data)
        VALUES ($1, $2, 'tasks_uploaded', jsonb_build_object(
            'created', $3::bigint, 'updated', $4::bigint, 'unchanged', $5::bigint,
            'reopened', $6::bigint, 'closed', $7::bigint, 'open_tasks', $8::bigint
        ))
        "#,
        challenge.0,
        user.0,
        counts.created as i64,
        counts.updated as i64,
        counts.unchanged as i64,
        counts.reopened as i64,
        counts.closed as i64,
        counts.open_tasks as i64,
    )
    .execute(db)
    .await?;
    Ok(())
}

/// Records a `challenge_created` event, with the challenge's name.
pub async fn challenge_created(
    db: impl PgExecutor<'_>,
    challenge: ChallengeId,
    user: UserId,
    name: &str,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        r#"
        INSERT INTO events (challenge_id, user_id, type, data)
        VALUES ($1, $2, 'challenge_created', jsonb_build_object('name', $3::text))
        "#,
        challenge.0,
        user.0,
        name,
    )
    .execute(db)
    .await?;
    Ok(())
}

/// Records a `settings_changed` event, naming the fields that changed.
pub async fn settings_changed(
    db: impl PgExecutor<'_>,
    challenge: ChallengeId,
    user: UserId,
    fields: &[&str],
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        r#"
        INSERT INTO events (challenge_id, user_id, type, data)
        VALUES ($1, $2, 'settings_changed', jsonb_build_object('fields', $3::text[]))
        "#,
        challenge.0,
        user.0,
        fields as &[&str],
    )
    .execute(db)
    .await?;
    Ok(())
}

/// Records a `visibility_changed` event, with the new visibility.
pub async fn visibility_changed(
    db: impl PgExecutor<'_>,
    challenge: ChallengeId,
    user: UserId,
    visibility: Visibility,
) -> Result<(), sqlx::Error> {
    let visibility = match visibility {
        Visibility::Public => "public",
        Visibility::Unlisted => "unlisted",
    };
    sqlx::query!(
        r#"
        INSERT INTO events (challenge_id, user_id, type, data)
        VALUES ($1, $2, 'visibility_changed', jsonb_build_object('visibility', $3::text))
        "#,
        challenge.0,
        user.0,
        visibility,
    )
    .execute(db)
    .await?;
    Ok(())
}

/// Records a challenge event that carries no data, such as `paused` or `archived`.
pub async fn challenge_event(
    db: impl PgExecutor<'_>,
    challenge: ChallengeId,
    user: UserId,
    kind: EventType,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "INSERT INTO events (challenge_id, user_id, type) VALUES ($1, $2, $3)",
        challenge.0,
        user.0,
        kind.as_str(),
    )
    .execute(db)
    .await?;
    Ok(())
}

/// Which events `list` returns. Empty lists and None mean no filter.
pub struct EventFilter {
    pub challenges: Vec<ChallengeId>,
    pub task: Option<TaskId>,
    pub user: Option<UserId>,
    pub types: Vec<EventType>,
    /// Only events on challenges this user has been granted a role on.
    pub roles_of: Option<UserId>,
}

#[derive(Debug, thiserror::Error)]
pub enum WatermarkError {
    #[error(transparent)]
    Db(#[from] sqlx::Error),
    /// An event has an xid this cluster hasn't assigned yet. That happens when the database is
    /// restored from a dump (or copied by logical replication) into a cluster whose xid counter
    /// is behind the old one. New events would sort before every cursor already handed out.
    /// The fix is to push the cluster's next xid past the newest event's (`pg_resetwal -x`).
    #[error(
        "event xid {newest} is past the cluster's next xid {next}: was the database restored \
         into a new cluster?"
    )]
    XidsBehind { newest: i64, next: i64 },
}

/// Look up the feed's watermark. Every transaction with an xid below it has finished,
/// so no event below it can still appear. Pass it to `list`.
pub async fn watermark(db: impl PgExecutor<'_>) -> Result<i64, WatermarkError> {
    let r = sqlx::query!(
        r#"
        SELECT
            pg_snapshot_xmin(s)::text::bigint AS "xmin!",
            pg_snapshot_xmax(s)::text::bigint AS "xmax!",
            (SELECT xid::text::bigint FROM events ORDER BY xid DESC, id DESC LIMIT 1) AS newest
        FROM pg_current_snapshot() s
        "#
    )
    .fetch_one(db)
    .await?;
    match r.newest {
        Some(newest) if newest >= r.xmax => Err(WatermarkError::XidsBehind {
            newest,
            next: r.xmax,
        }),
        _ => Ok(r.xmin),
    }
}

/// Lists the events that match `filter`, at most `limit` of them, in `(xid, id)` order after
/// the position `after`, and only those with an xid below `watermark`.
///
/// Callers should read the watermark first, in a separate statement. Every transaction
/// below it has finished by then, so this statement sees all of their events, and an
/// event that commits later can never sort before a cursor that a client has already seen.
pub async fn list(
    db: impl PgExecutor<'_>,
    filter: &EventFilter,
    after: Option<(i64, i64)>,
    watermark: i64,
    limit: u32,
) -> Result<Vec<Event>, sqlx::Error> {
    let challenges: Vec<i32> = filter.challenges.iter().map(|c| c.0).collect();
    let types: Vec<&str> = filter.types.iter().map(|t| t.as_str()).collect();
    let rows = sqlx::query!(
        r#"
        SELECT
            e.id, e.xid::text::bigint AS "xid!", e.at, e.type, e.challenge_id, e.task_id,
            e.resolution, e.started_at,
            u.id AS "user_id?", u.osm_id AS "osm_id?", u.name AS "user_name?",
            CASE WHEN e.type = 'commented'
                THEN nullif(coalesce(tc.comment, cc.comment), '*COMMENT DELETED*')
            END AS comment,
            (e.data ->> 'created')::bigint AS created,
            (e.data ->> 'updated')::bigint AS updated,
            (e.data ->> 'unchanged')::bigint AS unchanged,
            (e.data ->> 'reopened')::bigint AS reopened,
            (e.data ->> 'closed')::bigint AS closed,
            (e.data ->> 'open_tasks')::bigint AS open_tasks,
            e.data ->> 'name' AS name,
            CASE WHEN e.data ? 'fields'
                THEN ARRAY(SELECT jsonb_array_elements_text(e.data -> 'fields'))
            END AS fields,
            e.data ->> 'visibility' AS visibility
        FROM events e
        LEFT JOIN users u ON u.id = e.user_id
        LEFT JOIN task_comments tc ON e.task_id IS NOT NULL AND tc.id = e.comment_id
        LEFT JOIN challenge_comments cc ON e.task_id IS NULL AND cc.id = e.comment_id
        WHERE e.xid < $1::bigint::text::xid8
          AND ($2::bigint IS NULL OR (e.xid, e.id) > ($2::bigint::text::xid8, $3))
          AND (cardinality($4::int[]) = 0 OR e.challenge_id = ANY($4))
          AND ($5::int IS NULL OR e.task_id = $5)
          AND ($6::int IS NULL OR e.user_id = $6)
          AND (cardinality($7::text[]) = 0 OR e.type = ANY($7))
          AND ($8::int IS NULL OR e.challenge_id IN (SELECT challenge_id FROM challenge_roles($8)))
        ORDER BY e.xid, e.id
        LIMIT $9
        "#,
        watermark,
        after.map(|(xid, _)| xid),
        after.map(|(_, id)| id),
        &challenges,
        filter.task.map(|t| t.0),
        filter.user.map(|u| u.0),
        &types as &[&str],
        filter.roles_of.map(|u| u.0),
        i64::from(limit),
    )
    .fetch_all(db)
    .await?;
    Ok(rows
        .into_iter()
        .map(|r| {
            let user = match (r.user_id, r.osm_id, r.user_name) {
                (Some(id), Some(osm_id), Some(name)) => Some(UserRef {
                    id: UserId(id),
                    osm_id: OsmUserId(osm_id),
                    name,
                }),
                _ => None,
            };
            // the events table's CHECK constraints guarantee it will parse
            let details = match EventType::parse(&r.r#type).expect("valid event type") {
                EventType::Resolved => EventDetails::Resolved {
                    resolution: r
                        .resolution
                        .as_deref()
                        .and_then(Resolution::parse)
                        .expect("valid resolution"),
                    started_at: r.started_at,
                },
                EventType::Skipped => EventDetails::Skipped {
                    started_at: r.started_at,
                },
                EventType::Commented => EventDetails::Commented { comment: r.comment },
                EventType::Reopened => EventDetails::Reopened,
                EventType::Closed => EventDetails::Closed,
                EventType::TasksUploaded => {
                    let count = |n: Option<i64>| n.expect("upload count") as u64;
                    EventDetails::TasksUploaded(UploadCounts {
                        created: count(r.created),
                        updated: count(r.updated),
                        unchanged: count(r.unchanged),
                        reopened: count(r.reopened),
                        closed: count(r.closed),
                        open_tasks: count(r.open_tasks),
                    })
                }
                EventType::ChallengeCreated => EventDetails::ChallengeCreated {
                    name: r.name.expect("challenge name"),
                },
                EventType::SettingsChanged => EventDetails::SettingsChanged {
                    fields: r.fields.expect("changed fields"),
                },
                EventType::VisibilityChanged => EventDetails::VisibilityChanged {
                    visibility: match r.visibility.as_deref() {
                        Some("public") => Visibility::Public,
                        Some("unlisted") => Visibility::Unlisted,
                        v => panic!("invalid visibility {v:?}"),
                    },
                },
                EventType::Paused => EventDetails::Paused,
                EventType::Resumed => EventDetails::Resumed,
                EventType::Archived => EventDetails::Archived,
            };
            Event {
                id: r.id,
                xid: r.xid,
                at: r.at,
                challenge_id: ChallengeId(r.challenge_id),
                task_id: r.task_id.map(TaskId),
                user,
                details,
            }
        })
        .collect())
}
