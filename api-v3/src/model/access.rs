use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

/// A user's role on a challenge or project (ordered strongest first)
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Role {
    SuperUser,
    Owner,
    Admin,
    Write,
    Read,
}

impl Role {
    pub fn satisfies(self, required: Role) -> bool {
        self <= required
    }
}

/// What a user may do with a challenge, as loaded from the database.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChallengeAccess {
    /// No such challenge, or it or its project is deleted. Callers respond 404
    /// whatever the user's role.
    NotFound,
    /// The challenge exists, and this is the user's role on it, if any.
    Role(Option<Role>),
}

/// What a token may be used for. A session may do anything its user's role
/// allows; a token is limited to its scopes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub enum Scope {
    /// Read the activity feed of challenges the user has a role on.
    #[serde(rename = "challenges:read")]
    ChallengesRead,
    /// Replace the task sets of challenges the user can write to. Includes `challenges:read`.
    #[serde(rename = "challenges:write")]
    ChallengesWrite,
}

impl Scope {
    /// The scope stored as `s`, or None for one this version doesn't know.
    pub fn parse(s: &str) -> Option<Scope> {
        match s {
            "challenges:read" => Some(Scope::ChallengesRead),
            "challenges:write" => Some(Scope::ChallengesWrite),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Scope::ChallengesRead => "challenges:read",
            Scope::ChallengesWrite => "challenges:write",
        }
    }

    /// Whether a token with this scope may act with the `required` scope.
    pub fn grants(self, required: Scope) -> bool {
        self == required || self.implies(required)
    }

    /// Whether this scope includes `other`, a different scope.
    fn implies(self, other: Scope) -> bool {
        match self {
            Scope::ChallengesRead => false,
            Scope::ChallengesWrite => other == Scope::ChallengesRead,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stronger_roles_satisfy_weaker_requirements() {
        assert!(Role::SuperUser.satisfies(Role::Write));
        assert!(Role::Owner.satisfies(Role::Admin));
        assert!(Role::Write.satisfies(Role::Write));
        assert!(!Role::Read.satisfies(Role::Write));
    }

    #[test]
    fn write_scope_includes_read() {
        use Scope::{ChallengesRead as Read, ChallengesWrite as Write};
        assert!(Write.grants(Write));
        assert!(Write.grants(Read));
        assert!(Read.grants(Read));
        assert!(!Read.grants(Write));
    }
}
