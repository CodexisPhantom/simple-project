//! The account, as the window shows it.

use sixm_security::services::ServicesError;
use time::OffsetDateTime;

use crate::ui::AccountTrouble;

/// The one thing to say about an answer. A wrong password and an unknown address are the same to the
/// services, and so they are here.
pub fn trouble(error: &ServicesError) -> AccountTrouble {
    let ServicesError::Refused {
        status,
        code,
        fields,
        ..
    } = error
    else {
        return match error {
            ServicesError::Unreachable(_) => AccountTrouble::Offline,
            _ => AccountTrouble::Refused,
        };
    };
    let has = |name: &str| fields.iter().any(|it| it == name);
    match (status, &**code) {
        (_, "invalid_credentials") => AccountTrouble::Wrong,
        (_, "invalid_secret") => AccountTrouble::BadCode,
        (_, "invalid_fields") if has("email") => AccountTrouble::BadEmail,
        (_, "invalid_fields") if has("password") => AccountTrouble::WeakPassword,
        (_, "invalid_fields") if has("display_name") => AccountTrouble::BadName,
        (429, _) => AccountTrouble::Busy,
        (500.., _) => AccountTrouble::Offline,
        _ => AccountTrouble::Refused,
    }
}

/// The same for a deletion. Without a good answer nobody here knows whether they did it.
pub fn deletion_trouble(error: &ServicesError) -> AccountTrouble {
    match error {
        ServicesError::Refused { status: 401, .. } => AccountTrouble::DeleteOver,
        ServicesError::Refused {
            status: 400..=499, ..
        } => AccountTrouble::DeleteRefused,
        _ => AccountTrouble::DeleteUnsure,
    }
}

/// The day of a time in Unix seconds.
pub fn day(unix_secs: u64) -> String {
    let secs = i64::try_from(unix_secs).ok();
    let time = secs.and_then(|it| OffsetDateTime::from_unix_timestamp(it).ok());
    time.map_or_else(String::new, |it| {
        format!("{} {} {}", it.day(), it.month(), it.year())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_answer_has_one_sentence() {
        let refused = |status, code: &str, fields: &[&str]| ServicesError::Refused {
            status,
            code: code.to_owned(),
            fields: fields.iter().map(|it| (*it).to_owned()).collect(),
            retry_after: None,
        };
        for (error, expected) in [
            (
                refused(401, "invalid_credentials", &[]),
                AccountTrouble::Wrong,
            ),
            (refused(400, "invalid_secret", &[]), AccountTrouble::BadCode),
            (
                refused(422, "invalid_fields", &["email", "password"]),
                AccountTrouble::BadEmail,
            ),
            (
                refused(422, "invalid_fields", &["password"]),
                AccountTrouble::WeakPassword,
            ),
            (
                refused(422, "invalid_fields", &["display_name"]),
                AccountTrouble::BadName,
            ),
            (refused(422, "invalid_fields", &[]), AccountTrouble::Refused),
            (refused(429, "rate_limited", &[]), AccountTrouble::Busy),
            (refused(503, "", &[]), AccountTrouble::Offline),
            (
                ServicesError::Unreachable(String::new()),
                AccountTrouble::Offline,
            ),
            (ServicesError::Address, AccountTrouble::Refused),
        ] {
            assert_eq!(trouble(&error), expected, "{error}");
        }
    }

    #[test]
    fn a_deletion_without_a_good_answer_is_not_called_undone() {
        let refused = |status| ServicesError::Refused {
            status,
            code: String::new(),
            fields: Vec::new(),
            retry_after: None,
        };
        for (error, expected) in [
            (refused(401), AccountTrouble::DeleteOver),
            (refused(429), AccountTrouble::DeleteRefused),
            (refused(503), AccountTrouble::DeleteUnsure),
            (ServicesError::Answer, AccountTrouble::DeleteUnsure),
            (
                ServicesError::Unreachable(String::new()),
                AccountTrouble::DeleteUnsure,
            ),
        ] {
            assert_eq!(deletion_trouble(&error), expected, "{error}");
        }
    }

    #[test]
    fn a_day_is_written_out() {
        assert_eq!(day(1_800_576_000), "22 January 2027");
        assert_eq!(day(u64::MAX), "");
    }
}
