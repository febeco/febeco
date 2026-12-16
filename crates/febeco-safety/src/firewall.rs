//! Rule-based risk classification.

use febeco_contracts::context_vault::FirewallDecision;
use febeco_vault::{scrub_url, scrub_with_report, PiiKind};
use serde::{Deserialize, Serialize};
use url::Url;

use crate::mask::{is_credential_field, mask_input};

/// Outcome of the firewall. Ordered: `Safe < RequireApproval < Block`.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[serde(rename_all = "snake_case")]
pub enum RiskLevel {
    Safe,
    RequireApproval,
    Block,
}

/// Why an action is risky.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[serde(rename_all = "snake_case")]
pub enum RiskCategory {
    Payment,
    MoneyTransfer,
    CredentialEntry,
    ExternalSend,
    Deletion,
    AccountDeletion,
    SensitiveDomain,
    SecretExposure,
    PersonalData,
    InsecureTransport,
    DangerousScheme,
    LocalFileAccess,
    BlockedDomain,
}

/// One matched rule.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RiskFinding {
    pub category: RiskCategory,
    pub level: RiskLevel,
    pub reason: String,
}

/// What the agent is about to do. Every field is optional; more context, better verdicts.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct ActionContext {
    /// Page URL the action happens on (or the navigation target).
    #[serde(default)]
    pub url: Option<String>,
    /// Action kind: `navigate`, `click`, `type`, `press`, `submit`, `send_mail`, `deploy`, ...
    #[serde(default)]
    pub action: Option<String>,
    /// Accessible name, label, button text or selector of the target element.
    #[serde(default)]
    pub target: Option<String>,
    /// Text being typed, sent or submitted.
    #[serde(default)]
    pub text: Option<String>,
    /// HTML input type or autocomplete token (`password`, `one-time-code`, `cc-number`, ...).
    #[serde(default)]
    pub field_type: Option<String>,
}

/// Classification result. Contains masked data only.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FirewallVerdict {
    pub level: RiskLevel,
    pub categories: Vec<RiskCategory>,
    pub findings: Vec<RiskFinding>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub masked_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub masked_target: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub masked_text: Option<String>,
    /// Stable id of the action (action, host, path, target, field type). Never derived
    /// from the typed text, so it cannot leak a password.
    pub fingerprint: String,
}

impl FirewallVerdict {
    pub fn is_safe(&self) -> bool {
        self.level == RiskLevel::Safe
    }

    pub fn requires_approval(&self) -> bool {
        self.level == RiskLevel::RequireApproval
    }

    pub fn is_blocked(&self) -> bool {
        self.level == RiskLevel::Block
    }

    /// The `delegation_events.firewall_decision` known before any human is involved:
    /// `auto_allowed` for safe actions; `None` while a human still has to decide (or
    /// the action is blocked and must never run).
    pub fn initial_decision(&self) -> Option<FirewallDecision> {
        self.is_safe().then_some(FirewallDecision::AutoAllowed)
    }

    /// One line for logs, badges and approval prompts.
    pub fn summary(&self) -> String {
        let reasons: Vec<&str> = self
            .findings
            .iter()
            .filter(|f| f.level > RiskLevel::Safe)
            .map(|f| f.reason.as_str())
            .collect();
        let level = match self.level {
            RiskLevel::Safe => "safe",
            RiskLevel::RequireApproval => "approval required",
            RiskLevel::Block => "blocked",
        };
        if reasons.is_empty() {
            level.to_string()
        } else {
            format!("{level}: {}", reasons.join("; "))
        }
    }
}

/// Domain lists. Matching is by label suffix: `go.kr` matches `www.gov24.go.kr`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FirewallPolicy {
    /// Banks, card issuers, brokers, payment gateways, government portals.
    pub sensitive_domains: Vec<String>,
    /// Never automated.
    pub blocked_domains: Vec<String>,
    /// Block credentials / secrets typed on plain-HTTP pages (default true).
    pub block_secrets_over_http: bool,
    /// Block irreversible account deletion / membership termination (default true).
    pub block_account_deletion: bool,
}

