//! Regex-free PII and secret scrubber.
//!
//! Masks emails, phone numbers, payment card numbers (Luhn-checked), Korean resident
//! registration numbers, JWTs, bearer/API tokens, and secret-bearing `key=value` pairs
//! (query strings, JSON, `password: ...` free text). Every pass is linear and allocation
//! light so it can run on every event written to the vault.

use serde::{Deserialize, Serialize};

pub const REDACTED: &str = "[REDACTED]";
pub const REDACTED_EMAIL: &str = "[REDACTED_EMAIL]";
pub const REDACTED_PHONE: &str = "[REDACTED_PHONE]";
pub const REDACTED_CARD: &str = "[REDACTED_CARD]";
pub const REDACTED_NATIONAL_ID: &str = "[REDACTED_NATIONAL_ID]";
pub const REDACTED_JWT: &str = "[REDACTED_JWT]";
pub const REDACTED_TOKEN: &str = "[REDACTED_TOKEN]";

/// Kind of sensitive value found by the scrubber.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[serde(rename_all = "snake_case")]
pub enum PiiKind {
    Email,
    Phone,
    CardNumber,
    NationalId,
    Jwt,
    ApiToken,
    BearerToken,
    /// Secret query-string or `key=value` / `key: value` credential pair.
    SecretParam,
}

/// Result of a scrub pass: the masked text plus what was found (deduplicated, sorted).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct ScrubReport {
    pub text: String,
    pub findings: Vec<PiiKind>,
}

impl ScrubReport {
    pub fn is_clean(&self) -> bool {
        self.findings.is_empty()
    }
}

/// Parameter names whose values are always secret, in any context.
const SECRET_KEYS: &[&str] = &[
    "password",
    "passwd",
    "pwd",
    "pw",
    "passcode",
    "passphrase",
    "secret",
    "client_secret",
    "token",
    "access_token",
    "refresh_token",
    "id_token",
    "auth_token",
    "session_token",
    "csrf_token",
    "authorization",
    "api_key",
    "apikey",
    "api-key",
    "x-api-key",
    "private_key",
    "secret_key",
    "access_key",
    "otp",
    "pin",
    "cvc",
    "cvv",
    "credential",
    "credentials",
    "비밀번호",
    "암호",
    "토큰",
    "인증번호",
    "인증코드",
];

/// Names that are only secret inside a URL query string (`?key=...&sig=...`).
const QUERY_ONLY_KEYS: &[&str] = &[
    "key",
    "auth",
    "code",
    "sig",
    "signature",
    "session",
    "sessionid",
    "session_id",
    "sid",
    "jsessionid",
    "phpsessid",
    "x-amz-signature",
    "x-amz-credential",
    "x-amz-security-token",
];

const TOKEN_PREFIXES: &[&str] = &[
    "sk_live_",
    "sk_test_",
    "pk_live_",
    "rk_live_",
    "whsec_",
    "ghp_",
    "gho_",
    "ghu_",
    "ghs_",
    "ghr_",
    "github_pat_",
    "glpat-",
    "xoxb-",
    "xoxp-",
    "xoxa-",
    "xapp-",
    "sk-ant-",
    "sk-proj-",
    "AKIA",
    "ASIA",
    "AIza",
    "ya29.",
    "hf_",
    "npm_",
];

/// Masks every sensitive value in `text`.
pub fn scrub_text(text: &str) -> String {
    scrub_with_report(text).text
}

/// True when `text` contains anything the scrubber would mask.
pub fn contains_sensitive(text: &str) -> bool {
    !scrub_with_report(text).is_clean()
}

/// Masks every sensitive value in `text` and reports what was found.
pub fn scrub_with_report(text: &str) -> ScrubReport {
    let mut findings = Vec::new();
    let mut out = scrub_secret_params(text, &mut findings);
    out = scrub_bearer(&out, &mut findings);
    out = scrub_emails(&out, &mut findings);
    out = scrub_tokens(&out, &mut findings);
    out = scrub_numbers(&out, &mut findings);
    findings.sort();
    findings.dedup();
    ScrubReport {
        text: out,
        findings,
    }
}

/// Masks secret query parameters and the userinfo of a URL; leaves the rest intact.
pub fn scrub_url(raw: &str) -> String {
    let mut s = raw.to_string();
    if let Some(scheme_end) = s.find("://") {
        let auth_start = scheme_end + 3;
        let auth_end = s[auth_start..]
            .find(['/', '?', '#'])
            .map(|i| auth_start + i)
            .unwrap_or(s.len());
        if let Some(at) = s[auth_start..auth_end].rfind('@') {
            s.replace_range(auth_start..auth_start + at, REDACTED);
        }
    }
    scrub_text(&s)
}

