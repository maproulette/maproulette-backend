use sqlx::PgConnection;

use crate::db;
use crate::model::{ChallengeId, ChallengeSettings, ChallengeState, EventType, UserId};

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

#[derive(Debug, thiserror::Error)]
pub enum UpdateError {
    #[error("the challenge is archived")]
    Archived,
    #[error(transparent)]
    Database(#[from] sqlx::Error),
}

/// Changes the challenge from `current` (read with `db::challenges::for_update`) to `new`,
/// writing only what differs and recording an event for each kind of change.
///
/// Archiving is final: an archived challenge can't be changed at all, but other changes in
/// the request that archives it are applied.
pub async fn update(
    conn: &mut PgConnection,
    id: ChallengeId,
    user: UserId,
    current: &ChallengeState,
    new: &ChallengeState,
) -> Result<(), UpdateError> {
    let changed = current.settings.changed_fields(&new.settings);
    let (old, lifecycle) = (current.lifecycle, new.lifecycle);
    if old.archived && (!changed.is_empty() || lifecycle != old) {
        return Err(UpdateError::Archived);
    }
    if !changed.is_empty() {
        db::challenges::update_settings(&mut *conn, id, &new.settings).await?;
        db::events::settings_changed(&mut *conn, id, user, &changed).await?;
    }
    if lifecycle.visibility != old.visibility {
        db::challenges::set_visibility(&mut *conn, id, lifecycle.visibility).await?;
        db::events::visibility_changed(&mut *conn, id, user, lifecycle.visibility).await?;
    }
    if lifecycle.paused != old.paused {
        db::challenges::set_paused(&mut *conn, id, lifecycle.paused).await?;
        let kind = match lifecycle.paused {
            true => EventType::Paused,
            false => EventType::Resumed,
        };
        db::events::challenge_event(&mut *conn, id, user, kind).await?;
    }
    if lifecycle.archived && !old.archived {
        db::challenges::archive(&mut *conn, id).await?;
        db::events::challenge_event(&mut *conn, id, user, EventType::Archived).await?;
    }
    Ok(())
}

#[derive(Debug, thiserror::Error)]
pub enum DeleteError {
    #[error("challenge not found")]
    NotFound,
    #[error("the challenge has been worked on")]
    Worked,
    #[error(transparent)]
    Database(#[from] sqlx::Error),
}

/// Deletes the challenge, with its tasks and events, if no one has worked on it.
pub async fn delete(conn: &mut PgConnection, id: ChallengeId) -> Result<(), DeleteError> {
    // the cascade through the tasks is about as much work as an upload
    db::uploads::raise_statement_timeout(conn).await?;
    // so an upload in progress finishes first, rather than failing on the missing challenge
    db::challenges::lock_upload(&mut *conn, id).await?;
    // the row lock holds off v2 status changes and comments until the delete commits, since
    // they update the challenge's metrics or check its foreign key
    db::challenges::for_update(&mut *conn, id)
        .await?
        .ok_or(DeleteError::NotFound)?;
    if db::challenges::worked(&mut *conn, id).await? {
        return Err(DeleteError::Worked);
    }
    db::challenges::delete(conn, id).await?;
    Ok(())
}
