//! This module implements authorization rules, i.e. who may do what. These functions
//! just take a Principal and a Resource and return whether the action named by the
//! function is allowed; they do not touch the database (that's left for the caller).

use crate::auth::{Principal, Via};
use crate::error::Error;
use crate::model::{ChallengeAccess, Role, Scope, UserId};

/// Returns the effective role that is used when a user acts on a challenge:
/// this is whatever role they have been granted, unless they are a superuser.
/// TODO: in the future we should make superuser status opt-in, like sudo,
/// rather than having it apply to every request.
fn effective_role(granted: Option<Role>, superuser: bool) -> Option<Role> {
    if superuser {
        Some(Role::SuperUser)
    } else {
        granted
    }
}

/// Is this user allowed to replace the set of tasks in the given challenge?
pub fn upload_tasks(p: &Principal, access: ChallengeAccess) -> Result<(), Error> {
    let ChallengeAccess::Found { granted, superuser } = access else {
        return Err(Error::NotFound);
    };
    p.require_scope(Scope::ChallengesWrite)?;
    match effective_role(granted, superuser) {
        Some(role) if role.satisfies(Role::Write) => Ok(()),
        _ => Err(Error::Forbidden(
            "Uploading tasks needs write access to the challenge",
        )),
    }
}

/// Is this principal allowed to create a challenge?
pub fn create_challenge(p: &Principal) -> Result<(), Error> {
    p.require_scope(Scope::ChallengesWrite)
}

/// Is this user allowed to change the challenge's settings?
pub fn update_challenge(p: &Principal, access: ChallengeAccess) -> Result<(), Error> {
    let ChallengeAccess::Found { granted, superuser } = access else {
        return Err(Error::NotFound);
    };
    p.require_scope(Scope::ChallengesWrite)?;
    match effective_role(granted, superuser) {
        Some(role) if role.satisfies(Role::Write) => Ok(()),
        _ => Err(Error::Forbidden(
            "Changing a challenge needs write access to it",
        )),
    }
}

/// Is this user allowed to archive the challenge? Archiving can't be undone, so it needs admin,
/// like deleting.
pub fn archive_challenge(p: &Principal, access: ChallengeAccess) -> Result<(), Error> {
    let ChallengeAccess::Found { granted, superuser } = access else {
        return Err(Error::NotFound);
    };
    p.require_scope(Scope::ChallengesWrite)?;
    match effective_role(granted, superuser) {
        Some(role) if role.satisfies(Role::Admin) => Ok(()),
        _ => Err(Error::Forbidden(
            "Archiving a challenge needs admin access to it",
        )),
    }
}

/// Is this user allowed to delete the challenge?
pub fn delete_challenge(p: &Principal, access: ChallengeAccess) -> Result<(), Error> {
    let ChallengeAccess::Found { granted, superuser } = access else {
        return Err(Error::NotFound);
    };
    p.require_scope(Scope::ChallengesWrite)?;
    match effective_role(granted, superuser) {
        Some(role) if role.satisfies(Role::Admin) => Ok(()),
        _ => Err(Error::Forbidden(
            "Deleting a challenge needs admin access to it",
        )),
    }
}

/// Returns the user whose roles this caller may see, or None if the caller is anonymous or
/// uses a token without `challenges:read`.
pub fn viewer(p: Option<&Principal>) -> Option<UserId> {
    p.filter(|p| p.require_scope(Scope::ChallengesRead).is_ok())
        .map(|p| p.user_id)
}

/// The role a user can act with on a challenge, for showing them what they may do. Unlike the
/// `role=` list filter, this counts superuser status.
pub fn viewer_role(access: ChallengeAccess) -> Option<Role> {
    match access {
        ChallengeAccess::Found { granted, superuser } => effective_role(granted, superuser),
        ChallengeAccess::NotFound => None,
    }
}

