use axum::Json;
use axum::extract::State;

use super::users::UserDto;
use crate::AppState;
use crate::auth::Principal;
use crate::db;
use crate::error::{Error, Problem};

/// Returns the authenticated user. Lets a script check that its token works.
#[utoipa::path(
    get,
    path = "/me",
    tag = "users",
    security(("session" = []), ("bearer" = [])),
    responses(
        (status = 200, description = "The authenticated user", body = UserDto),
        (
            status = 401,
            description = "No credential, or an invalid token",
            body = Problem,
            content_type = "application/problem+json",
        ),
    ),
)]
pub async fn me(
    State(state): State<AppState>,
    principal: Principal,
) -> Result<Json<UserDto>, Error> {
    let user = db::users::profile(&state.db, principal.user_id).await?;
    Ok(Json(user.into()))
}