fn is_secret_key(key: &str, in_query: bool) -> bool {
    let lower = key.to_lowercase();
    SECRET_KEYS.contains(&lower.as_str())
        || (in_query && QUERY_ONLY_KEYS.contains(&lower.as_str()))
        || lower.ends_with("_token")
        || lower.ends_with("_secret")
        || lower.ends_with("_password")
        || lower.ends_with("apikey")
        || lower.ends_with("api_key")
}

fn is_key_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '-'
}

fn already_redacted(chars: &[char], at: usize) -> bool {
    chars.get(at) == Some(&'[')
        && chars[at..].iter().take(9).collect::<String>().as_str() == "[REDACTED"
}

/// `password=...`, `?token=...&`, `"api_key": "..."`, `비밀번호: ...`.
fn scrub_secret_params(text: &str, findings: &mut Vec<PiiKind>) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < chars.len() {
        if !is_key_char(chars[i]) || (i > 0 && is_key_char(chars[i - 1])) {
            out.push(chars[i]);
            i += 1;
            continue;
        }
        // Read a key token.
        let start = i;
        let mut j = i;
        while j < chars.len() && is_key_char(chars[j]) {
            j += 1;
        }
        let key: String = chars[start..j].iter().collect();
        let in_query = start > 0 && matches!(chars[start - 1], '?' | '&' | ';');
        let mut k = j;
        // Closing quote of a JSON key.
        if k < chars.len() && matches!(chars[k], '"' | '\'') {
            k += 1;
        }
        while k < chars.len() && chars[k] == ' ' && !in_query {
            k += 1;
        }
        let sep_ok = k < chars.len()
            && (chars[k] == '=' || (!in_query && (chars[k] == ':' || chars[k] == '：')));
        // `https://` must never be treated as `https: //...`.
        let is_scheme = chars[k..].starts_with(&[':', '/', '/']);
        if !sep_ok || is_scheme || !is_secret_key(&key, in_query) {
            out.extend(&chars[start..j]);
            i = j;
            continue;
        }
        k += 1;
        let mut v = k;
        if !in_query {
            while v < chars.len() && chars[v] == ' ' {
                v += 1;
            }
        }
        let (value_start, value_end, resume) = if v < chars.len() && matches!(chars[v], '"' | '\'')
        {
            let q = chars[v];
            let mut e = v + 1;
            while e < chars.len() && chars[e] != q {
                e += 1;
            }
            (v + 1, e, e)
        } else {
            let mut e = v;
            while e < chars.len()
                && !chars[e].is_whitespace()
                && !matches!(
                    chars[e],
                    '&' | '#' | '"' | '\'' | ',' | ';' | '}' | ')' | '<'
                )
            {
                e += 1;
            }
            // `Authorization: Bearer <token>` hides the scheme and the token together.
            let word: String = chars[v..e].iter().collect::<String>().to_lowercase();
            if matches!(word.as_str(), "bearer" | "basic" | "token") && chars.get(e) == Some(&' ') {
                e += 1;
                while e < chars.len() && !chars[e].is_whitespace() {
                    e += 1;
                }
            }
            (v, e, e)
        };
        if value_end <= value_start || already_redacted(&chars, value_start) {
            out.extend(&chars[start..resume.min(chars.len())]);
            i = resume.min(chars.len());
            continue;
        }
        findings.push(PiiKind::SecretParam);
        out.extend(&chars[start..value_start]);
        out.push_str(REDACTED);
        i = value_end;
    }
    out
}

fn scrub_bearer(text: &str, findings: &mut Vec<PiiKind>) -> String {
    let words: Vec<&str> = text.split(' ').collect();
    let mut out: Vec<String> = Vec::with_capacity(words.len());
    let mut redact_next = false;
    for w in words {
        if redact_next && w.len() >= 8 && !w.starts_with("[REDACTED") {
            findings.push(PiiKind::BearerToken);
            out.push(REDACTED_TOKEN.to_string());
            redact_next = false;
            continue;
        }
        redact_next = matches!(w.to_ascii_lowercase().as_str(), "bearer" | "basic");
        out.push(w.to_string());
    }
    out.join(" ")
}