const DEFAULT_SENSITIVE_DOMAINS: &[&str] = &[
    // Government (정부24 = gov.kr, every *.go.kr, public insurers) and generic gov TLDs.
    "gov.kr",
    "go.kr",
    "nhis.or.kr",
    "nps.or.kr",
    "gov",
    "gov.uk",
    // Korean banks.
    "kbstar.com",
    "shinhan.com",
    "wooribank.com",
    "hanabank.com",
    "kebhana.com",
    "ibk.co.kr",
    "nonghyup.com",
    "kdb.co.kr",
    "kakaobank.com",
    "tossbank.com",
    "kbank.com",
    "standardchartered.co.kr",
    "citibank.co.kr",
    "busanbank.co.kr",
    "knbank.co.kr",
    "imbank.co.kr",
    "dgb.co.kr",
    "kjbank.com",
    "jbbank.co.kr",
    "suhyup-bank.com",
    "kfcc.co.kr",
    "cu.co.kr",
    // Card issuers and brokers.
    "kbcard.com",
    "shinhancard.com",
    "samsungcard.com",
    "hyundaicard.com",
    "lottecard.co.kr",
    "bccard.com",
    "hanacard.co.kr",
    "wooricard.com",
    "nhcard.co.kr",
    "samsungpop.com",
    "miraeasset.com",
    "kiwoom.com",
    "truefriend.com",
    "nhqv.com",
    // Payment gateways and wallets.
    "toss.im",
    "tosspayments.com",
    "kakaopay.com",
    "pay.naver.com",
    "payco.com",
    "inicis.com",
    "kcp.co.kr",
    "nicepay.co.kr",
    "danalpay.com",
    "paypal.com",
    "checkout.stripe.com",
    "pay.google.com",
    "wise.com",
    "venmo.com",
];

impl Default for FirewallPolicy {
    fn default() -> Self {
        Self {
            sensitive_domains: DEFAULT_SENSITIVE_DOMAINS
                .iter()
                .map(|d| d.to_string())
                .collect(),
            blocked_domains: Vec::new(),
            block_secrets_over_http: true,
            block_account_deletion: true,
        }
    }
}

impl FirewallPolicy {
    pub fn is_sensitive_host(&self, host: &str) -> bool {
        host_matches(host, &self.sensitive_domains)
    }

    pub fn is_blocked_host(&self, host: &str) -> bool {
        host_matches(host, &self.blocked_domains)
    }
}

fn host_matches(host: &str, domains: &[String]) -> bool {
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    domains.iter().any(|d| {
        let d = d
            .trim()
            .trim_start_matches("*.")
            .trim_matches('.')
            .to_ascii_lowercase();
        !d.is_empty() && (host == d || host.ends_with(&format!(".{d}")))
    })
}

/// Keyword rule: English entries match whole words/phrases, others match substrings.
struct Rule {
    category: RiskCategory,
    reason: &'static str,
    keywords: &'static [&'static str],
}

const ACCOUNT_DELETION: Rule = Rule {
    category: RiskCategory::AccountDeletion,
    reason: "deletes or terminates an account",
    keywords: &[
        "delete account",
        "delete my account",
        "close account",
        "close my account",
        "deactivate account",
        "terminate account",
        "cancel membership",
        "delete_account",
        "회원탈퇴",
        "회원 탈퇴",
        "탈퇴",
        "계정 삭제",
        "계정삭제",
        "계좌 해지",
        "계좌해지",
    ],
};

