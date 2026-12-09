use std::collections::BTreeMap;

use sqlx::types::Json;
use sqlx::{PgConnection, PgExecutor};
use time::{OffsetDateTime, PrimitiveDateTime};

use crate::model::{
    Challenge, ChallengeId, ChallengeSettings, ChallengeState, CooperativeType, Difficulty,
    Lifecycle, OsmUserId, Owner, Role, TaskCounts, TaskId, UploadTarget, UserId, UserRef,
    Visibility,
};

struct ChallengeRow {
    id: i32,
    name: String,
    description: String,
    instruction: String,
    difficulty: i32,
    changeset_comment: String,
    changeset_source: Option<String>,
    info_url: Option<String>,
    imagery: Option<String>,
    metadata: Json<BTreeMap<String, String>>,
    public: bool,
    paused: bool,
    archived: bool,
    owner_id: i32,
    owner_osm_id: i32,
    owner_name: String,
    open: i64,
    closed: i64,
    fixed: i64,
    not_an_issue: i64,
    already_fixed: i64,
    cant_complete: i64,
    prioritized: bool,
    west: Option<f64>,
    south: Option<f64>,
    east: Option<f64>,
    north: Option<f64>,
    cooperative_type: i32,
    created: PrimitiveDateTime,
    modified: PrimitiveDateTime,
    last_task_refresh: Option<OffsetDateTime>,
    last_activity_at: Option<OffsetDateTime>,
}

impl From<ChallengeRow> for Challenge {
    fn from(r: ChallengeRow) -> Challenge {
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
                1 => Difficulty::Easy,
                2 => Difficulty::Normal,
                3 => Difficulty::Expert,
                d => panic!("challenge {} has difficulty {d}", r.id),
            },
            changeset_comment: r.changeset_comment,
            changeset_source: r.changeset_source,
            info_url: r.info_url,
            imagery: r.imagery,
            metadata: r.metadata.0,
            visibility: if r.public {
                Visibility::Public
            } else {
                Visibility::Unlisted
            },
            paused: r.paused,
            archived: r.archived,
            owner: Owner::User(UserRef {
                id: UserId(r.owner_id),
                osm_id: OsmUserId(r.owner_osm_id),
                name: r.owner_name,
            }),
            counts: TaskCounts {
                open: r.open,
                closed: r.closed,
                fixed: r.fixed,
                not_an_issue: r.not_an_issue,
                already_fixed: r.already_fixed,
                cant_complete: r.cant_complete,
            },
            prioritized: r.prioritized,
            bbox,
            cooperative: match r.cooperative_type {
                1 => Some(CooperativeType::TagFix),
                2 => Some(CooperativeType::ChangeFile),
                _ => None,
            },
            created_at: r.created.assume_utc(),
            modified_at: r.modified.assume_utc(),
            tasks_refreshed_at: r.last_task_refresh,
            last_activity_at: r.last_activity_at,
        }
    }
}

/// Fetch a challenge by id. Returns None if it does not exist or if it or its project was deleted.
pub async fn get(
    db: impl PgExecutor<'_>,
    id: ChallengeId,
) -> Result<Option<Challenge>, sqlx::Error> {
    Ok(by_ids(db, &[id]).await?.pop())
}

