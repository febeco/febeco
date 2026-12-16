//! Masking of passwords and secrets before anything is logged, stored or shown.

use febeco_vault::scrub_text;

/// Fixed-width mask: never reveals the length of the secret.
pub const PASSWORD_MASK: &str = "[REDACTED_PASSWORD]";

const PASSWORD_FIELD_TYPES: &[&str] = &[
    "password",
    "current-password",
    "new-password",
    "one-time-code",
    "otp",
    "pin",
    "cc-csc",
    "cc-number",
    "secret",
];

const PASSWORD_LABEL_HINTS: &[&str] = &[
    "password",
    "passwd",
    "passcode",
    "passphrase",
    "pin",
    "otp",
    "cvc",
    "cvv",
    "security code",
    "secret",
    "api key",
    "api_key",
    "apikey",
    "token",
    "비밀번호",
    "암호",
    "인증번호",
    "보안카드",
    "보안 코드",
    "보안코드",
    "otp번호",
];

/// Masks a value completely, regardless of its content.
pub fn mask_password(_value: &str) -> String {
    PASSWORD_MASK.to_string()
}

/// True when the field type or the element label marks a credential input.
pub(crate) fn is_credential_field(field_type: Option<&str>, label: Option<&str>) -> bool {
    if field_type
        .map(|t| t.trim().to_ascii_lowercase())
        .is_some_and(|t| PASSWORD_FIELD_TYPES.contains(&t.as_str()))
    {
        return true;
    }
    let Some(label) = label else { return false };
    let label = label.to_lowercase();
    PASSWORD_LABEL_HINTS.iter().any(|hint| {
        if hint.is_ascii() {
            crate::firewall::contains_word_phrase(&label, hint)
        } else {
            label.contains(hint)
        }
    })
}

/// Masks text about to be typed: whole value for credential fields, PII/secret scrubbing
/// (emails, phones, cards, tokens, JWTs, `key=value` secrets) for everything else.
pub fn mask_input(text: &str, field_type: Option<&str>, label: Option<&str>) -> String {
    if is_credential_field(field_type, label) {
        mask_password(text)
    } else {
        scrub_text(text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn credential_fields_are_fully_masked() {
        assert_eq!(mask_input("hunter2", Some("password"), None), PASSWORD_MASK);
        assert_eq!(mask_input("123456", None, Some("OTP 입력")), PASSWORD_MASK);
        assert_eq!(
            mask_input("abc", None, Some("비밀번호 확인")),
            PASSWORD_MASK
        );
        assert_eq!(
            mask_input("x", Some("CURRENT-PASSWORD"), None),
            PASSWORD_MASK
        );
        assert_eq!(mask_password("a much longer secret"), PASSWORD_MASK);
    }

    #[test]
    fn other_fields_are_scrubbed_not_erased() {
        assert_eq!(
            mask_input("hi alice@example.com", Some("text"), Some("Message")),
            "hi [REDACTED_EMAIL]"
        );
        assert_eq!(mask_input("hello", None, Some("Spinner")), "hello");
        assert_eq!(mask_input("hello", None, Some("Shopping")), "hello");
    }
}
