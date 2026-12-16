//! License context router: license keys, certificates, rotation and revocation.
//!
//! The handlers land in M8-004; M8-001 mounts the router.

use axum::Router;

use crate::app::AppState;

pub(crate) fn router() -> Router<AppState> {
    Router::new()
}
