//! Account context router: registration, verification and password reset.
//!
//! The handlers land in M8-002, M8-011 and M8-016; M8-001 mounts the router.

use axum::Router;

use crate::app::AppState;

pub(crate) fn router() -> Router<AppState> {
    Router::new()
}
