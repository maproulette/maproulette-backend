use sqlx::PgExecutor;

use crate::model::{ChallengeAccess, ChallengeId, Role, UserId};

/// The user's access to a challenge: the strongest role they've been granted on it, through a
/// grant on the challenge or its project, directly or through a team, and whether they're a
/// superuser.
pub async fn challenge_access(
    db: impl PgExecutor<'_>,
    user_id: UserId,
    challenge_id: ChallengeId,
) -> Result<ChallengeAccess, sqlx::Error> {
    let row = sqlx::query!(
        r#"
        SELECT
            coalesce(c.deleted, false) OR coalesce(p.deleted, false) AS "deleted!",
            (SELECT r.role FROM challenge_roles($1) r WHERE r.challenge_id = $2) AS role,
            EXISTS (
                SELECT FROM grants
                WHERE grantee_type = 5 AND grantee_id = $1
                  AND role = -1 AND object_type = 0 AND object_id = 0
            ) AS "superuser!"
        FROM challenges c
        JOIN projects p ON p.id = c.parent_id
        WHERE c.id = $2
        "#,
        user_id.0,
        challenge_id.0,
    )
    .fetch_optional(db)
    .await?;
    Ok(match row {
        None => ChallengeAccess::NotFound,
        Some(r) if r.deleted => ChallengeAccess::NotFound,
        Some(r) => ChallengeAccess::Found {
            granted: r.role.map(role),
            superuser: r.superuser,
        },
    })
}

fn role(rank: i32) -> Role {
    match rank {
        -1 => Role::SuperUser,
        0 => Role::Owner,
        1 => Role::Admin,
        2 => Role::Write,
        3 => Role::Read,
        // the grants_role_valid constraint enforces that only the above ranks exist
        _ => unreachable!("invalid grant role {rank}"),
    }
}