/// Replaces maximal runs of `is_tok` chars using `f`; trailing `.` / `-` stay outside.
fn map_tokens(
    text: &str,
    is_tok: impl Fn(char) -> bool,
    mut f: impl FnMut(&str) -> Option<&'static str>,
) -> String {
    let mut out = String::with_capacity(text.len());
    let mut token = String::new();
    let mut flush = |token: &mut String, out: &mut String| {
        if token.is_empty() {
            return;
        }
        let core = token.trim_end_matches(['.', '-']);
        let tail = &token[core.len()..];
        match f(core) {
            Some(rep) if !core.is_empty() => {
                out.push_str(rep);
                out.push_str(tail);
            }
            _ => out.push_str(token),
        }
        token.clear();
    };
    for c in text.chars() {
        if is_tok(c) {
            token.push(c);
        } else {
            flush(&mut token, &mut out);
            out.push(c);
        }
    }
    flush(&mut token, &mut out);
    out
}

fn scrub_emails(text: &str, findings: &mut Vec<PiiKind>) -> String {
    map_tokens(
        text,
        |c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '%' | '+' | '-' | '@'),
        |tok| {
            is_email(tok).then(|| {
                findings.push(PiiKind::Email);
                REDACTED_EMAIL
            })
        },
    )
}

fn is_email(tok: &str) -> bool {
    let Some((local, domain)) = tok.split_once('@') else {
        return false;
    };
    if local.is_empty() || domain.contains('@') || !domain.contains('.') {
        return false;
    }
    let tld = domain.rsplit('.').next().unwrap_or("");
    tld.len() >= 2
        && tld.chars().all(|c| c.is_ascii_alphabetic())
        && domain
            .split('.')
            .all(|l| !l.is_empty() && l.chars().all(|c| c.is_ascii_alphanumeric() || c == '-'))
}

fn scrub_tokens(text: &str, findings: &mut Vec<PiiKind>) -> String {
    map_tokens(
        text,
        |c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | '=' | '/' | '+'),
        |tok| {
            if is_jwt(tok) {
                findings.push(PiiKind::Jwt);
                Some(REDACTED_JWT)
            } else if is_api_token(tok) {
                findings.push(PiiKind::ApiToken);
                Some(REDACTED_TOKEN)
            } else {
                None
            }
        },
    )
}

fn is_b64url(s: &str) -> bool {
    !s.is_empty()
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '='))
}

fn is_jwt(tok: &str) -> bool {
    let parts: Vec<&str> = tok.split('.').collect();
    parts.len() == 3
        && parts[0].starts_with("eyJ")
        && parts[0].len() >= 10
        && parts[1].len() >= 4
        && parts.iter().all(|p| is_b64url(p))
}

fn is_api_token(tok: &str) -> bool {
    // Path-like or URL-like tokens are not secrets by themselves.
    if tok.contains('/') && !tok.ends_with('=') && tok.len() < 40 {
        return false;
    }
    if TOKEN_PREFIXES
        .iter()
        .any(|p| tok.starts_with(p) && tok.len() >= p.len() + 8)
    {
        return true;
    }
    // Long, mixed letter+digit, symbol-light strings: hex digests, opaque tokens, keys.
    let core = tok.trim_end_matches('=');
    if core.len() < 32 || core.contains('.') {
        return false;
    }
    let alnum = core.chars().filter(|c| c.is_ascii_alphanumeric()).count();
    let has_digit = core.chars().any(|c| c.is_ascii_digit());
    let has_alpha = core.chars().any(|c| c.is_ascii_alphabetic());
    let words = core.split(['_', '-']).filter(|w| w.len() >= 3).count();
    has_digit && has_alpha && alnum * 10 >= core.len() * 9 && words <= 3
}

