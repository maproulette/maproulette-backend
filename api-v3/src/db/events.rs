use sqlx::PgExecutor;

use crate::model::{ChallengeId, UploadCounts, UserId};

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
