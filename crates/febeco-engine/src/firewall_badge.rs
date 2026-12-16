//! Page-side Action Firewall indicator.
//!
//! The extension (`extension/collab-bridge.js` + `content.js`) renders a badge from
//! `window.__FEBECO_FIREWALL__ = { decision, summary }`. This module builds the script that
//! sets or clears it. Only fixed decision tokens are emitted and the summary is JSON-encoded
//! (and therefore inert), truncated and expected to be already masked by the firewall.

use serde_json::json;

/// Firewall state shown next to the Dual-Pilot badge.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FirewallBadge {
    /// No indicator.
    Clear,
    /// The pending action needs a human approval.
    RequireApproval,
    /// The pending action is blocked.
    Blocked,
}

impl FirewallBadge {
    /// Token understood by the extension.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Clear => "safe",
            Self::RequireApproval => "require_approval",
            Self::Blocked => "blocked",
        }
    }

    /// Maps a firewall level/decision token (`safe`, `require_approval`, `block`, `blocked`).
    pub fn from_token(token: &str) -> Option<Self> {
        match token.trim().to_ascii_lowercase().as_str() {
            "safe" | "clear" | "none" | "allowed" => Some(Self::Clear),
            "require_approval" | "approval" | "approval_required" => Some(Self::RequireApproval),
            "block" | "blocked" => Some(Self::Blocked),
            _ => None,
        }
    }
}

/// Max characters of the summary shown in the badge tooltip.
pub const FIREWALL_SUMMARY_MAX_CHARS: usize = 200;

/// Script that publishes `badge` to the page (and its DOM attribute for the isolated world).
pub fn firewall_badge_script(badge: FirewallBadge, summary: &str) -> String {
    if badge == FirewallBadge::Clear {
        return "void ((window.__FEBECO_FIREWALL__ = null), \
                (document.documentElement && document.documentElement.removeAttribute('data-febeco-firewall')))"
            .to_string();
    }
    let summary: String = summary.chars().take(FIREWALL_SUMMARY_MAX_CHARS).collect();
    let state = json!({ "decision": badge.as_str(), "summary": summary }).to_string();
    // JSON is a JS expression; the attribute gets the same JSON as a string literal.
    let attr = serde_json::Value::String(state.clone()).to_string();
    format!(
        "void ((window.__FEBECO_FIREWALL__ = {state}), \
         (document.documentElement && document.documentElement.setAttribute('data-febeco-firewall', {attr})))"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_round_trip() {
        for badge in [
            FirewallBadge::Clear,
            FirewallBadge::RequireApproval,
            FirewallBadge::Blocked,
        ] {
            assert_eq!(FirewallBadge::from_token(badge.as_str()), Some(badge));
        }
        assert_eq!(
            FirewallBadge::from_token("Block"),
            Some(FirewallBadge::Blocked)
        );
        assert_eq!(FirewallBadge::from_token("<script>"), None);
    }

    #[test]
    fn approval_script_sets_window_state_and_attribute() {
        let js = firewall_badge_script(FirewallBadge::RequireApproval, "approval required: pays");
        assert!(js.contains(r#"window.__FEBECO_FIREWALL__ = {"decision":"require_approval","summary":"approval required: pays"}"#));
        assert!(js.contains("setAttribute('data-febeco-firewall', \"{\\\"decision\\\""));
    }

    #[test]
    fn hostile_summary_stays_inside_string_literals() {
        let js = firewall_badge_script(
            FirewallBadge::Blocked,
            "'); alert(1); (' \u{2028} </script>",
        );
        // Single quotes cannot terminate a JSON (double-quoted) string literal.
        assert!(!js.contains("\"'); alert(1); ('\"),"));
        let value: serde_json::Value = serde_json::from_str(
            js.split("window.__FEBECO_FIREWALL__ = ")
                .nth(1)
                .unwrap()
                .split("), (document")
                .next()
                .unwrap(),
        )
        .unwrap();
        assert_eq!(value["decision"], "blocked");
        assert!(value["summary"]
            .as_str()
            .unwrap()
            .starts_with("'); alert(1)"));
    }

    #[test]
    fn summary_is_truncated_and_clear_removes_state() {
        let long = "가".repeat(500);
        let js = firewall_badge_script(FirewallBadge::Blocked, &long);
        assert_eq!(js.matches('가').count(), FIREWALL_SUMMARY_MAX_CHARS * 2);
        let clear = firewall_badge_script(FirewallBadge::Clear, "ignored");
        assert!(clear.contains("__FEBECO_FIREWALL__ = null"));
        assert!(clear.contains("removeAttribute('data-febeco-firewall')"));
        assert!(!clear.contains("ignored"));
    }
}
