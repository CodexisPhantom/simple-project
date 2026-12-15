//! The default filter directives and the env > config > default precedence.

use crate::paths::Role;

/// The default directives when neither the environment nor the config sets one
/// (observability.md §2.2).
pub(crate) const DEFAULT_FILTER: &str = "info,sixm_net=warn,quinn=warn,rustls=warn,hyper=warn";

/// The default directives for a role. Shared today; the seam exists for a later role-specific
/// default.
pub(crate) fn default_filter(_role: Role) -> &'static str {
    DEFAULT_FILTER
}

/// Resolve the effective directives: a non-empty `SIXM_LOG` wins, then a non-empty config
/// filter, then the role default.
pub(crate) fn resolve_directives(env: Option<&str>, config: Option<&str>, role: Role) -> String {
    match env {
        Some(value) if !value.is_empty() => value.to_owned(),
        _ => match config {
            Some(value) if !value.is_empty() => value.to_owned(),
            _ => default_filter(role).to_owned(),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::{DEFAULT_FILTER, Role, resolve_directives};

    #[test]
    fn filter_precedence_env_beats_config_beats_default() {
        let role = Role::Server;
        assert_eq!(
            resolve_directives(Some("debug"), Some("warn"), role),
            "debug"
        );
        assert_eq!(resolve_directives(None, Some("warn"), role), "warn");
        assert_eq!(resolve_directives(None, None, role), DEFAULT_FILTER);
        // An empty env var counts as unset and falls through to the config.
        assert_eq!(resolve_directives(Some(""), Some("warn"), role), "warn");
        // An empty config value falls through to the role default.
        assert_eq!(resolve_directives(None, Some(""), role), DEFAULT_FILTER);
    }
}
