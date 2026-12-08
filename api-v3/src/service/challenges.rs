use sqlx::PgConnection;

use crate::db;
use crate::model::{ChallengeId, ChallengeSettings, UserId};

#[derive(Debug, thiserror::Error)]
pub enum CreateError {
    /// v2 creates a home project at every login, so this needs fixing by hand.
    #[error("user {0} has no home project to create the challenge in")]
    NoHomeProject(UserId),
    #[error(transparent)]
    Database(#[from] sqlx::Error),
}

/// Creates an unlisted challenge owned by the user, and records `challenge_created`.
pub async fn create(
    conn: &mut PgConnection,
    user: UserId,
    settings: &ChallengeSettings,
) -> Result<ChallengeId, CreateError> {
    let id = db::challenges::create(&mut *conn, user, settings)
        .await?
        .ok_or(CreateError::NoHomeProject(user))?;
    db::events::challenge_created(&mut *conn, id, user, &settings.name).await?;
    Ok(id)
}
