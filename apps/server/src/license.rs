//! The license of the server: `--issue-license`, and what the file is worth at the start.

use std::io::{BufRead, Write};
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use sixm_security::services::ServicesClient;
use sixm_security::{DeveloperReason, LicenseClaims, LicenseFile, PublicKeySet, ServerIdentity};
use zeroize::Zeroizing;

/// A certificate that was checked, and the keys it was checked with.
#[derive(Debug, Clone)]
pub struct Checked {
    /// What the certificate says.
    pub claims: LicenseClaims,
    /// The keys of the services: tickets are checked with them too.
    pub keys: PublicKeySet,
}

/// The Unix time in seconds.
pub fn unix_now() -> u64 {
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    now.unwrap_or_default().as_secs()
}

/// Checks the certificate with the keys of this build. If another one signed it, the services may
/// have changed theirs since this build, so they are asked, if there are any.
pub fn check(
    file: &LicenseFile,
    services: Option<&ServicesClient>,
    now: u64,
) -> Result<Checked, DeveloperReason> {
    let embedded = PublicKeySet::embedded();
    let (error, services) = match (file.verify(embedded, now), services) {
        (Ok(claims), _) => {
            let keys = embedded.clone();
            return Ok(Checked { claims, keys });
        }
        (Err(error @ DeveloperReason::ForeignKey), Some(services)) => (error, services),
        (Err(error), _) => return Err(error),
    };
    let keys = services.signing_keys().map_err(|reason| {
        tracing::warn!(%reason, "no newer keys to check the license with");
        error
    })?;
    let claims = file.verify(&keys, now)?;
    Ok(Checked { claims, keys })
}

/// The line that an operator gives to players who connect by address: they compare it once.
pub fn fingerprint_line(identity: &ServerIdentity) -> String {
    let fingerprint = identity.public_key().fingerprint();
    format!("server fingerprint: sha256:{fingerprint}")
}

/// Changes the license key on `input` into a license file at `path`.
///
/// A file that is there keeps its identity key, and with it the fingerprint that players know: only
/// the certificate is new. The license key is not an argument, where every program could read it.
pub fn issue(
    path: &Path,
    services: Option<&ServicesClient>,
    mut input: impl BufRead,
    mut output: impl Write,
) -> Result<(), String> {
    let services = services.ok_or("[services] base_url is not set")?;
    let identity = match LicenseFile::load(path) {
        Ok(file) => file.identity,
        Err(DeveloperReason::MissingFile) => {
            ServerIdentity::generate().map_err(|error| error.to_string())?
        }
        // The key in it may be the only copy.
        Err(reason) => return Err(format!("{}: {reason}; move it away", path.display())),
    };

    let failed = |error: std::io::Error| error.to_string();
    write!(output, "license key: ").map_err(failed)?;
    output.flush().map_err(failed)?;
    let mut key = Zeroizing::new(String::new());
    input.read_line(&mut key).map_err(failed)?;
    writeln!(output).map_err(failed)?;
    if key.trim().is_empty() {
        return Err("there is no license key on the standard input".to_owned());
    }

    let server_key = identity.public_key();
    let certificate = services.issue_certificate(key.trim(), server_key.as_bytes());
    let file = LicenseFile {
        certificate: certificate.map_err(|error| error.to_string())?,
        identity,
    };
    check(&file, Some(services), unix_now()).map_err(|reason| reason.to_string())?;
    file.save(path)
        .map_err(|error| format!("{}: {error}", path.display()))?;
    writeln!(output, "license saved to {}", path.display()).map_err(failed)?;
    writeln!(output, "{}", fingerprint_line(&file.identity)).map_err(failed)
}

#[cfg(test)]
mod tests;