/// Fetch the challenges with these ids, in no particular order. Leaves out ids that don't exist,
/// and challenges that were deleted or are in a deleted project.
pub async fn by_ids(
    db: impl PgExecutor<'_>,
    ids: &[ChallengeId],
) -> Result<Vec<Challenge>, sqlx::Error> {
    let ids: Vec<i32> = ids.iter().map(|id| id.0).collect();
    // Notes:
    // - counts come from v2's completion_metrics
    // - Status 7 (answered) and 8 (validated) count as fixed, like they do in the events table
    // - last activity is the newest mapper event by xid, which is indexed and close enough to
    //   chronological
    let rows = sqlx::query_as!(
        ChallengeRow,
        r#"
        SELECT
            c.id, c.name,
            coalesce(c.description, '') AS "description!",
            coalesce(c.instruction, '') AS "instruction!",
            c.difficulty AS "difficulty!",
            coalesce(c.checkin_comment, '') AS "changeset_comment!",
            nullif(c.checkin_source, '') AS changeset_source,
            nullif(c.info_link, '') AS info_url,
            c.imagery,
            c.metadata AS "metadata: Json<BTreeMap<String, String>>",
            coalesce(c.enabled, false) AS "public!",
            c.paused,
            coalesce(c.is_archived, false) AND c.system_archived_at IS NULL AS "archived!",
            u.id AS owner_id,
            u.osm_id AS owner_osm_id,
            u.name AS owner_name,
            coalesce((m ->> 'available')::bigint, 0) + coalesce((m ->> 'skipped')::bigint, 0)
                AS "open!",
            coalesce((m ->> 'deleted')::bigint, 0) + coalesce((m ->> 'disabled')::bigint, 0)
                AS "closed!",
            coalesce((m ->> 'fixed')::bigint, 0) + coalesce((m ->> 'answered')::bigint, 0)
                + coalesce((m ->> 'validated')::bigint, 0) AS "fixed!",
            coalesce((m ->> 'falsePositive')::bigint, 0) AS "not_an_issue!",
            coalesce((m ->> 'alreadyFixed')::bigint, 0) AS "already_fixed!",
            coalesce((m ->> 'tooHard')::bigint, 0) AS "cant_complete!",
            c.prioritized,
            ST_XMin(c.bounding) AS west,
            ST_YMin(c.bounding) AS south,
            ST_XMax(c.bounding) AS east,
            ST_YMax(c.bounding) AS north,
            coalesce(c.cooperative_type, 0) AS "cooperative_type!",
            c.created AS "created!",
            c.modified AS "modified!",
            c.last_task_refresh,
            (
                SELECT e.at FROM events e
                WHERE e.challenge_id = c.id AND e.type IN ('resolved', 'skipped', 'commented')
                ORDER BY e.xid DESC, e.id DESC
                LIMIT 1
            ) AS last_activity_at
        FROM challenges c
        JOIN projects p ON p.id = c.parent_id
        -- projects.owner_id is NOT NULL with a foreign key, and a deleted owner becomes the
        -- placeholder user -999
        JOIN users u ON u.osm_id = p.owner_id
        CROSS JOIN LATERAL (SELECT c.completion_metrics AS m) metrics
        WHERE c.id = ANY($1) AND NOT coalesce(c.deleted, false) AND NOT coalesce(p.deleted, false)
        "#,
        &ids,
    )
    .fetch_all(db)
    .await?;
    Ok(rows.into_iter().map(Challenge::from).collect())
}

/// Creates an unlisted challenge owned by the user, in their home project. Returns None if the
/// user has no home project (`Home_<osm id>`, which v2 creates when they log in).
pub async fn create(
    db: impl PgExecutor<'_>,
    user: UserId,
    settings: &ChallengeSettings,
) -> Result<Option<ChallengeId>, sqlx::Error> {
    // the join on lower(name) uses idx_projects_name. Checking the owner too means a project
    // someone else named Home_<id> can't receive the challenge.
    let id = sqlx::query_scalar!(
        r#"
        INSERT INTO challenges (
            name, parent_id, owner_id, enabled, description, instruction, difficulty,
            checkin_comment, checkin_source, info_link, imagery, metadata
        )
        SELECT $2, p.id, u.osm_id, false, $3, $4, $5, $6, $7, $8, $9, $10
        FROM users u
        JOIN projects p ON lower(p.name) = lower('Home_' || u.osm_id) AND p.owner_id = u.osm_id
        WHERE u.id = $1 AND NOT coalesce(p.deleted, false)
        RETURNING id
        "#,
        user.0,
        settings.name,
        settings.description,
        settings.instruction,
        difficulty_code(settings.difficulty),
        settings.changeset_comment,
        settings.changeset_source,
        settings.info_url,
        settings.imagery,
        Json(&settings.metadata) as _,
    )
    .fetch_optional(db)
    .await?;
    Ok(id.map(ChallengeId))
}

