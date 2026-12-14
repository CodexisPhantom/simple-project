//! The default filter directives and the env > config > default precedence.

use super::super::paths::Role;

/// The default directives when neither the environment nor the config sets one.
pub(crate) const DEFAULT_FILTER: &str = "info,sixm_net=warn,quinn=warn,rustls=warn,hyper=warn";

/// The default directives for a role. Role seam per §2.2: shared today.
pub(crate) fn default_filter(_role: Role) -> &'static str {
    DEFAULT_FILTER
}

/// Resolve the effective directives: non-empty env wins, else non-empty
/// config, else the role default.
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
    use super::{Role, resolve_directives};

    #[test]
    fn filter_precedence_env_beats_config_beats_default() {
        let role = Role::Server;
        assert_eq!(
            resolve_directives(Some("debug"), Some("warn"), role),
            "debug"
        );
        assert_eq!(resolve_directives(None, Some("warn"), role), "warn");
        assert_eq!(resolve_directives(None, None, role), super::DEFAULT_FILTER);
        // Empty env falls through to config.
        assert_eq!(resolve_directives(Some(""), Some("warn"), role), "warn");
        // Empty config falls through to the default.
        assert_eq!(
            resolve_directives(None, Some(""), role),
            super::DEFAULT_FILTER
        );
    }
}
