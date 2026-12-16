//! Listing context router: server registration, heartbeat, delist and browse.
//!
//! The handlers land in M8-006 and M8-013; M8-001 mounts the router.

use axum::Router;

use crate::app::AppState;

pub(crate) fn router() -> Router<AppState> {
    Router::new()
}
