use super::{OsmUserId, UserId};

/// A user, as other resources refer to them.
#[derive(Clone, Debug, PartialEq)]
pub struct UserRef {
    pub id: UserId,
    pub osm_id: OsmUserId,
    pub name: String,
}
