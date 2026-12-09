use sqlx::PgConnection;

use crate::db;
use crate::db::uploads::Spool;
use crate::model::{ChallengeId, CooperativeType, InvalidTask, UploadCounts, UserId};

#[derive(Debug, thiserror::Error)]
pub enum UploadError {
    /// The challenge, or its project, was deleted.
    #[error("challenge not found")]
    NotFound,
    /// The challenge's owner archived it, which is final.
    #[error("the challenge is archived")]
    Archived,
    /// The upload's cooperative work, or lack of it, doesn't match the challenge's. Once a
    /// challenge has tasks, its cooperative type can't change.
    #[error("cooperative work doesn't match the challenge")]
    CooperativeType {
        upload: Option<CooperativeType>,
        challenge: Option<CooperativeType>,
    },
    /// Problems with the upload that only the database can find.
    #[error("invalid tasks")]
    Invalid(Vec<InvalidTask>),
    #[error(transparent)]
    Database(#[from] sqlx::Error),
}

/// Fails with the staged tasks that can't be stored, if there are any.
async fn validate(conn: &mut PgConnection, max_errors: usize) -> Result<(), UploadError> {
    let invalid = db::uploads::invalid_tasks(conn, max_errors).await?;
    if invalid.is_empty() {
        Ok(())
    } else {
        Err(UploadError::Invalid(invalid))
    }
}

/// Makes the challenge's tasks match the spooled upload, reporting at most `max_errors` invalid
/// tasks. `cooperative` is the type of the upload's cooperative work, if it has any, and
/// `prioritized` is whether it sets the tasks' priorities. The caller
/// should open a transaction before calling this and commit afterwards if it returns Ok(_).
///
/// Tasks are matched by key. A task in the upload is created if it's new and reopened if it's
/// closed, and its definition is rewritten if it changed. Open tasks that aren't in the upload
/// are closed. Statuses added by mappers ("fixed", "not an issue", etc) are left unchanged.
pub async fn apply(
    conn: &mut PgConnection,
    challenge: ChallengeId,
    user: UserId,
    spool: Spool,
    cooperative: Option<CooperativeType>,
    prioritized: bool,
    max_errors: usize,
) -> Result<UploadCounts, UploadError> {
    db::uploads::raise_statement_timeout(conn).await?;
    db::challenges::lock_upload(&mut *conn, challenge).await?;
    let target = db::challenges::upload_target(&mut *conn, challenge)
        .await?
        .ok_or(UploadError::NotFound)?;
    if target.archived {
        return Err(UploadError::Archived);
    }
    if target.has_tasks && target.cooperative_type != cooperative {
        return Err(UploadError::CooperativeType {
            upload: cooperative,
            challenge: target.cooperative_type,
        });
    }
    let staged = db::uploads::stage(conn, spool).await?;
    validate(conn, max_errors).await?;
    db::uploads::lock_tasks(conn, challenge).await?;
    let db::uploads::Updated { updated, reopened } = db::uploads::update(conn, challenge).await?;
    let closed = db::uploads::close(conn, challenge).await?;
    let created = db::uploads::insert(conn, challenge).await?;
    // a PATCH can archive the challenge while the upload runs, since it doesn't take the lock
    let open_tasks = db::challenges::finish_upload(&mut *conn, challenge, cooperative, prioritized)
        .await?
        .ok_or(UploadError::Archived)?;
    let counts = UploadCounts {
        created,
        updated,
        unchanged: staged - created - updated - reopened,
        reopened,
        closed,
        open_tasks,
    };
    db::events::tasks_uploaded(&mut *conn, challenge, user, &counts).await?;
    Ok(counts)
}
