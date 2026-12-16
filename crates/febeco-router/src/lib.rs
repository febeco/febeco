//! Febeco MoE (Mixture of Experts) tab router.
//!
//! [`MoeRouter::route`] is a pure host-based classifier: one URL parse and a
//! handful of string comparisons, no I/O and no allocation beyond the returned
//! decision, so it stays far below 0.1 ms.
//!
//! Precedence:
//! 1. [`RouterMode::PureLocked`] always yields `Pure`.
//! 2. A per-host pure override yields `Pure`.
//! 3. Sensitive hosts (banking, payment, government, auth) yield `Pure`.
//! 4. Agent tabs yield `AgentTurbo`.
//! 5. Social hosts yield `Social`, media hosts yield `Media`.
//! 6. Everything else yields `Pure`.

use std::collections::HashSet;

use febeco_contracts::{ExpertKind, RouterMode, TabRouteDecision};
use url::Url;

const SOCIAL_DOMAINS: &[&str] = &[
    "instagram.com",
    "threads.net",
    "threads.com",
    "x.com",
    "twitter.com",
    "tiktok.com",
];

const MEDIA_DOMAINS: &[&str] = &[
    "youtube.com",
    "youtu.be",
    "twitch.tv",
    "netflix.com",
    "chzzk.naver.com",
    "sooplive.co.kr",
    "afreecatv.com",
];

/// Domain suffixes treated as sensitive.
const SENSITIVE_DOMAINS: &[&str] = &[
    "gov.kr",
    "hometax.go.kr",
    "go.kr",
    "accounts.google.com",
    "stripe.com",
    "paypal.com",
    "pay.kakao.com",
    "kakaopay.com",
    "toss.im",
    "tosspayments.com",
    "toss.me",
];

/// Substrings of the host that mark a bank or payment provider.
const SENSITIVE_KEYWORDS: &[&str] = &["kbstar", "shinhan", "wooribank", "hanabank", "kakaopay"];

/// Routes tabs to experts, with optional per-host Pure overrides.
#[derive(Debug, Clone, Default)]
pub struct MoeRouter {
    mode: RouterMode,
    pure_overrides: HashSet<String>,
}

impl MoeRouter {
    pub fn new(mode: RouterMode) -> Self {
        Self {
            mode,
            pure_overrides: HashSet::new(),
        }
    }

    pub fn mode(&self) -> RouterMode {
        self.mode
    }

    pub fn set_mode(&mut self, mode: RouterMode) {
        self.mode = mode;
    }

    /// Forces `host` (and its subdomains) to the Pure expert.
    pub fn add_pure_override(&mut self, host: &str) {
        let host = normalize_host(host);
        if !host.is_empty() {
            self.pure_overrides.insert(host);
        }
    }

    pub fn remove_pure_override(&mut self, host: &str) -> bool {
        self.pure_overrides.remove(&normalize_host(host))
    }

    pub fn has_pure_override(&self, host: &str) -> bool {
        self.override_matches(&normalize_host(host))
    }

    fn override_matches(&self, host: &str) -> bool {
        !self.pure_overrides.is_empty()
            && (self.pure_overrides.contains(host)
                || host
                    .match_indices('.')
                    .any(|(i, _)| self.pure_overrides.contains(&host[i + 1..])))
    }

    pub fn route(&self, url: &str, is_agent_tab: bool) -> TabRouteDecision {
        let host = parse_host(url);
        let decide = |expert, reason: &str, pure_override| TabRouteDecision {
            expert,
            host: host.clone(),
            reason: reason.to_owned(),
            pure_override,
        };

        if self.mode == RouterMode::PureLocked {
            return decide(ExpertKind::Pure, "pure_locked", false);
        }
        if self.override_matches(&host) {
            return decide(ExpertKind::Pure, "pure_override", true);
        }
        if is_sensitive(&host) {
            return decide(ExpertKind::Pure, "sensitive_host", false);
        }
        if is_agent_tab {
            return decide(ExpertKind::AgentTurbo, "agent_tab", false);
        }
        if matches_domain(&host, SOCIAL_DOMAINS) {
            return decide(ExpertKind::Social, "social_host", false);
        }
        if matches_domain(&host, MEDIA_DOMAINS) {
            return decide(ExpertKind::Media, "media_host", false);
        }
        decide(ExpertKind::Pure, "default", false)
    }
}