/// Locks the challenge's row until the end of the transaction, and returns its settings and
/// lifecycle. Returns None if it doesn't exist, or if it or its project was deleted.
pub async fn for_update(
    db: impl PgExecutor<'_>,
    id: ChallengeId,
) -> Result<Option<ChallengeState>, sqlx::Error> {
    let row = sqlx::query!(
        r#"
        SELECT
            c.name,
            coalesce(c.description, '') AS "description!",
            coalesce(c.instruction, '') AS "instruction!",
            c.difficulty AS "difficulty!",
            coalesce(c.checkin_comment, '') AS "changeset_comment!",
            nullif(c.checkin_source, '') AS changeset_source,
            nullif(c.info_link, '') AS info_url,
            c.imagery,
            c.metadata AS "metadata: Json<BTreeMap<String, String>>",
            coalesce(c.enabled, false) AS "public!",
            c.paused,
            coalesce(c.is_archived, false) AND c.system_archived_at IS NULL AS "archived!"
        FROM challenges c
        JOIN projects p ON p.id = c.parent_id
        WHERE c.id = $1 AND NOT coalesce(c.deleted, false) AND NOT coalesce(p.deleted, false)
        FOR UPDATE OF c
        "#,
        id.0
    )
    .fetch_optional(db)
    .await?;
    Ok(row.map(|r| ChallengeState {
        settings: ChallengeSettings {
            name: r.name,
            description: r.description,
            instruction: r.instruction,
            difficulty: difficulty(r.difficulty),
            changeset_comment: r.changeset_comment,
            changeset_source: r.changeset_source,
            info_url: r.info_url,
            imagery: r.imagery,
            metadata: r.metadata.0,
        },
        lifecycle: Lifecycle {
            visibility: if r.public {
                Visibility::Public
            } else {
                Visibility::Unlisted
            },
            paused: r.paused,
            archived: r.archived,
        },
    }))
}

/// Writes all of the challenge's settings.
pub async fn update_settings(
    db: impl PgExecutor<'_>,
    id: ChallengeId,
    settings: &ChallengeSettings,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        r#"
        UPDATE challenges SET
            name = $2, description = $3, instruction = $4, difficulty = $5,
            checkin_comment = $6, checkin_source = $7, info_link = $8, imagery = $9,
            metadata = $10
        WHERE id = $1
        "#,
        id.0,
        settings.name,
        settings.description,
        settings.instruction,
        difficulty_code(settings.difficulty),
        settings.changeset_comment,
        settings.changeset_source,
        settings.info_url,
        settings.imagery,
        Json(&settings.metadata) as _,
    )
    .execute(db)
    .await?;
    Ok(())
}

pub async fn set_visibility(
    db: impl PgExecutor<'_>,
    id: ChallengeId,
    visibility: Visibility,
) -> Result<(), sqlx::Error> {
    let enabled = visibility == Visibility::Public;
    sqlx::query!(
        "UPDATE challenges SET enabled = $2 WHERE id = $1",
        id.0,
        enabled
    )
    .execute(db)
    .await?;
    Ok(())
}

pub async fn set_paused(
    db: impl PgExecutor<'_>,
    id: ChallengeId,
    paused: bool,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "UPDATE challenges SET paused = $2 WHERE id = $1",
        id.0,
        paused
    )
    .execute(db)
    .await?;
    Ok(())
}

/// Archives the challenge. Clearing `system_archived_at` marks it as archived by its owner
/// rather than by v2's stale job.
pub async fn archive(db: impl PgExecutor<'_>, id: ChallengeId) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "UPDATE challenges SET is_archived = true, system_archived_at = NULL WHERE id = $1",
        id.0
    )
    .execute(db)
    .await?;
    Ok(())
}

/// Whether anyone has resolved, skipped or commented on the challenge's tasks, or commented on
/// the challenge. This is the activity that `last_activity_at` comes from.
pub async fn worked(db: impl PgExecutor<'_>, id: ChallengeId) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar!(
        r#"
        SELECT EXISTS (
            SELECT FROM events
            WHERE challenge_id = $1 AND type IN ('resolved', 'skipped', 'commented')
        ) AS "worked!"
        "#,
        id.0
    )
    .fetch_one(db)
    .await
}

/// Deletes the challenge. Its tasks, comments, etc are deleted too (automatically via FK cascade).
/// Its events, grants and locks on its tasks have no FKs, so they're deleted explicitly.
pub async fn delete(conn: &mut PgConnection, id: ChallengeId) -> Result<(), sqlx::Error> {
    sqlx::query!("DELETE FROM events WHERE challenge_id = $1", id.0)
        .execute(&mut *conn)
        .await?;
    sqlx::query!(
        "DELETE FROM grants WHERE object_type = 1 AND object_id = $1",
        id.0
    )
    .execute(&mut *conn)
    .await?;
    sqlx::query!(
        "DELETE FROM locked \
         WHERE item_type = 2 AND item_id IN (SELECT id FROM tasks WHERE parent_id = $1)",
        id.0
    )
    .execute(&mut *conn)
    .await?;
    sqlx::query!(
        "DELETE FROM challenges_hidden_by_project WHERE challenge_id = $1",
        id.0
    )
    .execute(&mut *conn)
    .await?;
    sqlx::query!("DELETE FROM challenges WHERE id = $1", id.0)
        .execute(&mut *conn)
        .await?;
    Ok(())
}

