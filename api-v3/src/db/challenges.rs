use sqlx::PgExecutor;
use time::{OffsetDateTime, PrimitiveDateTime};

use crate::model::{
    Challenge, ChallengeId, CooperativeType, Difficulty, Owner, TaskCounts, UploadTarget, UserId,
    Visibility,
};

struct ChallengeRow {
    id: i32,
    name: String,
    description: Option<String>,
    instruction: Option<String>,
    difficulty: Option<i32>,
    changeset_comment: Option<String>,
    changeset_source: Option<String>,
    info_url: Option<String>,
    public: bool,
    paused: bool,
    archived: bool,
    inactive: bool,
    owner_id: Option<i32>,
    owner_name: Option<String>,
    open: i64,
    closed: i64,
    fixed: i64,
    not_an_issue: i64,
    already_fixed: i64,
    cant_complete: i64,
    west: Option<f64>,
    south: Option<f64>,
    east: Option<f64>,
    north: Option<f64>,
    cooperative_type: i32,
    created: PrimitiveDateTime,
    modified: PrimitiveDateTime,
    last_task_refresh: Option<OffsetDateTime>,
}

impl From<ChallengeRow> for Challenge {
    fn from(r: ChallengeRow) -> Challenge {
        let owner = match (r.owner_id, r.owner_name) {
            (Some(id), Some(name)) => Some(Owner::User {
                id: UserId(id),
                name,
            }),
            _ => None,
        };
        let bbox = match (r.west, r.south, r.east, r.north) {
            (Some(w), Some(s), Some(e), Some(n)) => Some([w, s, e, n]),
            _ => None,
        };
        Challenge {
            id: ChallengeId(r.id),
            name: r.name,
            description: r.description,
            instruction: r.instruction,
            difficulty: match r.difficulty {
                Some(1) => Some(Difficulty::Easy),
                Some(2) => Some(Difficulty::Normal),
                Some(3) => Some(Difficulty::Expert),
                _ => None,
            },
            changeset_comment: r.changeset_comment,
            changeset_source: r.changeset_source,
            info_url: r.info_url,
            visibility: if r.public {
                Visibility::Public
            } else {
                Visibility::Unlisted
            },
            paused: r.paused,
            archived: r.archived,
            stale: r.inactive && !r.archived,
            owner,
            counts: TaskCounts {
                open: r.open,
                closed: r.closed,
                fixed: r.fixed,
                not_an_issue: r.not_an_issue,
                already_fixed: r.already_fixed,
                cant_complete: r.cant_complete,
            },
            bbox,
            cooperative: match r.cooperative_type {
                1 => Some(CooperativeType::TagFix),
                2 => Some(CooperativeType::ChangeFile),
                _ => None,
            },
            created_at: r.created.assume_utc(),
            modified_at: r.modified.assume_utc(),
            tasks_refreshed_at: r.last_task_refresh,
        }
    }
}

/// Fetch a challenge by id. Returns None if it does not exist or if it or its project was deleted.
pub async fn get(
    db: impl PgExecutor<'_>,
    id: ChallengeId,
) -> Result<Option<Challenge>, sqlx::Error> {
    // Notes:
    // - counts come from v2's completion_metrics
    // - Status 7 (answered) and 8 (validated) count as fixed, like they do in the events table
    // - a challenge is inactive if it has not been mapped or had tasks rebuilt in 6 months
    //   (we sort events by xid which is indexed, and close enough to chronological)
    let row = sqlx::query_as!(
        ChallengeRow,
        r#"
        SELECT
            c.id, c.name,
            nullif(c.description, '') AS description,
            nullif(c.instruction, '') AS instruction,
            c.difficulty,
            nullif(c.checkin_comment, '') AS changeset_comment,
            nullif(c.checkin_source, '') AS changeset_source,
            nullif(c.info_link, '') AS info_url,
            coalesce(c.enabled, false) AND coalesce(p.enabled, false) AS "public!",
            c.paused,
            coalesce(c.is_archived, false) AND c.system_archived_at IS NULL AS "archived!",
            greatest(
                c.last_task_refresh,
                c.created AT TIME ZONE 'UTC',
                (
                    SELECT e.at FROM events e
                    WHERE e.challenge_id = c.id AND e.type IN ('resolved', 'skipped', 'commented')
                    ORDER BY e.xid DESC, e.id DESC
                    LIMIT 1
                )
            ) < now() - interval '6 months' AS "inactive!",
            u.id AS "owner_id?",
            u.name AS "owner_name?",
            coalesce((m ->> 'available')::bigint, 0) + coalesce((m ->> 'skipped')::bigint, 0)
                AS "open!",
            coalesce((m ->> 'deleted')::bigint, 0) + coalesce((m ->> 'disabled')::bigint, 0)
                AS "closed!",
            coalesce((m ->> 'fixed')::bigint, 0) + coalesce((m ->> 'answered')::bigint, 0)
                + coalesce((m ->> 'validated')::bigint, 0) AS "fixed!",
            coalesce((m ->> 'falsePositive')::bigint, 0) AS "not_an_issue!",
            coalesce((m ->> 'alreadyFixed')::bigint, 0) AS "already_fixed!",
            coalesce((m ->> 'tooHard')::bigint, 0) AS "cant_complete!",
            ST_XMin(c.bounding) AS west,
            ST_YMin(c.bounding) AS south,
            ST_XMax(c.bounding) AS east,
            ST_YMax(c.bounding) AS north,
            coalesce(c.cooperative_type, 0) AS "cooperative_type!",
            c.created AS "created!",
            c.modified AS "modified!",
            c.last_task_refresh
        FROM challenges c
        JOIN projects p ON p.id = c.parent_id
        LEFT JOIN users u ON u.osm_id = p.owner_id
        CROSS JOIN LATERAL (SELECT c.completion_metrics AS m) metrics
        WHERE c.id = $1 AND NOT coalesce(c.deleted, false) AND NOT coalesce(p.deleted, false)
        "#,
        id.0,
    )
    .fetch_optional(db)
    .await?;
    Ok(row.map(Challenge::from))
}