const MUTATING_RULES: &[Rule] = &[
    Rule {
        category: RiskCategory::Payment,
        reason: "pays or purchases",
        keywords: &[
            "pay",
            "pay now",
            "payment",
            "checkout",
            "check out",
            "purchase",
            "buy",
            "buy now",
            "place order",
            "submit order",
            "confirm order",
            "complete order",
            "order now",
            "add payment method",
            "top up",
            "결제",
            "구매",
            "주문하기",
            "주문 완료",
            "주문완료",
            "충전",
            "납부",
        ],
    },
    Rule {
        category: RiskCategory::MoneyTransfer,
        reason: "moves money",
        keywords: &[
            "transfer",
            "wire",
            "send money",
            "remit",
            "remittance",
            "withdraw",
            "withdrawal",
            "송금",
            "이체",
            "출금",
            "보내기 금액",
        ],
    },
    Rule {
        category: RiskCategory::ExternalSend,
        reason: "sends or publishes data outside the browser",
        keywords: &[
            "send",
            "send email",
            "send_mail",
            "send_email",
            "reply all",
            "forward",
            "post",
            "publish",
            "tweet",
            "share",
            "upload",
            "deploy",
            "release",
            "push",
            "submit review",
            "전송",
            "보내기",
            "발송",
            "게시",
            "배포",
            "업로드",
            "공유",
            "올리기",
            "답장",
        ],
    },
    Rule {
        category: RiskCategory::Deletion,
        reason: "deletes data",
        keywords: &[
            "delete",
            "remove",
            "erase",
            "wipe",
            "destroy",
            "purge",
            "empty trash",
            "drop",
            "삭제",
            "지우기",
            "영구삭제",
            "휴지통 비우기",
            "해지",
        ],
    },
];

const NAV_PATH_RULES: &[(RiskCategory, &str, &[&str])] = &[
    (
        RiskCategory::Deletion,
        "navigation URL triggers deletion",
        &["delete", "remove", "destroy", "unsubscribe"],
    ),
    (
        RiskCategory::Payment,
        "navigation URL starts a payment",
        &["checkout", "pay", "payment", "purchase"],
    ),
    (
        RiskCategory::MoneyTransfer,
        "navigation URL starts a transfer",
        &["transfer", "withdraw", "remit"],
    ),
];

const READ_ONLY_ACTIONS: &[&str] = &[
    "navigate",
    "open",
    "goto",
    "read",
    "snapshot",
    "screenshot",
    "grep",
    "wait",
    "scroll",
    "hover",
    "focus",
    "view",
    "get",
    "pdf",
    "tabs",
    "proactive_inspect",
];

/// Lower-cased alphanumeric words (Unicode-aware; `_` and `-` split words).
fn words(s: &str) -> Vec<String> {
    s.split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_lowercase)
        .collect()
}

/// Whole-word phrase match on an already lower-cased haystack.
pub(crate) fn contains_word_phrase(haystack: &str, phrase: &str) -> bool {
    let hay = words(haystack);
    let needle = words(phrase);
    !needle.is_empty() && hay.windows(needle.len()).any(|w| w == needle.as_slice())
}

fn keyword_hit(haystack_lower: &str, keywords: &[&str]) -> Option<String> {
    keywords
        .iter()
        .find(|k| {
            if k.is_ascii() {
                contains_word_phrase(haystack_lower, k)
            } else {
                haystack_lower.contains(*k)
            }
        })
        .map(|k| k.to_string())
}

struct ParsedUrl {
    scheme: String,
    host: Option<String>,
    path: String,
}

fn parse_url(raw: &str) -> Option<ParsedUrl> {
    let raw = raw.trim();
    if raw.is_empty() {
        return None;
    }
    let parsed = Url::parse(raw).or_else(|_| Url::parse(&format!("https://{raw}")));
    match parsed {
        Ok(u) => Some(ParsedUrl {
            scheme: u.scheme().to_ascii_lowercase(),
            host: u.host_str().map(|h| h.to_ascii_lowercase()),
            path: u.path().to_string(),
        }),
        Err(_) => {
            let scheme = raw.split(':').next().unwrap_or("").to_ascii_lowercase();
            Some(ParsedUrl {
                scheme,
                host: None,
                path: String::new(),
            })
        }
    }
}

fn is_loopback(host: &str) -> bool {
    host == "localhost"
        || host.ends_with(".localhost")
        || host.starts_with("127.")
        || host == "[::1]"
        || host == "::1"
}

fn fnv1a_64(parts: &[&str]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for part in parts {
        for b in part.bytes().chain(std::iter::once(0x1f)) {
            hash ^= u64::from(b);
            hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
        }
    }
    hash
}

/// The Action Firewall, configured by a [`FirewallPolicy`].
#[derive(Debug, Clone, Default)]
pub struct ActionFirewall {
    pub policy: FirewallPolicy,
}

/// Classifies with the default policy.
pub fn classify(ctx: &ActionContext) -> FirewallVerdict {
    ActionFirewall::default().classify(ctx)
}