fn difficulty(code: i32) -> Difficulty {
    match code {
        1 => Difficulty::Easy,
        2 => Difficulty::Normal,
        3 => Difficulty::Expert,
        d => panic!("invalid challenge difficulty {d}"),
    }
}

fn difficulty_code(d: Difficulty) -> i32 {
    match d {
        Difficulty::Easy => 1,
        Difficulty::Normal => 2,
        Difficulty::Expert => 3,
    }
}

/// The challenge the task is in, if the task exists or has events. v2 deleted tasks when it
/// rebuilt challenges, but their events are kept.
pub async fn of_task(
    db: impl PgExecutor<'_>,
    task: TaskId,
) -> Result<Option<ChallengeId>, sqlx::Error> {
    let id = sqlx::query_scalar!(
        r#"
        SELECT coalesce(
            (SELECT parent_id FROM tasks WHERE id = $1),
            (SELECT challenge_id FROM events WHERE task_id = $1 LIMIT 1)
        )
        "#,
        task.0
    )
    .fetch_one(db)
    .await?;
    Ok(id.map(ChallengeId))
}

/// Which challenges `list` returns.
pub struct ChallengeFilter {
    /// The user whose unlisted challenges are included, or None for only public challenges.
    pub user: Option<UserId>,
    /// Only challenges the user has been granted at least this role on.
    pub role: Option<Role>,
    pub visibility: Option<Visibility>,
    pub archived: Option<bool>,
    /// A text search query. Only challenges whose name matches every word are returned.
    pub search: Option<String>,
}

/// A challenge's place in a list. Without a search, only `id` differs between challenges.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Position {
    /// The name is the search query, ignoring case.
    pub exact: bool,
    /// The name contains every word of the search, rather than close matches to some.
    pub all_words: bool,
    /// The mean trigram similarity of the search's words to the name.
    pub score: f32,
    pub id: ChallengeId,
}

/// Returns up to `limit` challenges that match `filter`, starting after `after`. They're in v2's
/// search order: exact matches, then names with every word, then by score, then newest (highest
/// id) first.
pub async fn list(
    db: impl PgExecutor<'_>,
    filter: &ChallengeFilter,
    after: Option<Position>,
    limit: u32,
) -> Result<Vec<Position>, sqlx::Error> {
    let search = filter
        .search
        .as_deref()
        .map(Search::new)
        .unwrap_or_default();
    // Notes:
    // - only the anchor ($9, $10) can use the trigram index, so it picks the candidates and the
    //   per-word checks filter them. Any match has to match the anchor too, so nothing is missed.
    // - every page ranks and sorts all matching challenges, since the ranking columns are computed
    let rows = sqlx::query!(
        r#"
        SELECT id AS "id!", exact AS "exact!", all_words AS "all_words!", score AS "score!"
        FROM (
            SELECT
                c.id,
                $5::text IS NOT NULL AND lower(c.name) = lower($5) AS exact,
                $5::text IS NULL
                    OR (SELECT coalesce(bool_and(c.name ILIKE p), true) FROM unnest($8::text[]) p)
                    AS all_words,
                CASE WHEN $5::text IS NULL THEN 0 ELSE coalesce(
                    (SELECT avg(word_similarity(w, c.name)) FROM unnest($6::text[]) w), 0
                ) END::real AS score
            FROM challenges c
            JOIN projects p ON p.id = c.parent_id
            LEFT JOIN challenge_roles($1) r ON r.challenge_id = c.id
            CROSS JOIN LATERAL (
                SELECT coalesce(c.enabled, false) AS public
            ) v
            WHERE NOT coalesce(c.deleted, false) AND NOT coalesce(p.deleted, false)
              AND (v.public OR r.role IS NOT NULL)
              AND ($2::int IS NULL OR r.role <= $2)
              AND ($3::bool IS NULL OR v.public = $3)
              AND ($4::bool IS NULL
                   OR (coalesce(c.is_archived, false) AND c.system_archived_at IS NULL) = $4)
              AND ($9::text IS NULL OR c.name ILIKE $10 OR $9 <% c.name)
              AND (SELECT coalesce(bool_and(c.name ILIKE p OR w <% c.name), true)
                   FROM unnest($7::text[], $8::text[]) AS f(w, p))
              AND (SELECT coalesce(bool_and(c.name ILIKE p), true) FROM unnest($11::text[]) p)
              AND (SELECT coalesce(bool_and(c.name ~* re), true) FROM unnest($12::text[]) re)
        ) matches
        WHERE $13::bool IS NULL
           OR (NOT exact, NOT all_words, -score, -id) > (NOT $13, NOT $14, -$15::real, -$16::int)
        ORDER BY exact DESC, all_words DESC, score DESC, id DESC
        LIMIT $17
        "#,
        filter.user.map(|u| u.0),
        filter.role.map(rank),
        filter.visibility.map(|v| v == Visibility::Public),
        filter.archived,
        filter.search.as_deref(),
        &search.words,
        &search.fuzzy,
        &search.fuzzy_patterns,
        search.anchor.as_ref().map(|(word, _)| word.as_str()),
        search.anchor.as_ref().map(|(_, pattern)| pattern.as_str()),
        &search.exact_patterns,
        &search.prefixes,
        after.map(|a| a.exact),
        after.map(|a| a.all_words),
        after.map(|a| a.score),
        after.map(|a| a.id.0),
        i64::from(limit),
    )
    .fetch_all(db)
    .await?;
    Ok(rows
        .into_iter()
        .map(|r| Position {
            exact: r.exact,
            all_words: r.all_words,
            score: r.score,
            id: ChallengeId(r.id),
        })
        .collect())
}

