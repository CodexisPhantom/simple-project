//! Builds the admission gate from config and the license, for the server.
//!
//! The decision itself lives in `sixm_security::admission`; this module only
//! resolves config, picks the certificate when present and logs the effective
//! capacity line.

use thiserror::Error;

use sixm_net::auth::DevAuth;
use sixm_security::admission::{AdmissionMode, AdmissionPolicy, Gate};
use sixm_security::{DeveloperReason, ServerIdentity};

use crate::config::{AdmissionModeSetting, AdmissionSettings, NetSettings, resolve_mode};
use crate::license::Checked;

/// Why the configured admission policy could not be built.
#[derive(Debug, Error, Clone, Copy, PartialEq, Eq)]
pub enum AdmissionBuildError {
    /// `[admission] mode = "licensed"` but no verified certificate was loaded.
    #[error("[admission] mode is \"licensed\", but {0}")]
    MissingCertificate(DeveloperReason),
}

/// Builds the gate from `[admission]` and `[net]` settings, and what the license of `identity` is
/// worth.
///
/// Developer and offline modes use `[net] max_players`; licensed mode uses the
/// certificate's `max_players` field and ignores `[net] max_players`.
pub fn build_gate(
    settings: &AdmissionSettings,
    net: &NetSettings,
    license: Result<(&ServerIdentity, Checked), DeveloperReason>,
) -> Result<Gate, AdmissionBuildError> {
    let dev = DevAuth::new(settings.dev_auth);
    let policy = match resolve_mode(settings.mode, license.is_ok()) {
        AdmissionMode::Licensed => {
            let (identity, checked) = license.map_err(AdmissionBuildError::MissingCertificate)?;
            let own_key = *identity.public_key().as_bytes();
            let certificate = checked.claims.into();
            return Ok(Gate::licensed(certificate, checked.keys, own_key, dev));
        }
        AdmissionMode::Developer => AdmissionPolicy::developer(net.max_players),
        AdmissionMode::Offline => AdmissionPolicy::offline(net.max_players),
    };
    match license {
        Err(reason) if settings.mode == AdmissionModeSetting::Auto => match reason {
            DeveloperReason::MissingFile => tracing::info!("developer mode: {reason}"),
            _ => tracing::warn!("developer mode: {reason}"),
        },
        _ => {}
    }
    Ok(Gate::without_license(policy, dev))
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
    use sixm_security::admission::AdmissionMode;
    use sixm_security::{
        DeveloperReason, LicenseClaims, PublicKeySet, RegisteredKid, ServerIdentity, Validity,
    };

    use super::{AdmissionBuildError, Gate, build_gate, effective_capacity_line};
    use crate::config::{AdmissionModeSetting, AdmissionSettings, NetSettings};
    use crate::license::Checked;

    /// A server with `[net] max_players = 8` and, if it has a license, 12 in there.
    fn gate(
        mode: AdmissionModeSetting,
        license: Result<(), DeveloperReason>,
    ) -> Result<Gate, AdmissionBuildError> {
        let settings = AdmissionSettings {
            mode,
            dev_auth: true,
        };
        let identity = ServerIdentity::generate().expect("a key");
        let claims = LicenseClaims {
            kid: RegisteredKid(32_768),
            validity: Validity {
                issued_at: 0,
                expires_at: 1,
            },
            license: 5,
            server_key: *identity.public_key().as_bytes(),
            max_players: 12,
        };
        let keys = PublicKeySet::new();
        let license = license.map(|()| (&identity, Checked { claims, keys }));
        build_gate(&settings, &NetSettings::default(), license)
    }

    fn line(gate: Result<Gate, AdmissionBuildError>) -> String {
        effective_capacity_line(&gate.expect("a gate").policy())
    }

    #[test]
    fn the_capacity_line_names_the_mode_and_whose_limit_counts() {
        let developer = "admission mode=developer effective capacity=8";
        let licensed = "admission mode=licensed effective capacity=12";
        let none = || Err(DeveloperReason::MissingFile);
        assert_eq!(line(gate(AdmissionModeSetting::Auto, none())), developer);
        assert_eq!(line(gate(AdmissionModeSetting::Auto, Ok(()))), licensed);
        assert_eq!(line(gate(AdmissionModeSetting::Licensed, Ok(()))), licensed);
        assert_eq!(
            line(gate(AdmissionModeSetting::Developer, Ok(()))),
            developer
        );
        let offline = gate(AdmissionModeSetting::Offline, Ok(())).expect("a gate");
        assert_eq!(offline.policy().mode(), AdmissionMode::Offline);
    }

    /// `auto` falls back, and who asked for a licensed server is told why there is none.
    #[test]
    fn a_license_that_is_not_good_is_no_license() {
        let expired = || Err(DeveloperReason::Expired);
        let auto = gate(AdmissionModeSetting::Auto, expired()).expect("a gate");
        assert_eq!(auto.policy().mode(), AdmissionMode::Developer);
        let error = gate(AdmissionModeSetting::Licensed, expired()).err();
        let error = error.expect("refused");
        assert_eq!(
            error.to_string(),
            "[admission] mode is \"licensed\", but the license certificate has expired"
        );
    }
}