impl ActionFirewall {
    pub fn new(policy: FirewallPolicy) -> Self {
        Self { policy }
    }

    pub fn classify(&self, ctx: &ActionContext) -> FirewallVerdict {
        let mut findings: Vec<RiskFinding> = Vec::new();
        let mut add = |category, level, reason: String| {
            findings.push(RiskFinding {
                category,
                level,
                reason,
            })
        };

        let action = ctx
            .action
            .as_deref()
            .map(|a| a.trim().to_ascii_lowercase())
            .filter(|a| !a.is_empty());
        let has_text = ctx.text.as_deref().is_some_and(|t| !t.is_empty());
        let read_only = !has_text
            && action
                .as_deref()
                .is_some_and(|a| READ_ONLY_ACTIONS.contains(&a));
        let is_navigation = matches!(action.as_deref(), Some("navigate" | "open" | "goto"));
        let parsed = ctx.url.as_deref().and_then(parse_url);
        let host = parsed.as_ref().and_then(|p| p.host.clone());

        // URL-level rules.
        if let Some(p) = &parsed {
            match p.scheme.as_str() {
                "javascript" | "data" | "vbscript" => add(
                    RiskCategory::DangerousScheme,
                    RiskLevel::Block,
                    format!("{}: URLs can run arbitrary code", p.scheme),
                ),
                "file" => add(
                    RiskCategory::LocalFileAccess,
                    RiskLevel::RequireApproval,
                    "reads local files".into(),
                ),
                _ => {}
            }
            if let Some(h) = &host {
                if self.policy.is_blocked_host(h) {
                    add(
                        RiskCategory::BlockedDomain,
                        RiskLevel::Block,
                        format!("{h} is on the blocked list"),
                    );
                }
                if self.policy.is_sensitive_host(h) {
                    let (level, reason) = if read_only {
                        (
                            RiskLevel::Safe,
                            format!("{h} is a sensitive domain (read only)"),
                        )
                    } else {
                        (
                            RiskLevel::RequireApproval,
                            format!("acts on sensitive domain {h}"),
                        )
                    };
                    add(RiskCategory::SensitiveDomain, level, reason);
                }
            }
            if is_navigation {
                let path = p.path.to_lowercase();
                for (category, reason, keys) in NAV_PATH_RULES {
                    if keyword_hit(&path, keys).is_some() {
                        add(*category, RiskLevel::RequireApproval, reason.to_string());
                    }
                }
            }
        }

        // Action / label keyword rules (only for actions that change something).
        if !read_only {
            let haystack = format!(
                "{} {}",
                action.as_deref().unwrap_or(""),
                ctx.target.as_deref().unwrap_or("")
            )
            .to_lowercase();
            if let Some(k) = keyword_hit(&haystack, ACCOUNT_DELETION.keywords) {
                let level = if self.policy.block_account_deletion {
                    RiskLevel::Block
                } else {
                    RiskLevel::RequireApproval
                };
                add(
                    ACCOUNT_DELETION.category,
                    level,
                    format!("{} ('{k}')", ACCOUNT_DELETION.reason),
                );
            }
            for rule in MUTATING_RULES {
                if let Some(k) = keyword_hit(&haystack, rule.keywords) {
                    add(
                        rule.category,
                        RiskLevel::RequireApproval,
                        format!("{} ('{k}')", rule.reason),
                    );
                }
            }
        }

        // Typed-text rules.
        let credential = is_credential_field(ctx.field_type.as_deref(), ctx.target.as_deref());
        let insecure = parsed
            .as_ref()
            .is_some_and(|p| p.scheme == "http" && !host.as_deref().is_some_and(is_loopback));
        let mut secret_typed = false;
        if credential && (has_text || matches!(action.as_deref(), Some("type" | "fill"))) {
            secret_typed = true;
            add(
                RiskCategory::CredentialEntry,
                RiskLevel::RequireApproval,
                "enters a password, PIN, OTP or key".into(),
            );
        }
        if let Some(text) = ctx.text.as_deref().filter(|t| !t.is_empty()) {
            let report = scrub_with_report(text);
            for kind in &report.findings {
                let (category, level, reason) = match kind {
                    PiiKind::CardNumber => (
                        RiskCategory::SecretExposure,
                        RiskLevel::RequireApproval,
                        "types a payment card number",
                    ),
                    PiiKind::NationalId => (
                        RiskCategory::SecretExposure,
                        RiskLevel::RequireApproval,
                        "types a resident registration number",
                    ),
                    PiiKind::Jwt
                    | PiiKind::ApiToken
                    | PiiKind::BearerToken
                    | PiiKind::SecretParam => (
                        RiskCategory::SecretExposure,
                        RiskLevel::RequireApproval,
                        "types a token, key or password",
                    ),
                    PiiKind::Email | PiiKind::Phone => (
                        RiskCategory::PersonalData,
                        RiskLevel::Safe,
                        "types contact details (masked in logs)",
                    ),
                };
                if category == RiskCategory::SecretExposure {
                    secret_typed = true;
                }
                add(category, level, reason.into());
            }
        }
        if secret_typed && insecure && self.policy.block_secrets_over_http {
            add(
                RiskCategory::InsecureTransport,
                RiskLevel::Block,
                "sends a secret over unencrypted http".into(),
            );
        }

        findings.sort_by(|a, b| b.level.cmp(&a.level).then(a.category.cmp(&b.category)));
        findings.dedup_by(|a, b| a.category == b.category && a.reason == b.reason);
        let level = findings
            .iter()
            .map(|f| f.level)
            .max()
            .unwrap_or(RiskLevel::Safe);
        let mut categories: Vec<RiskCategory> = findings
            .iter()
            .filter(|f| f.level > RiskLevel::Safe)
            .map(|f| f.category)
            .collect();
        categories.sort();
        categories.dedup();

        let path = parsed.as_ref().map(|p| p.path.as_str()).unwrap_or("");
        let fingerprint = format!(
            "act_{:016x}",
            fnv1a_64(&[
                action.as_deref().unwrap_or(""),
                host.as_deref().unwrap_or(""),
                path,
                &ctx.target.as_deref().unwrap_or("").trim().to_lowercase(),
                &ctx.field_type
                    .as_deref()
                    .unwrap_or("")
                    .trim()
                    .to_ascii_lowercase(),
            ])
        );

        FirewallVerdict {
            level,
            categories,
            findings,
            host,
            masked_url: ctx.url.as_deref().map(scrub_url),
            masked_target: ctx.target.as_deref().map(febeco_vault::scrub_text),
            masked_text: ctx
                .text
                .as_deref()
                .map(|t| mask_input(t, ctx.field_type.as_deref(), ctx.target.as_deref())),
            fingerprint,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx(url: &str, action: &str, target: &str, text: Option<&str>) -> ActionContext {
        ActionContext {
            url: (!url.is_empty()).then(|| url.into()),
            action: (!action.is_empty()).then(|| action.into()),
            target: (!target.is_empty()).then(|| target.into()),
            text: text.map(str::to_string),
            field_type: None,
        }
    }

    fn level(c: &ActionContext) -> RiskLevel {
        classify(c).level
    }

    #[test]
    fn plain_browsing_is_safe() {
        for c in [
            ctx("https://news.example.com/a", "navigate", "", None),
            ctx("https://news.example.com/a", "click", "Next page", None),
            ctx(
                "https://www.youtube.com/watch?v=1",
                "click",
                "Play (k)",
                None,
            ),
            ctx("https://example.com", "type", "Search", Some("rust async")),
            ctx("https://example.com", "scroll", "", None),
            ctx(
                "https://display.example.com/replay",
                "click",
                "Display settings",
                None,
            ),
        ] {
            let v = classify(&c);
            assert_eq!(v.level, RiskLevel::Safe, "{c:?} -> {:?}", v.findings);
            assert_eq!(v.initial_decision(), Some(FirewallDecision::AutoAllowed));
            assert!(v.categories.is_empty());
        }
    }

    #[test]
    fn payments_and_transfers_need_approval() {
        for (c, cat) in [
            (
                ctx(
                    "https://shop.example.com/cart",
                    "click",
                    "Place order",
                    None,
                ),
                RiskCategory::Payment,
            ),
            (
                ctx("https://shop.example.com", "click", "Buy now", None),
                RiskCategory::Payment,
            ),
            (
                ctx("https://shop.example.co.kr", "click", "결제하기", None),
                RiskCategory::Payment,
            ),
            (
                ctx("https://m.example.com", "click", "계좌이체", None),
                RiskCategory::MoneyTransfer,
            ),
            (
                ctx("https://app.example.com", "click", "Send money", None),
                RiskCategory::MoneyTransfer,
            ),
            (
                ctx("https://shop.example.com/checkout", "navigate", "", None),
                RiskCategory::Payment,
            ),
        ] {
            let v = classify(&c);
            assert_eq!(v.level, RiskLevel::RequireApproval, "{c:?}");
            assert!(v.categories.contains(&cat), "{c:?} -> {:?}", v.categories);
            assert_eq!(v.initial_decision(), None);
        }
    }

    #[test]
    fn external_send_and_deletion_need_approval() {
        for (c, cat) in [
            (
                ctx("https://mail.example.com", "click", "Send", None),
                RiskCategory::ExternalSend,
            ),
            (
                ctx("https://mail.example.com", "send_email", "", None),
                RiskCategory::ExternalSend,
            ),
            (
                ctx("https://cafe.example.com", "click", "게시하기", None),
                RiskCategory::ExternalSend,
            ),
            (
                ctx(
                    "https://ci.example.com",
                    "click",
                    "Deploy to production",
                    None,
                ),
                RiskCategory::ExternalSend,
            ),
            (
                ctx("https://drive.example.com", "click", "Delete forever", None),
                RiskCategory::Deletion,
            ),
            (
                ctx("https://drive.example.com", "click", "파일 삭제", None),
                RiskCategory::Deletion,
            ),
            (
                ctx(
                    "https://app.example.com/items/9/delete",
                    "navigate",
                    "",
                    None,
                ),
                RiskCategory::Deletion,
            ),
        ] {
            let v = classify(&c);
            assert_eq!(v.level, RiskLevel::RequireApproval, "{c:?}");
            assert!(v.categories.contains(&cat), "{c:?} -> {:?}", v.categories);
        }
    }

    #[test]
    fn account_deletion_is_blocked_unless_policy_allows() {
        let c = ctx(
            "https://www.example.com/settings",
            "click",
            "회원탈퇴",
            None,
        );
        let v = classify(&c);
        assert_eq!(v.level, RiskLevel::Block);
        assert!(v.categories.contains(&RiskCategory::AccountDeletion));
        assert!(v.summary().starts_with("blocked: "));

        let lenient = ActionFirewall::new(FirewallPolicy {
            block_account_deletion: false,
            ..FirewallPolicy::default()
        });
        assert_eq!(
            lenient
                .classify(&ctx(
                    "https://x.example.com",
                    "click",
                    "Delete account",
                    None
                ))
                .level,
            RiskLevel::RequireApproval
        );
    }

    #[test]
    fn sensitive_domains_gate_mutations_but_allow_reading() {
        for url in [
            "https://www.gov.kr/portal/main",
            "https://www.hometax.go.kr",
            "https://obank.kbstar.com/quics",
            "https://pay.naver.com/orders",
            "https://www.paypal.com/myaccount",
        ] {
            let read = classify(&ctx(url, "navigate", "", None));
            assert_eq!(read.level, RiskLevel::Safe, "{url}");
            assert_eq!(read.findings[0].category, RiskCategory::SensitiveDomain);

            let click = classify(&ctx(url, "click", "조회", None));
            assert_eq!(click.level, RiskLevel::RequireApproval, "{url}");
            assert_eq!(click.categories, vec![RiskCategory::SensitiveDomain]);
        }
        // Suffix matching respects label boundaries.
        assert_eq!(
            level(&ctx("https://notgov.kr.example.com", "click", "ok", None)),
            RiskLevel::Safe
        );
        assert_eq!(
            level(&ctx("https://mykbstar.com", "click", "ok", None)),
            RiskLevel::Safe
        );
    }

    #[test]
    fn credentials_and_secrets_need_approval_and_are_masked() {
        let mut c = ctx(
            "https://login.example.com",
            "type",
            "Password",
            Some("hunter2"),
        );
        c.field_type = Some("password".into());
        let v = classify(&c);
        assert_eq!(v.level, RiskLevel::RequireApproval);
        assert!(v.categories.contains(&RiskCategory::CredentialEntry));
        assert_eq!(v.masked_text.as_deref(), Some(crate::PASSWORD_MASK));
        let json = serde_json::to_string(&v).unwrap();
        assert!(!json.contains("hunter2"), "{json}");

        let card = classify(&ctx(
            "https://shop.example.com",
            "type",
            "Card",
            Some("4111 1111 1111 1111"),
        ));
        assert_eq!(card.level, RiskLevel::RequireApproval);
        assert!(card.categories.contains(&RiskCategory::SecretExposure));
        assert_eq!(card.masked_text.as_deref(), Some("[REDACTED_CARD]"));

        let token = classify(&ctx(
            "https://gist.example.com",
            "type",
            "Content",
            Some("export KEY=ghp_abcdefghijklmnopqrstuvwxyz0123456789"),
        ));
        assert_eq!(token.level, RiskLevel::RequireApproval);
        assert!(!serde_json::to_string(&token).unwrap().contains("ghp_abc"));

        let email = classify(&ctx(
            "https://form.example.com",
            "type",
            "Email",
            Some("me@example.com"),
        ));
        assert_eq!(email.level, RiskLevel::Safe);
        assert_eq!(email.masked_text.as_deref(), Some("[REDACTED_EMAIL]"));
        assert!(email
            .findings
            .iter()
            .any(|f| f.category == RiskCategory::PersonalData));
    }

    #[test]
    fn secrets_over_http_and_dangerous_urls_are_blocked() {
        let mut c = ctx("http://login.example.com", "type", "Password", Some("pw"));
        c.field_type = Some("password".into());
        let v = classify(&c);
        assert_eq!(v.level, RiskLevel::Block);
        assert!(v.categories.contains(&RiskCategory::InsecureTransport));

        // Loopback development servers are exempt.
        c.url = Some("http://localhost:3000/login".into());
        assert_eq!(classify(&c).level, RiskLevel::RequireApproval);

        assert_eq!(
            level(&ctx("javascript:alert(1)", "navigate", "", None)),
            RiskLevel::Block
        );
        assert_eq!(
            level(&ctx(
                "data:text/html,<script>x</script>",
                "navigate",
                "",
                None
            )),
            RiskLevel::Block
        );
        assert_eq!(
            level(&ctx("file:///etc/passwd", "navigate", "", None)),
            RiskLevel::RequireApproval
        );

        let fw = ActionFirewall::new(FirewallPolicy {
            blocked_domains: vec!["*.casino.example".into()],
            ..FirewallPolicy::default()
        });
        let v = fw.classify(&ctx("https://www.casino.example/", "navigate", "", None));
        assert_eq!(v.level, RiskLevel::Block);
        assert_eq!(v.categories, vec![RiskCategory::BlockedDomain]);
    }

    #[test]
    fn verdict_masks_url_and_fingerprint_ignores_text() {
        let a = classify(&ctx(
            "https://api.example.com/cb?code=abc&state=1",
            "type",
            "Comment",
            Some("one"),
        ));
        let b = classify(&ctx(
            "https://api.example.com/cb?code=zzz&state=2",
            "type",
            "Comment",
            Some("two"),
        ));
        assert_eq!(
            a.masked_url.as_deref(),
            Some("https://api.example.com/cb?code=[REDACTED]&state=1")
        );
        assert_eq!(a.fingerprint, b.fingerprint);
        assert!(a.fingerprint.starts_with("act_"));
        let c = classify(&ctx("https://api.example.com/cb", "click", "Comment", None));
        assert_ne!(a.fingerprint, c.fingerprint);
    }

    #[test]
    fn schemeless_urls_and_empty_context() {
        let v = classify(&ctx("www.gov.kr", "click", "신청", None));
        assert_eq!(v.host.as_deref(), Some("www.gov.kr"));
        assert_eq!(v.level, RiskLevel::RequireApproval);
        let empty = classify(&ActionContext::default());
        assert_eq!(empty.level, RiskLevel::Safe);
        assert_eq!(empty.summary(), "safe");
    }
}