/// Returns the user whose granted roles apply when this caller lists challenges, or None if the
/// list should hold only public challenges. Filtering by `role` needs a signed-in caller who
/// can read challenges.
pub fn list_challenges(p: Option<&Principal>, role: Option<Role>) -> Result<Option<UserId>, Error> {
    match (p, role) {
        (None, Some(_)) => Err(Error::Unauthenticated),
        (Some(p), Some(_)) => {
            p.require_scope(Scope::ChallengesRead)?;
            Ok(Some(p.user_id))
        }
        (p, None) => Ok(viewer(p)),
    }
}

/// Is this principal allowed to read the activity feed? (which includes
/// activity on challenges they have a role on, and their own activity anywhere)
pub fn read_feed(p: &Principal) -> Result<(), Error> {
    p.require_scope(Scope::ChallengesRead)
}

/// Is this principal allowed to read the activity on a given challenge?
pub fn read_challenge_events(p: &Principal, access: ChallengeAccess) -> Result<(), Error> {
    let ChallengeAccess::Found { granted, superuser } = access else {
        return Err(Error::NotFound);
    };
    p.require_scope(Scope::ChallengesRead)?;
    match effective_role(granted, superuser) {
        Some(_) => Ok(()),
        None => Err(Error::Forbidden(
            "Reading a challenge's activity needs a role on the challenge",
        )),
    }
}

/// Is this principal allowed to comment on the challenge? Any logged in user can, but
/// only via a browser session for now (there's no token scope yet for mapping actions)
pub fn comment_on_challenge(p: &Principal, access: ChallengeAccess) -> Result<(), Error> {
    if access == ChallengeAccess::NotFound {
        return Err(Error::NotFound);
    }
    match p.via {
        Via::Session => Ok(()),
        Via::Token { .. } => Err(Error::Forbidden(
            "Comments can only be posted while logged in to MapRoulette, not with a token",
        )),
    }
}

