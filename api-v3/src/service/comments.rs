use sqlx::PgConnection;

use crate::db;
use crate::model::{ChallengeId, Comment, UserId};

/// Adds the user's comment to the challenge, and notifies the challenge's admins other than
/// the author. The `commented` event comes from the insert trigger on `challenge_comments`.
pub async fn post_on_challenge(
    conn: &mut PgConnection,
    challenge: ChallengeId,
    author: UserId,
    text: &str,
) -> Result<Comment, sqlx::Error> {
    let comment = db::comments::insert_on_challenge(&mut *conn, challenge, author, text).await?;
    let recipients: Vec<UserId> = db::authz::challenge_admins(&mut *conn, challenge)
        .await?
        .into_iter()
        .filter(|&u| u != author)
        .collect();
    db::notifications::challenge_comment(&mut *conn, &recipients, challenge, &comment).await?;
    Ok(comment)
}