/// Cards, phones and national ids: digit groups joined by single separators.
fn scrub_numbers(text: &str, findings: &mut Vec<PiiKind>) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < chars.len() {
        let starts_run = (chars[i].is_ascii_digit()
            || (chars[i] == '+' && chars.get(i + 1).is_some_and(|c| c.is_ascii_digit()))
            || (chars[i] == '(' && chars.get(i + 1).is_some_and(|c| c.is_ascii_digit())))
            && (i == 0 || !chars[i - 1].is_ascii_alphanumeric());
        if !starts_run {
            out.push(chars[i]);
            i += 1;
            continue;
        }
        // Collect groups: digits separated by exactly one of ' ', '-', '.', '(', ')'.
        let mut groups: Vec<(usize, usize)> = Vec::new();
        let mut j = i;
        loop {
            let gs = j;
            while j < chars.len()
                && (chars[j].is_ascii_digit() || matches!(chars[j], '+' | '(' | ')'))
            {
                j += 1;
            }
            if j == gs {
                break;
            }
            groups.push((gs, j));
            if j + 1 < chars.len()
                && matches!(chars[j], ' ' | '-' | '.')
                && (chars[j + 1].is_ascii_digit() || chars[j + 1] == '(')
            {
                j += 1;
                continue;
            }
            break;
        }
        // A run glued to letters (e.g. "abc123", "v2") is an identifier, not a number.
        let run_end = groups.last().map(|g| g.1).unwrap_or(i + 1);
        if run_end < chars.len() && chars[run_end].is_alphabetic() {
            out.extend(&chars[i..run_end]);
            i = run_end;
            continue;
        }
        // Greedy longest match from each group.
        let mut g = 0;
        let mut cursor = i;
        while g < groups.len() {
            let mut matched = None;
            for end in (g..groups.len()).rev() {
                let span: String = chars[groups[g].0..groups[end].1].iter().collect();
                if let Some((kind, rep)) = classify_number(&span) {
                    matched = Some((end, kind, rep));
                    break;
                }
            }
            match matched {
                Some((end, kind, rep)) => {
                    out.extend(&chars[cursor..groups[g].0]);
                    out.push_str(rep);
                    findings.push(kind);
                    cursor = groups[end].1;
                    g = end + 1;
                }
                None => g += 1,
            }
        }
        out.extend(&chars[cursor..run_end]);
        i = run_end;
    }
    out
}

fn classify_number(span: &str) -> Option<(PiiKind, &'static str)> {
    let digits: String = span.chars().filter(|c| c.is_ascii_digit()).collect();
    let n = digits.len();
    let has_sep = span
        .chars()
        .any(|c| matches!(c, ' ' | '-' | '.' | '(' | ')'));
    // Korean resident registration number: YYMMDD-NNNNNNN.
    if let Some((a, b)) = span.split_once('-') {
        if a.len() == 6
            && b.len() == 7
            && a.chars().all(|c| c.is_ascii_digit())
            && b.chars().all(|c| c.is_ascii_digit())
            && matches!(b.as_bytes()[0], b'1'..=b'8')
        {
            return Some((PiiKind::NationalId, REDACTED_NATIONAL_ID));
        }
    }
    // Card networks start with 2-6 (Mastercard 2/5, Amex 3, Visa 4, Discover/UnionPay 6),
    // which also keeps 13-digit epoch-millisecond timestamps out.
    if (13..=19).contains(&n)
        && matches!(digits.as_bytes()[0], b'2'..=b'6')
        && luhn_valid(&digits)
        && !span.contains('.')
    {
        return Some((PiiKind::CardNumber, REDACTED_CARD));
    }
    let international = span.starts_with('+') && (9..=15).contains(&n);
    let kr_mobile = digits.starts_with("01") && (10..=11).contains(&n);
    let local_with_sep = digits.starts_with('0') && (9..=11).contains(&n) && has_sep;
    let kr_intl = digits.starts_with("82") && span.starts_with('+');
    if international || kr_mobile || local_with_sep || kr_intl {
        return Some((PiiKind::Phone, REDACTED_PHONE));
    }
    None
}

