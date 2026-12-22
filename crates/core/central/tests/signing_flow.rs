//! Signing-key rotation through the central services key set.

use sixm_central::SigningKeys;
use sixm_security::{
    AUTH_ARTIFACT_LIFETIME_SECS, Error, KeyPurpose, RETIRED_KEY_OVERLAP_SECS, RegisteredKid,
    auth_retired_at,
};

const OLD_KID: u16 = 1;
const NEW_KID: u16 = 2;
const LICENSE_KID: u16 = 32768;

fn two_keys() -> SigningKeys {
    let mut keys = SigningKeys::empty();
    keys.insert(OLD_KID, &[0x11; 32]).unwrap();
    keys.insert(NEW_KID, &[0x22; 32]).unwrap();
    keys.insert(LICENSE_KID, &[0x33; 32]).unwrap();
    keys
}

#[test]
fn two_keys_verify_inside_overlap_and_retired_kid_fails_afterwards() {
    let signing = two_keys();
    let old_artifact = signing.sign_with(OLD_KID, b"session-token").unwrap();
    let new_artifact = signing.sign_with(NEW_KID, b"session-token").unwrap();
    let license_artifact = signing.sign_with(LICENSE_KID, b"license-cert").unwrap();
    assert_eq!(
        signing
            .sign_for(KeyPurpose::Auth, b"session-token")
            .unwrap()
            .kid,
        NEW_KID
    );
    assert_eq!(
        signing
            .sign_for(KeyPurpose::License, b"license-cert")
            .unwrap()
            .kid,
        LICENSE_KID
    );

    let last_issuance = 1_700_000_000;
    let retired_at = auth_retired_at(last_issuance);
    let last_expiry = last_issuance + AUTH_ARTIFACT_LIFETIME_SECS;
    assert!(last_expiry < retired_at);
    assert_eq!(retired_at, last_expiry + RETIRED_KEY_OVERLAP_SECS);

    let mut active = signing.key_list().key_set().unwrap();
    active
        .verify(RegisteredKid(OLD_KID), b"session-token", &old_artifact)
        .unwrap();
    active
        .verify(RegisteredKid(NEW_KID), b"session-token", &new_artifact)
        .unwrap();
    active
        .verify(
            RegisteredKid(LICENSE_KID),
            b"license-cert",
            &license_artifact,
        )
        .unwrap();

    active.remove(RegisteredKid(OLD_KID)).unwrap();
    assert_eq!(
        active.verify(RegisteredKid(OLD_KID), b"session-token", &old_artifact),
        Err(Error::UnknownKid(RegisteredKid(OLD_KID)))
    );
    active
        .verify(RegisteredKid(NEW_KID), b"session-token", &new_artifact)
        .unwrap();

    let mut retired_signing = SigningKeys::empty();
    retired_signing.insert(NEW_KID, &[0x22; 32]).unwrap();
    retired_signing.insert(LICENSE_KID, &[0x33; 32]).unwrap();
    assert!(
        retired_signing
            .verify(OLD_KID, b"session-token", &old_artifact)
            .is_err()
    );
    assert!(
        retired_signing
            .verify(NEW_KID, b"session-token", &new_artifact)
            .is_ok()
    );
    assert_eq!(
        retired_signing
            .sign_for(KeyPurpose::Auth, b"session-token")
            .unwrap()
            .kid,
        NEW_KID
    );
}