/// A text search query, split into words. A challenge matches if its name
/// matches every word, in any order, ignoring case.
#[derive(Debug, Default, PartialEq)]
struct Search {
    /// Every word, for scoring.
    words: Vec<String>,
    /// Words that match if they appear in the name or are a close trigram match to part of it.
    fuzzy: Vec<String>,
    /// ILIKE patterns for `fuzzy`, in the same order.
    fuzzy_patterns: Vec<String>,
    /// The longest fuzzy word and its pattern, which the trigram index looks up.
    anchor: Option<(String, String)>,
    /// ILIKE patterns for one- and two-letter words in scripts written without spaces, which
    /// have to appear in the name.
    exact_patterns: Vec<String>,
    /// Regexes for other one- and two-letter words, which have to start a word in the name.
    prefixes: Vec<String>,
}

impl Search {
    /// At most this many words count, since each adds work to the query.
    const MAX_WORDS: usize = 10;

    fn new(query: &str) -> Search {
        let mut search = Search::default();
        for word in query.split_whitespace().take(Search::MAX_WORDS) {
            search.words.push(word.to_owned());
            let short = word.chars().count() <= 2;
            if short && word.chars().any(unspaced) {
                search.exact_patterns.push(like_pattern(word));
            } else if short {
                let escaped: String = word
                    .chars()
                    .flat_map(|c| [(c.is_ascii_punctuation()).then_some('\\'), Some(c)])
                    .flatten()
                    .collect();
                search.prefixes.push(format!("\\m{escaped}"));
            } else {
                search.fuzzy.push(word.to_owned());
                search.fuzzy_patterns.push(like_pattern(word));
            }
        }
        search.anchor = search
            .fuzzy
            .iter()
            .zip(&search.fuzzy_patterns)
            .max_by_key(|(word, _)| word.chars().count())
            .map(|(word, pattern)| (word.clone(), pattern.clone()));
        search
    }
}

/// An ILIKE pattern that matches names containing `word`.
fn like_pattern(word: &str) -> String {
    let escaped = word
        .replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_");
    format!("%{escaped}%")
}

/// Whether `c` is in a script written without spaces between words
/// (so we shouldn't try to word-split the search query at spaces)
fn unspaced(c: char) -> bool {
    matches!(c as u32,
        0x0E00..=0x0EFF // Thai, Lao
        | 0x1000..=0x109F // Myanmar
        | 0x1100..=0x11FF // Hangul jamo
        | 0x1780..=0x17FF // Khmer
        | 0x3040..=0x30FF // hiragana, katakana
        | 0x3130..=0x318F // Hangul compatibility jamo
        | 0x31F0..=0x31FF // katakana extensions
        | 0x3400..=0x4DBF // CJK extension A
        | 0x4E00..=0x9FFF // CJK
        | 0xAC00..=0xD7AF // Hangul syllables
        | 0xF900..=0xFAFF // CJK compatibility
        | 0x20000..=0x2FA1F // CJK extensions B and later
    )
}

