use serde::Serialize;
use utoipa::ToSchema;

use crate::model::{OsmUserId, UserId, UserRef};

/// A user.
#[derive(Serialize, ToSchema)]
pub struct UserDto {
    /// MapRoulette user id.
    id: UserId,
    /// OpenStreetMap user id.
    osm_id: OsmUserId,
    /// OpenStreetMap display name. It's the user's current name, even where the user is part
    /// of something in the past, like an event.
    name: String,
}

impl From<UserRef> for UserDto {
    fn from(u: UserRef) -> UserDto {
        UserDto {
            id: u.id,
            osm_id: u.osm_id,
            name: u.name,
        }
    }
}