/// We use a two-key advisory lock to serialize overlapping uploads to any
/// single challege. The key is (UPLOAD_LOCK, challenge_id).
const UPLOAD_LOCK: i32 = 1;

/// Acquires the challenge's upload lock. If the lock is already held, this will wait
/// for up to the connection's `lock_timeout` setting before returning an error. The
/// lock is automatically released at the end of the current transaction.
pub async fn lock_upload(db: impl PgExecutor<'_>, id: ChallengeId) -> Result<(), sqlx::Error> {
    sqlx::query!("SELECT pg_advisory_xact_lock($1, $2)", UPLOAD_LOCK, id.0)
        .execute(db)
        .await?;
    Ok(())
}

/// Fetches the info that the upload endpoint needs to know about a challenge before
/// it can prepare to update its tasks. Returns None if the challenge does not exist,
/// or if it or its project are marked as deleted.
pub async fn upload_target(
    db: impl PgExecutor<'_>,
    id: ChallengeId,
) -> Result<Option<UploadTarget>, sqlx::Error> {
    let row = sqlx::query!(
        r#"
        SELECT coalesce(c.default_priority, 0) AS "default_priority!",
               coalesce(c.cooperative_type, 0) AS "cooperative_type!",
               EXISTS (SELECT FROM tasks t WHERE t.parent_id = c.id) AS "has_tasks!"
        FROM challenges c
        JOIN projects p ON p.id = c.parent_id
        WHERE c.id = $1 AND NOT coalesce(c.deleted, false) AND NOT coalesce(p.deleted, false)
        "#,
        id.0
    )
    .fetch_optional(db)
    .await?;
    Ok(row.map(|r| UploadTarget {
        default_priority: r.default_priority,
        cooperative_type: match r.cooperative_type {
            1 => Some(CooperativeType::TagFix),
            2 => Some(CooperativeType::ChangeFile),
            _ => None,
        },
        has_tasks: r.has_tasks,
    }))
}

/// Completes a challenge task upload (updating its mtime, bbox, status, etc)
/// and returns a count of how many tasks are now open in the challenge.
/// `cooperative` is the type of the upload's cooperative work, if it had any.
pub async fn finish_upload(
    db: impl PgExecutor<'_>,
    id: ChallengeId,
    cooperative: Option<CooperativeType>,
) -> Result<u64, sqlx::Error> {
    let cooperative_type = match cooperative {
        None => 0,
        Some(CooperativeType::TagFix) => 1,
        Some(CooperativeType::ChangeFile) => 2,
    };
    let open = sqlx::query_scalar!(
        r#"
        WITH open AS (
            SELECT count(*) AS n FROM tasks WHERE parent_id = $1 AND status IN (0, 3)
        )
        UPDATE challenges c SET
            last_task_refresh = now(),
            data_origin_date = now(),
            -- the tasks now come from uploads, not from v2 fetching this URL
            remote_geo_json = NULL,
            cooperative_type = $2,
            -- this matches v2's logic in ChallengeDAL.updateBoundingBox
            bounding = coalesce(
                (
                    SELECT ST_Envelope(
                        ST_Buffer((ST_SetSRID(ST_Extent(location), 4326))::geography, 2)::geometry
                    )
                    FROM tasks
                    WHERE parent_id = $1 AND location IS NOT NULL
                ),
                c.bounding
            ),
            --- 3 is "ready", 5 is "finished"
            status = CASE WHEN open.n > 0 THEN 3 ELSE 5 END,
            status_message = NULL
        FROM open
        WHERE c.id = $1
        RETURNING open.n AS "open!"
        "#,
        id.0,
        cooperative_type,
    )
    .fetch_one(db)
    .await?;
    Ok(open as u64)
}
