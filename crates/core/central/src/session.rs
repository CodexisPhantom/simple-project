//! Session context router: login, access tokens, refresh rotation and revoke.
//!
//! The handlers land in M8-003; M8-001 mounts the router.

use axum::Router;

use crate::app::AppState;

pub(crate) fn router() -> Router<AppState> {
    Router::new()
}