/// Routes with a default (`AutoMoe`, no overrides) router.
pub fn route_tab(url: &str, is_agent_tab: bool, mode: RouterMode) -> TabRouteDecision {
    MoeRouter::new(mode).route(url, is_agent_tab)
}

fn normalize_host(host: &str) -> String {
    let lower = host.trim().to_ascii_lowercase();
    lower
        .trim_end_matches('.')
        .trim_start_matches("www.")
        .to_owned()
}

/// Lower-cased host without `www.`; empty for unparsable or host-less URLs.
fn parse_host(raw: &str) -> String {
    let raw = raw.trim();
    let parsed = Url::parse(raw)
        .ok()
        .filter(|u| u.host_str().is_some())
        .or_else(|| Url::parse(&format!("https://{raw}")).ok());
    match parsed {
        Some(u) if matches!(u.scheme(), "http" | "https") => {
            normalize_host(u.host_str().unwrap_or_default())
        }
        _ => String::new(),
    }
}

fn matches_domain(host: &str, domains: &[&str]) -> bool {
    domains.iter().any(|d| {
        host == *d
            || host
                .strip_suffix(d)
                .is_some_and(|prefix| prefix.ends_with('.'))
    })
}

fn is_sensitive(host: &str) -> bool {
    if host.is_empty() {
        return false;
    }
    host.starts_with("login.")
        || host.starts_with("auth.")
        || host.starts_with("pay.")
        || host.split('.').any(|l| l == "checkout")
        || matches_domain(host, SENSITIVE_DOMAINS)
        || SENSITIVE_KEYWORDS.iter().any(|k| host.contains(k))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    fn auto(url: &str) -> ExpertKind {
        route_tab(url, false, RouterMode::AutoMoe).expert
    }

    fn agent(url: &str) -> ExpertKind {
        route_tab(url, true, RouterMode::AutoMoe).expert
    }

    #[test]
    fn pure_locked_always_pure() {
        for url in [
            "https://www.instagram.com/",
            "https://www.youtube.com/watch?v=1",
            "https://example.com/",
            "",
        ] {
            for agent_tab in [false, true] {
                let d = route_tab(url, agent_tab, RouterMode::PureLocked);
                assert_eq!(d.expert, ExpertKind::Pure, "{url}");
                assert!(!d.pure_override);
            }
        }
    }

    #[test]
    fn sensitive_hosts_are_pure() {
        for url in [
            "https://obank.kbstar.com/quics",
            "https://bank.shinhan.com/",
            "https://www.wooribank.com/",
            "https://www.hanabank.com/",
            "https://toss.im/",
            "https://pay.toss.im/x",
            "https://tosspayments.com/",
            "https://pay.kakao.com/",
            "https://www.kakaopay.com/",
            "https://www.gov.kr/portal",
            "https://www.hometax.go.kr/",
            "https://accounts.google.com/signin",
            "https://login.example.com/",
            "https://checkout.shopify.com/c/1",
            "https://checkout.stripe.com/pay/cs_1",
            "https://js.stripe.com/",
            "https://www.paypal.com/signin",
        ] {
            assert_eq!(auto(url), ExpertKind::Pure, "{url}");
            assert_eq!(agent(url), ExpertKind::Pure, "agent {url}");
        }
    }

    #[test]
    fn social_hosts() {
        for url in [
            "https://www.instagram.com/reel/abc",
            "https://instagram.com/",
            "https://www.threads.net/@a",
            "https://www.threads.com/@a",
            "https://x.com/home",
            "https://mobile.twitter.com/a",
            "https://twitter.com/a/status/1",
            "https://www.tiktok.com/@a/video/1",
            "HTTPS://WWW.TikTok.COM/",
        ] {
            assert_eq!(auto(url), ExpertKind::Social, "{url}");
        }
    }

    #[test]
    fn media_hosts() {
        for url in [
            "https://www.youtube.com/watch?v=1",
            "https://m.youtube.com/",
            "https://youtu.be/abc",
            "https://www.twitch.tv/x",
            "https://www.netflix.com/browse",
            "https://chzzk.naver.com/live/1",
            "https://www.sooplive.co.kr/",
            "https://play.sooplive.co.kr/x",
        ] {
            assert_eq!(auto(url), ExpertKind::Media, "{url}");
        }
    }

    #[test]
    fn agent_tabs_turbo_except_sensitive() {
        assert_eq!(agent("https://example.com/"), ExpertKind::AgentTurbo);
        assert_eq!(agent("https://www.youtube.com/"), ExpertKind::AgentTurbo);
        assert_eq!(agent("https://x.com/"), ExpertKind::AgentTurbo);
        assert_eq!(agent("https://www.hometax.go.kr/"), ExpertKind::Pure);
        assert_eq!(agent("not a url"), ExpertKind::AgentTurbo);
    }

    #[test]
    fn other_hosts_pure() {
        for url in [
            "https://example.com/",
            "https://news.naver.com/",
            "https://github.com/x/y",
            "about:blank",
            "chrome://settings",
            "file:///C:/a.html",
            "",
        ] {
            assert_eq!(auto(url), ExpertKind::Pure, "{url}");
        }
    }

    #[test]
    fn lookalike_hosts_do_not_match() {
        for url in [
            "https://notx.com/",
            "https://fakeinstagram.com/",
            "https://youtube.com.evil.io/",
            "https://example.com/?u=https://x.com/",
            "https://x.com@example.com/",
            "https://mynetflix.com/",
        ] {
            assert_eq!(auto(url), ExpertKind::Pure, "{url}");
        }
    }

    #[test]
    fn scheme_less_urls_parse() {
        assert_eq!(auto("x.com/home"), ExpertKind::Social);
        assert_eq!(auto("youtube.com/watch?v=1"), ExpertKind::Media);
        assert_eq!(auto("localhost:3000/"), ExpertKind::Pure);
    }

    #[test]
    fn pure_overrides_apply_per_host() {
        let mut r = MoeRouter::new(RouterMode::AutoMoe);
        r.add_pure_override("WWW.Instagram.com");
        let d = r.route("https://www.instagram.com/", false);
        assert_eq!(d.expert, ExpertKind::Pure);
        assert!(d.pure_override);
        assert_eq!(d.host, "instagram.com");
        assert!(r.has_pure_override("instagram.com"));

        // Subdomains inherit; other hosts and agent routing are unaffected.
        assert!(r.route("https://m.instagram.com/", true).pure_override);
        assert_eq!(r.route("https://x.com/", false).expert, ExpertKind::Social);
        assert_eq!(
            r.route("https://example.com/", true).expert,
            ExpertKind::AgentTurbo
        );

        assert!(r.remove_pure_override("instagram.com"));
        assert!(!r.remove_pure_override("instagram.com"));
        assert_eq!(
            r.route("https://www.instagram.com/", false).expert,
            ExpertKind::Social
        );
    }

    #[test]
    fn override_ignored_when_pure_locked() {
        let mut r = MoeRouter::new(RouterMode::PureLocked);
        r.add_pure_override("x.com");
        let d = r.route("https://x.com/", false);
        assert_eq!(d.expert, ExpertKind::Pure);
        assert!(!d.pure_override);
        r.set_mode(RouterMode::AutoMoe);
        assert!(r.route("https://x.com/", false).pure_override);
    }

    #[test]
    fn empty_override_is_ignored() {
        let mut r = MoeRouter::default();
        r.add_pure_override("  ");
        assert!(!r.has_pure_override(""));
        assert_eq!(r.route("", true).expert, ExpertKind::AgentTurbo);
    }

    #[test]
    fn decision_carries_host_and_reason() {
        let d = route_tab("https://www.twitch.tv/x", false, RouterMode::AutoMoe);
        assert_eq!(d.host, "twitch.tv");
        assert_eq!(d.reason, "media_host");
        assert_eq!(MoeRouter::default().mode(), RouterMode::AutoMoe);
    }

    #[test]
    fn routing_is_under_a_tenth_of_a_millisecond() {
        let mut r = MoeRouter::new(RouterMode::AutoMoe);
        r.add_pure_override("example.org");
        let urls = [
            "https://www.instagram.com/reel/abc",
            "https://www.youtube.com/watch?v=1",
            "https://obank.kbstar.com/quics",
            "https://news.example.com/a/b/c",
        ];
        for url in urls {
            r.route(url, false); // warm-up
        }
        let n = 1000;
        let t = Instant::now();
        for _ in 0..n {
            for url in urls {
                std::hint::black_box(r.route(url, false));
            }
        }
        let per_ms = t.elapsed().as_secs_f64() * 1000.0 / (n * urls.len()) as f64;
        assert!(per_ms < 0.1, "{per_ms} ms per route");
    }
}
