//! Builds the admission policy from config and passes it into the server.
//!
//! The decision itself lives in `sixm_security::admission`; this module only
//! resolves config, picks the certificate when present and logs the effective
//! capacity line.

use thiserror::Error;

use sixm_net::auth::DevAuth;
use sixm_security::admission::{AdmissionMode, AdmissionPolicy, LicenseCertificate};

use crate::config::{AdmissionSettings, NetSettings, resolve_mode};

/// Why the configured admission policy could not be built.
#[derive(Debug, Error, Clone, Copy, PartialEq, Eq)]
pub enum AdmissionBuildError {
    /// `[admission] mode = "licensed"` but no verified certificate was loaded.
    #[error("licensed admission mode requires a verified license certificate")]
    MissingCertificate,
}

/// Builds the admission policy from `[admission]` and `[net]` settings.
///
/// Developer and offline modes use `[net] max_players`; licensed mode uses the
/// certificate's `max_players` field and ignores `[net] max_players`.
pub fn build_policy(
    settings: &AdmissionSettings,
    net: &NetSettings,
    certificate: Option<LicenseCertificate>,
) -> Result<AdmissionPolicy, AdmissionBuildError> {
    let mode = resolve_mode(settings.mode, certificate.is_some());
    match mode {
        AdmissionMode::Licensed => {
            let certificate = certificate.ok_or(AdmissionBuildError::MissingCertificate)?;
            Ok(AdmissionPolicy::licensed(certificate))
        }
        AdmissionMode::Developer => Ok(AdmissionPolicy::developer(net.max_players)),
        AdmissionMode::Offline => Ok(AdmissionPolicy::offline(net.max_players)),
    }
}

/// Builds the developer-auth verifier from `[admission] dev_auth`.
pub fn build_verifier(settings: &AdmissionSettings) -> DevAuth {
    DevAuth::new(settings.dev_auth)
}

/// Formats the one line every server logs with its effective capacity.
pub fn effective_capacity_line(policy: &AdmissionPolicy) -> String {
    match policy.capacity() {
        Some(limit) => format!(
            "admission mode={} effective capacity={limit}",
            policy.mode().label()
        ),
        None => format!(
            "admission mode={} effective capacity=uncapped",
            policy.mode().label()
        ),
    }
}

/// Emits the effective-capacity log line for `policy`.
pub fn log_effective_capacity(policy: &AdmissionPolicy) {
    tracing::info!("{}", effective_capacity_line(policy));
}

#[cfg(test)]
mod tests {
    use super::{AdmissionBuildError, build_policy, build_verifier, effective_capacity_line};
    use crate::config::{AdmissionModeSetting, AdmissionSettings, NetSettings};
    use sixm_security::admission::LicenseCertificate;

    fn developer_settings() -> AdmissionSettings {
        AdmissionSettings {
            mode: AdmissionModeSetting::Developer,
            dev_auth: true,
        }
    }

    #[test]
    fn developer_capacity_line_names_configured_limit() {
        let policy = build_policy(&developer_settings(), &NetSettings::default(), None)
            .expect("developer policy");
        let line = effective_capacity_line(&policy);
        assert_eq!(line, "admission mode=developer effective capacity=8");
    }

    #[test]
    fn licensed_capacity_line_uses_certificate_not_config() {
        let settings = AdmissionSettings {
            mode: AdmissionModeSetting::Licensed,
            dev_auth: true,
        };
        let net = NetSettings {
            max_players: 8,
            require_same_build: true,
        };
        let policy = build_policy(&settings, &net, Some(LicenseCertificate::new(12)))
            .expect("licensed policy");
        let line = effective_capacity_line(&policy);
        assert_eq!(line, "admission mode=licensed effective capacity=12");
    }

    #[test]
    fn both_servers_use_the_same_capacity_line_shape() {
        let developer = build_policy(&developer_settings(), &NetSettings::default(), None)
            .expect("developer policy");
        let licensed = build_policy(
            &AdmissionSettings {
                mode: AdmissionModeSetting::Licensed,
                dev_auth: true,
            },
            &NetSettings::default(),
            Some(LicenseCertificate::new(12)),
        )
        .expect("licensed policy");
        let developer_line = effective_capacity_line(&developer);
        let licensed_line = effective_capacity_line(&licensed);
        assert!(developer_line.contains("effective capacity=8"));
        assert!(licensed_line.contains("effective capacity=12"));
        assert_eq!(
            developer_line.split(' ').count(),
            licensed_line.split(' ').count()
        );
    }

    #[test]
    fn licensed_mode_without_certificate_is_an_error() {
        let settings = AdmissionSettings {
            mode: AdmissionModeSetting::Licensed,
            dev_auth: true,
        };
        assert_eq!(
            build_policy(&settings, &NetSettings::default(), None),
            Err(AdmissionBuildError::MissingCertificate)
        );
    }

    #[test]
    fn verifier_carries_dev_auth_setting() {
        let settings = AdmissionSettings {
            mode: AdmissionModeSetting::Auto,
            dev_auth: false,
        };
        assert!(!build_verifier(&settings).allow_dev_names());
    }
}