/// Luhn checksum over an ASCII digit string.
pub fn luhn_valid(digits: &str) -> bool {
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return false;
    }
    let sum: u32 = digits
        .bytes()
        .rev()
        .enumerate()
        .map(|(i, b)| {
            let d = (b - b'0') as u32;
            if i % 2 == 1 {
                let dd = d * 2;
                if dd > 9 {
                    dd - 9
                } else {
                    dd
                }
            } else {
                d
            }
        })
        .sum();
    sum.is_multiple_of(10)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(text: &str) -> Vec<PiiKind> {
        scrub_with_report(text).findings
    }

    #[test]
    fn masks_emails() {
        let r = scrub_with_report("mail alice.kim+work@corp.example.co.kr today.");
        assert_eq!(r.text, "mail [REDACTED_EMAIL] today.");
        assert_eq!(r.findings, vec![PiiKind::Email]);
        assert!(!contains_sensitive("user@localhost is not an address"));
    }

    #[test]
    fn masks_phones_kr_and_international() {
        for (input, expected) in [
            ("call 010-1234-5678 now", "call [REDACTED_PHONE] now"),
            ("call 01012345678", "call [REDACTED_PHONE]"),
            ("office 02-123-4567", "office [REDACTED_PHONE]"),
            ("intl +82 10 1234 5678", "intl [REDACTED_PHONE]"),
            ("us +1 (415) 555-0100", "us [REDACTED_PHONE]"),
        ] {
            assert_eq!(scrub_text(input), expected, "{input}");
        }
    }

    #[test]
    fn leaves_plain_numbers_dates_and_versions() {
        for input in [
            "2026-12-15T08:00:00Z",
            "order 1234567890 shipped",
            "v0.6.2 has 18 tools",
            "price 129,000 won",
            "build abc1234567890def",
            "https://example.com/watch?v=dQw4w9WgXcQ&t=42",
            "path /finance/2026/q4/report",
        ] {
            assert_eq!(scrub_text(input), input, "{input}");
        }
    }

    #[test]
    fn masks_luhn_valid_cards_only() {
        assert_eq!(
            scrub_text("card 4111 1111 1111 1111 exp"),
            "card [REDACTED_CARD] exp"
        );
        assert_eq!(
            scrub_text("card 4111-1111-1111-1111"),
            "card [REDACTED_CARD]"
        );
        assert_eq!(scrub_text("card 5500000000000004"), "card [REDACTED_CARD]");
        // Fails Luhn: left alone.
        assert_eq!(scrub_text("ref 4111111111111112"), "ref 4111111111111112");
        assert!(luhn_valid("79927398713"));
        assert!(!luhn_valid("79927398710"));
        assert!(!luhn_valid("12a4"));
    }

    #[test]
    fn masks_national_id() {
        assert_eq!(
            scrub_text("주민번호 900101-1234567 확인"),
            "주민번호 [REDACTED_NATIONAL_ID] 확인"
        );
    }

    #[test]
    fn masks_jwt_and_api_tokens() {
        let jwt = "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.dozjgNryP4J3jVmNHl0w5N_XgL0n3I9PlFUP0THsR8U";
        assert_eq!(
            scrub_text(&format!("jwt {jwt} end")),
            "jwt [REDACTED_JWT] end"
        );
        for tok in [
            "sk_live_51HxYzAbCdEfGh",
            "ghp_abcdefghijklmnopqrstuvwxyz0123456789",
            "AKIAIOSFODNN7EXAMPLE",
            "sk-ant-api03-abcdefgh1234",
            "3f786850e387550fdab836ed7e6dc881de23001b",
        ] {
            assert_eq!(scrub_text(tok), REDACTED_TOKEN, "{tok}");
        }
        assert_eq!(
            scrub_text("Authorization: Bearer abcdef123456"),
            "Authorization: [REDACTED]"
        );
        assert_eq!(
            scrub_text("send header Bearer abcdef123456 ok"),
            "send header Bearer [REDACTED_TOKEN] ok"
        );
    }

    #[test]
    fn masks_query_string_and_kv_secrets() {
        assert_eq!(
            scrub_text("https://api.example.com/v1?user=kim&access_token=abc123&sig=zz#frag"),
            "https://api.example.com/v1?user=kim&access_token=[REDACTED]&sig=[REDACTED]#frag"
        );
        assert_eq!(
            scrub_text("https://maps.example.com/js?key=AIzaSyA-123&callback=init"),
            "https://maps.example.com/js?key=[REDACTED]&callback=init"
        );
        assert_eq!(scrub_text("password: hunter2!"), "password: [REDACTED]");
        assert_eq!(scrub_text("비밀번호: 1q2w3e4r"), "비밀번호: [REDACTED]");
        assert_eq!(
            scrub_text(r#"{"api_key": "abc", "name": "x"}"#),
            r#"{"api_key": "[REDACTED]", "name": "x"}"#
        );
        // `key:` in free text is not a secret; `key=` only in a query string.
        assert_eq!(scrub_text("key: value"), "key: value");
        assert_eq!(kinds("pw=hunter2"), vec![PiiKind::SecretParam]);
    }

    #[test]
    fn scrub_is_idempotent() {
        let raw = "alice@example.com 010-1234-5678 token=abc https://x.example.com/?code=zz";
        let once = scrub_text(raw);
        assert_eq!(scrub_text(&once), once);
        assert!(!contains_sensitive(&once), "{once}");
    }

    #[test]
    fn scrub_url_masks_userinfo() {
        assert_eq!(
            scrub_url("https://bob:pa55@intranet.example.com/a?token=x"),
            "https://[REDACTED]@intranet.example.com/a?token=[REDACTED]"
        );
        assert_eq!(scrub_url("https://example.com/a"), "https://example.com/a");
    }
}