fn rank(role: Role) -> i32 {
    match role {
        Role::SuperUser => -1,
        Role::Owner => 0,
        Role::Admin => 1,
        Role::Write => 2,
        Role::Read => 3,
    }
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
        SELECT coalesce(c.cooperative_type, 0) AS "cooperative_type!",
               EXISTS (SELECT FROM tasks t WHERE t.parent_id = c.id) AS "has_tasks!",
               coalesce(c.is_archived, false) AND c.system_archived_at IS NULL AS "archived!"
        FROM challenges c
        JOIN projects p ON p.id = c.parent_id
        WHERE c.id = $1 AND NOT coalesce(c.deleted, false) AND NOT coalesce(p.deleted, false)
        "#,
        id.0
    )
    .fetch_optional(db)
    .await?;
    Ok(row.map(|r| UploadTarget {
        cooperative_type: match r.cooperative_type {
            1 => Some(CooperativeType::TagFix),
            2 => Some(CooperativeType::ChangeFile),
            _ => None,
        },
        has_tasks: r.has_tasks,
        archived: r.archived,
    }))
}

/// Completes a challenge task upload (updating its mtime, bbox, status, etc)
/// and returns a count of how many tasks are now open in the challenge.
/// `cooperative` is the type of the upload's cooperative work, if it had any, and
/// `prioritized` is whether it set the tasks' priorities.
/// Returns None if the challenge's owner has archived it since `upload_target`.
pub async fn finish_upload(
    db: impl PgExecutor<'_>,
    id: ChallengeId,
    cooperative: Option<CooperativeType>,
    prioritized: bool,
) -> Result<Option<u64>, sqlx::Error> {
    let cooperative_type = match cooperative {
        None => 0,
        Some(CooperativeType::TagFix) => 1,
        Some(CooperativeType::ChangeFile) => 2,
    };
    let open = sqlx::query_scalar!(
        r#"
        WITH open AS (
            SELECT count(*) FILTER (WHERE status IN (0, 3)) AS n, count(*) AS total
            FROM tasks WHERE parent_id = $1
        )
        UPDATE challenges c SET
            last_task_refresh = now(),
            data_origin_date = now(),
            -- the tasks now come from uploads, not from v2 fetching this URL
            remote_geo_json = NULL,
            cooperative_type = $2,
            prioritized = $3,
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
            -- kept when tasks reopen, so it says when the challenge was last complete
            completed_at = CASE
                WHEN open.n = 0 AND open.total > 0 AND c.status IS DISTINCT FROM 5 THEN now()
                ELSE c.completed_at
            END,
            status_message = NULL,
            -- new data means it isn't stale, so undo v2's stale job, which hides it from v2
            is_archived = false,
            system_archived_at = NULL
        FROM open
        WHERE c.id = $1
          AND NOT (coalesce(c.is_archived, false) AND c.system_archived_at IS NULL)
        RETURNING open.n AS "open!"
        "#,
        id.0,
        cooperative_type,
        prioritized,
    )
    .fetch_optional(db)
    .await?;
    Ok(open.map(|n| n as u64))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_searches_into_kinds_of_word() {
        let s = Search::new("  Sidewalk gaps a1 C. 東京 x%_ ");
        assert_eq!(s.words, ["Sidewalk", "gaps", "a1", "C.", "東京", "x%_"]);
        assert_eq!(s.fuzzy, ["Sidewalk", "gaps", "x%_"]);
        assert_eq!(s.fuzzy_patterns, ["%Sidewalk%", "%gaps%", "%x\\%\\_%"]);
        assert_eq!(
            s.anchor,
            Some(("Sidewalk".to_owned(), "%Sidewalk%".to_owned()))
        );
        assert_eq!(s.exact_patterns, ["%東京%"]);
        assert_eq!(s.prefixes, ["\\ma1", "\\mC\\."]);
    }

    #[test]
    fn short_searches_have_no_anchor() {
        let s = Search::new("of a");
        assert_eq!(s.anchor, None);
        assert_eq!(s.prefixes, ["\\mof", "\\ma"]);
    }

    #[test]
    fn counts_at_most_ten_words() {
        let s = Search::new(&"word ".repeat(20));
        assert_eq!(s.words.len(), 10);
    }
}