/// Is this principal allowed to list, create or revoke their own personal access tokens?
/// (Only if they authenticated via a session token; we don't allow PATs to be used to
/// create other PATs)
pub fn manage_tokens(p: &Principal) -> Result<(), Error> {
    match p.via {
        Via::Session => Ok(()),
        Via::Token { .. } => Err(Error::Forbidden(
            "Tokens can only be managed while logged in to MapRoulette, not with a token",
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::auth::TokenKind;
    use crate::model::{CredentialId, UserId};

    fn session() -> Principal {
        Principal {
            user_id: UserId(1),
            via: Via::Session,
        }
    }

    fn token(scopes: &[Scope]) -> Principal {
        Principal {
            user_id: UserId(1),
            via: Via::Token {
                credential_id: CredentialId(1),
                kind: TokenKind::Pat,
                scopes: scopes.to_vec(),
            },
        }
    }

    /// A short name for a policy's decision, so cases can be compared.
    fn outcome(result: Result<(), Error>) -> &'static str {
        match result {
            Ok(()) => "allowed",
            Err(Error::NotFound) => "not found",
            Err(Error::Forbidden(_)) => "forbidden",
            Err(Error::InsufficientScope(_)) => "insufficient scope",
            Err(e) => panic!("unexpected policy error {e}"),
        }
    }

    /// Access to a challenge with this granted role, for a user who isn't a superuser.
    fn granted(role: Option<Role>) -> ChallengeAccess {
        ChallengeAccess::Found {
            granted: role,
            superuser: false,
        }
    }

    /// Access to a challenge for a superuser with no role granted on it.
    fn superuser() -> ChallengeAccess {
        ChallengeAccess::Found {
            granted: None,
            superuser: true,
        }
    }

    #[test]
    fn upload_tasks_needs_write_and_the_scope() {
        use ChallengeAccess::NotFound;
        let write = [Scope::ChallengesWrite];
        let read = [Scope::ChallengesRead];
        let cases = [
            (session(), NotFound, "not found"),
            (session(), granted(None), "forbidden"),
            (session(), granted(Some(Role::Read)), "forbidden"),
            (session(), granted(Some(Role::Write)), "allowed"),
            (session(), granted(Some(Role::Admin)), "allowed"),
            (session(), granted(Some(Role::Owner)), "allowed"),
            (session(), superuser(), "allowed"),
            (token(&write), granted(Some(Role::Write)), "allowed"),
            (token(&write), granted(Some(Role::Read)), "forbidden"),
            (token(&write), superuser(), "allowed"),
            (token(&write), NotFound, "not found"),
            (
                token(&read),
                granted(Some(Role::Owner)),
                "insufficient scope",
            ),
            (token(&[]), superuser(), "insufficient scope"),
            (token(&[]), granted(None), "insufficient scope"),
            (token(&[]), NotFound, "not found"),
        ];
        for (principal, access, expected) in cases {
            assert_eq!(
                outcome(upload_tasks(&principal, access)),
                expected,
                "{principal:?} with {access:?}"
            );
        }
    }

    #[test]
    fn commenting_needs_a_session_and_no_role() {
        use ChallengeAccess::NotFound;
        let cases = [
            (session(), granted(None), "allowed"),
            (session(), granted(Some(Role::Owner)), "allowed"),
            (session(), NotFound, "not found"),
            (
                token(&[Scope::ChallengesWrite]),
                granted(Some(Role::Owner)),
                "forbidden",
            ),
            (token(&[]), granted(None), "forbidden"),
            (token(&[]), NotFound, "not found"),
        ];
        for (principal, access, expected) in cases {
            assert_eq!(
                outcome(comment_on_challenge(&principal, access)),
                expected,
                "{principal:?} with {access:?}"
            );
        }
    }

    #[test]
    fn create_challenge_needs_the_write_scope() {
        let cases = [
            (session(), "allowed"),
            (token(&[Scope::ChallengesWrite]), "allowed"),
            (token(&[Scope::ChallengesRead]), "insufficient scope"),
            (token(&[]), "insufficient scope"),
        ];
        for (principal, expected) in cases {
            assert_eq!(
                outcome(create_challenge(&principal)),
                expected,
                "{principal:?}"
            );
        }
    }

    #[test]
    fn update_challenge_needs_write_and_the_scope() {
        use ChallengeAccess::NotFound;
        let write = [Scope::ChallengesWrite];
        let read = [Scope::ChallengesRead];
        let cases = [
            (session(), NotFound, "not found"),
            (session(), granted(None), "forbidden"),
            (session(), granted(Some(Role::Read)), "forbidden"),
            (session(), granted(Some(Role::Write)), "allowed"),
            (session(), granted(Some(Role::Owner)), "allowed"),
            (session(), superuser(), "allowed"),
            (token(&write), granted(Some(Role::Write)), "allowed"),
            (token(&write), granted(Some(Role::Read)), "forbidden"),
            (
                token(&read),
                granted(Some(Role::Owner)),
                "insufficient scope",
            ),
            (token(&[]), NotFound, "not found"),
        ];
        for (principal, access, expected) in cases {
            assert_eq!(
                outcome(update_challenge(&principal, access)),
                expected,
                "{principal:?} with {access:?}"
            );
        }
    }

    #[test]
    fn archive_challenge_needs_admin_and_the_scope() {
        use ChallengeAccess::NotFound;
        let write = [Scope::ChallengesWrite];
        let read = [Scope::ChallengesRead];
        let cases = [
            (session(), NotFound, "not found"),
            (session(), granted(None), "forbidden"),
            (session(), granted(Some(Role::Read)), "forbidden"),
            (session(), granted(Some(Role::Write)), "forbidden"),
            (session(), granted(Some(Role::Admin)), "allowed"),
            (session(), granted(Some(Role::Owner)), "allowed"),
            (session(), superuser(), "allowed"),
            (token(&write), granted(Some(Role::Admin)), "allowed"),
            (token(&write), granted(Some(Role::Write)), "forbidden"),
            (
                token(&read),
                granted(Some(Role::Owner)),
                "insufficient scope",
            ),
            (token(&[]), NotFound, "not found"),
        ];
        for (principal, access, expected) in cases {
            assert_eq!(
                outcome(archive_challenge(&principal, access)),
                expected,
                "{principal:?} with {access:?}"
            );
        }
    }

    #[test]
    fn delete_challenge_needs_admin_and_the_scope() {
        use ChallengeAccess::NotFound;
        let write = [Scope::ChallengesWrite];
        let read = [Scope::ChallengesRead];
        let cases = [
            (session(), NotFound, "not found"),
            (session(), granted(None), "forbidden"),
            (session(), granted(Some(Role::Read)), "forbidden"),
            (session(), granted(Some(Role::Write)), "forbidden"),
            (session(), granted(Some(Role::Admin)), "allowed"),
            (session(), granted(Some(Role::Owner)), "allowed"),
            (session(), superuser(), "allowed"),
            (token(&write), granted(Some(Role::Admin)), "allowed"),
            (token(&write), granted(Some(Role::Write)), "forbidden"),
            (
                token(&read),
                granted(Some(Role::Owner)),
                "insufficient scope",
            ),
            (token(&[]), NotFound, "not found"),
        ];
        for (principal, access, expected) in cases {
            assert_eq!(
                outcome(delete_challenge(&principal, access)),
                expected,
                "{principal:?} with {access:?}"
            );
        }
    }

    #[test]
    fn listing_challenges_uses_roles_when_it_can() {
        let me = Some(UserId(1));
        let read = [Scope::ChallengesRead];
        let write = [Scope::ChallengesWrite];
        let editor = [];
        assert_eq!(list_challenges(None, None).unwrap(), None);
        assert!(matches!(
            list_challenges(None, Some(Role::Read)),
            Err(Error::Unauthenticated)
        ));
        assert_eq!(list_challenges(Some(&session()), None).unwrap(), me);
        assert_eq!(
            list_challenges(Some(&session()), Some(Role::Admin)).unwrap(),
            me
        );
        assert_eq!(list_challenges(Some(&token(&read)), None).unwrap(), me);
        assert_eq!(
            list_challenges(Some(&token(&write)), Some(Role::Read)).unwrap(),
            me
        );
        assert_eq!(list_challenges(Some(&token(&editor)), None).unwrap(), None);
        assert!(matches!(
            list_challenges(Some(&token(&editor)), Some(Role::Read)),
            Err(Error::InsufficientScope(_))
        ));
    }

    #[test]
    fn viewers_need_the_read_scope() {
        let me = Some(UserId(1));
        assert_eq!(viewer(None), None);
        assert_eq!(viewer(Some(&session())), me);
        assert_eq!(viewer(Some(&token(&[Scope::ChallengesRead]))), me);
        assert_eq!(viewer(Some(&token(&[Scope::ChallengesWrite]))), me);
        assert_eq!(viewer(Some(&token(&[]))), None);
    }

    #[test]
    fn viewer_role_counts_superusers() {
        assert_eq!(viewer_role(ChallengeAccess::NotFound), None);
        assert_eq!(viewer_role(granted(None)), None);
        assert_eq!(viewer_role(granted(Some(Role::Write))), Some(Role::Write));
        assert_eq!(viewer_role(superuser()), Some(Role::SuperUser));
    }

    #[test]
    fn challenge_events_need_a_role_and_the_scope() {
        use ChallengeAccess::NotFound;
        let read = [Scope::ChallengesRead];
        let cases = [
            (session(), NotFound, "not found"),
            (session(), granted(None), "forbidden"),
            (session(), granted(Some(Role::Read)), "allowed"),
            (session(), superuser(), "allowed"),
            (token(&read), granted(Some(Role::Read)), "allowed"),
            (token(&[]), granted(Some(Role::Owner)), "insufficient scope"),
            (token(&[]), NotFound, "not found"),
        ];
        for (principal, access, expected) in cases {
            assert_eq!(
                outcome(read_challenge_events(&principal, access)),
                expected,
                "{principal:?} with {access:?}"
            );
        }
    }

    #[test]
    fn manage_tokens_needs_a_session() {
        assert_eq!(outcome(manage_tokens(&session())), "allowed");
        let write = [Scope::ChallengesWrite];
        assert_eq!(outcome(manage_tokens(&token(&write))), "forbidden");
        assert_eq!(outcome(manage_tokens(&token(&[]))), "forbidden");
    }
}
