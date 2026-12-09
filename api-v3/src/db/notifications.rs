//! Notifications, in v2's `user_notifications`. v2 shows them and sends their emails.

use sqlx::PgExecutor;

use crate::model::{ChallengeId, Comment, UserId};

// v2's UserNotification constants
const TYPE_CHALLENGE_COMMENT: i32 = 14;
const EMAIL_IMMEDIATE: i32 = 2;

/// Tells each recipient about a comment on the challenge. v2 emails these right away,
/// whatever the recipient's notification settings.
pub async fn challenge_comment(
    db: impl PgExecutor<'_>,
    recipients: &[UserId],
    challenge: ChallengeId,
    comment: &Comment,
) -> Result<(), sqlx::Error> {
    let recipients: Vec<i32> = recipients.iter().map(|u| u.0).collect();
    sqlx::query!(
        r#"
        INSERT INTO user_notifications
            (user_id, notification_type, from_username, is_read, email_status, challenge_id,
             target_id, extra)
        SELECT r, $2, $3, false, $4, $5, $6, $7
        FROM unnest($1::int[]) r
        "#,
        &recipients,
        TYPE_CHALLENGE_COMMENT,
        comment.user.as_ref().map(|u| u.name.as_str()),
        EMAIL_IMMEDIATE,
        challenge.0,
        comment.id.0,
        comment.comment.as_deref(),
    )
    .execute(db)
    .await?;
    Ok(())
}
