//! Ultra-low-latency proactive screen/context suggestion engine.
//!
//! [`evaluate_proactive`] is a pure, allocation-light rule engine: no I/O, no
//! model calls, and bounded input scanning, so it stays well under 1 ms.
//!
//! Signal precedence:
//! 1. A recognised GPU `scene_hint` decides the trigger type.
//! 2. Otherwise URL rules apply (mail, invoice, video, form, in that order).
//! 3. Otherwise a title keyword may trigger, but only when a DOM signal agrees.
//!
//! Anything else yields `None`: staying silent is preferred over guessing.

use std::time::Instant;

pub use febeco_contracts::{AccelProfTimings, GpuFrameHandle, ProactiveSuggestion};
use serde::{Deserialize, Serialize};

/// Longest URL prefix inspected, in bytes. Bounds the work done per call.
const MAX_URL_BYTES: usize = 2048;
/// Longest title prefix inspected, in bytes.
const MAX_TITLE_BYTES: usize = 512;

/// Signals describing what is currently on screen.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScreenContext {
    pub url: String,
    pub title: String,
    /// GPU scene classification: `mail_inbox`, `invoice_table`,
    /// `video_player` or `form_page`. Other values are ignored.
    pub scene_hint: Option<String>,
    /// Unread mail count, if known. `Some(0)` silences the mail suggestion.
    pub unread_hint: Option<u32>,
    pub has_video: bool,
    pub has_form: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Trigger {
    Mail,
    Invoice,
    Video,
    Form,
    /// X / Twitter / Threads: thread summary and reply draft.
    SocialThread,
    /// Instagram / TikTok: reels, video and comment reactions.
    SocialReel,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Source {
    Scene,
    Url,
    Title,
}

/// Returns a Korean suggestion for the current screen, or `None` when the page
/// is not a trigger page.
pub fn evaluate_proactive(ctx: &ScreenContext) -> Option<ProactiveSuggestion> {
    let started = Instant::now();

    let url = UrlParts::parse(&ctx.url);
    let title = truncate(&ctx.title, MAX_TITLE_BYTES).to_lowercase();

    let (trigger, source) = detect(ctx, url.as_ref(), &title)?;
    if trigger == Trigger::Mail && ctx.unread_hint == Some(0) {
        return None;
    }

    let mut suggestion = describe(trigger, ctx.unread_hint);
    suggestion.confidence = confidence(trigger, source, ctx);
    suggestion.elapsed_ms = started.elapsed().as_secs_f64() * 1000.0;
    Some(suggestion)
}

fn detect(ctx: &ScreenContext, url: Option<&UrlParts>, title: &str) -> Option<(Trigger, Source)> {
    if let Some(trigger) = ctx.scene_hint.as_deref().and_then(from_scene) {
        return Some((trigger, Source::Scene));
    }
    if let Some(trigger) = url.and_then(from_url) {
        return Some((trigger, Source::Url));
    }
    from_title(ctx, title).map(|trigger| (trigger, Source::Title))
}

fn from_scene(hint: &str) -> Option<Trigger> {
    [
        ("mail_inbox", Trigger::Mail),
        ("invoice_table", Trigger::Invoice),
        ("video_player", Trigger::Video),
        ("form_page", Trigger::Form),
    ]
    .into_iter()
    .find(|(name, _)| hint.trim().eq_ignore_ascii_case(name))
    .map(|(_, trigger)| trigger)
}

fn from_url(url: &UrlParts) -> Option<Trigger> {
    if is_mail_host(&url.host) {
        Some(Trigger::Mail)
    } else if is_invoice_url(url) {
        Some(Trigger::Invoice)
    } else if let Some(social) = social_trigger(url) {
        Some(social)
    } else if is_video_url(url) {
        Some(Trigger::Video)
    } else if is_form_url(url) {
        Some(Trigger::Form)
    } else {
        None
    }
}

/// Title keywords are too noisy on their own (news and blog headlines), so each
/// one needs a matching DOM signal.
fn from_title(ctx: &ScreenContext, title: &str) -> Option<Trigger> {
    let has = |words: &[&str]| words.iter().any(|w| title.contains(w));

    if ctx.unread_hint.is_some_and(|n| n > 0) && has(&["받은편지함", "받은메일함", "inbox"])
    {
        Some(Trigger::Mail)
    } else if ctx.has_form && has(&["신청서", "주문서", "결제하기", "checkout"]) {
        Some(Trigger::Form)
    } else {
        None
    }
}

fn is_mail_host(host: &str) -> bool {
    matches!(host, "mail.google.com" | "mail.naver.com")
        || host.starts_with("gw.")
        || host.split('.').any(|label| label == "outlook")
}

/// Repository pages use names like `actions/checkout` or `billing`, which are
/// code rather than something to summarise or fill in.
fn is_code_host(host: &str) -> bool {
    matches!(
        host.trim_start_matches("www."),
        "github.com" | "gitlab.com" | "bitbucket.org"
    )
}

fn is_invoice_url(url: &UrlParts) -> bool {
    if is_code_host(&url.host) {
        return false;
    }
    url.host
        .split('.')
        .any(|label| matches!(label, "invoice" | "invoices" | "billing"))
        || url
            .segments()
            .any(|s| s.starts_with("invoice") || s.starts_with("billing"))
}

fn host_is(host: &str, domain: &str) -> bool {
    host == domain
        || host
            .strip_suffix(domain)
            .is_some_and(|prefix| prefix.ends_with('.'))
}

/// Social SNS pages. Only content pages trigger; login and settings stay silent.
fn social_trigger(url: &UrlParts) -> Option<Trigger> {
    let first = url.segments().next();
    if matches!(
        first,
        Some("login" | "i" | "settings" | "accounts" | "signup" | "explore" | "search")
    ) {
        return None;
    }
    let h = url.host.as_str();
    if ["x.com", "twitter.com", "threads.net", "threads.com"]
        .iter()
        .any(|d| host_is(h, d))
    {
        // A bare host is the landing or login page.
        first.map(|_| Trigger::SocialThread)
    } else if host_is(h, "instagram.com") || host_is(h, "tiktok.com") {
        first.map(|_| Trigger::SocialReel)
    } else {
        None
    }
}

fn is_video_url(url: &UrlParts) -> bool {
    matches!(
        url.host.as_str(),
        "youtube.com" | "www.youtube.com" | "m.youtube.com"
    ) && url.path.trim_end_matches('/') == "/watch"
}

fn is_form_url(url: &UrlParts) -> bool {
    if is_code_host(&url.host) {
        return false;
    }
    url.host
        .split('.')
        .any(|label| matches!(label, "checkout" | "forms"))
        || url.segments().any(|s| {
            matches!(s, "checkout" | "checkouts" | "apply" | "form" | "forms")
                || s.ends_with("-form")
                || s.ends_with("_form")
        })
}

fn describe(trigger: Trigger, unread: Option<u32>) -> ProactiveSuggestion {
    let (kind, title, action_hint) = match trigger {
        Trigger::Mail => (
            "mail_reply_draft",
            match unread {
                Some(n) => format!("읽지 않은 메일 {n}통에 답장 초안을 써 드릴까요?"),
                None => "읽지 않은 메일에 답장 초안을 써 드릴까요?".to_owned(),
            },
            "읽지 않은 메일의 답장 초안 작성",
        ),
        Trigger::Invoice => (
            "invoice_summary",
            "미납 청구서를 정리해 드릴까요?".to_owned(),
            "미납 청구서의 금액과 납부 기한 요약",
        ),
        Trigger::Video => (
            "video_summary",
            "영상의 핵심 내용을 요약해 드릴까요?".to_owned(),
            "영상 핵심 요점 요약",
        ),
        Trigger::Form => (
            "form_autofill",
            "입력 양식 초안을 채워 드릴까요?".to_owned(),
            "입력 양식 자동 채우기 초안 작성",
        ),
        Trigger::SocialThread => (
            "social_thread_reply",
            "스레드 내용을 요약하고 답글 초안을 써 드릴까요?".to_owned(),
            "스레드 요약 및 답글 초안 작성",
        ),
        Trigger::SocialReel => (
            "social_reel_reaction",
            "릴스·영상과 댓글 반응을 요약해 드릴까요?".to_owned(),
            "릴스/영상 내용과 댓글 반응 요약",
        ),
    };
    ProactiveSuggestion {
        kind: kind.to_owned(),
        title,
        action_hint: action_hint.to_owned(),
        ..Default::default()
    }
}

/// Heuristic ranking score, not a calibrated probability.
fn confidence(trigger: Trigger, source: Source, ctx: &ScreenContext) -> f32 {
    let base: f32 = match source {
        Source::Scene => 0.9,
        Source::Url => 0.8,
        Source::Title => 0.6,
    };
    let dom_agrees = match trigger {
        Trigger::Mail => ctx.unread_hint.is_some_and(|n| n > 0),
        Trigger::Invoice | Trigger::SocialThread => false,
        Trigger::Video | Trigger::SocialReel => ctx.has_video,
        Trigger::Form => ctx.has_form,
    };
    if dom_agrees {
        (base + 0.08).min(1.0)
    } else {
        base
    }
}

/// Lower-cased host and path of a web or file URL. Query and fragment are
/// dropped so that search terms such as `?q=invoice` never trigger.
#[derive(Debug)]
struct UrlParts {
    host: String,
    path: String,
}

impl UrlParts {
    fn parse(raw: &str) -> Option<Self> {
        let raw = truncate(raw.trim(), MAX_URL_BYTES);
        let end = raw.find(['?', '#']).unwrap_or(raw.len());
        let lower = raw[..end].to_ascii_lowercase();

        let rest = match lower.split_once("://") {
            Some(("http" | "https" | "file", rest)) => rest,
            Some(_) => return None,
            None => lower.as_str(),
        };
        let (authority, path) = rest.split_at(rest.find('/').unwrap_or(rest.len()));
        let host_port = authority.rsplit('@').next().unwrap_or(authority);
        let host = match host_port.split_once(':') {
            Some((host, port)) if port.bytes().all(|b| b.is_ascii_digit()) => host,
            // `about:blank`, `data:...` and other opaque URLs.
            Some(_) => return None,
            None => host_port,
        };

        Some(Self {
            host: host.trim_end_matches('.').to_owned(),
            path: path.to_owned(),
        })
    }

    /// Non-empty path segments with any file extension removed.
    fn segments(&self) -> impl Iterator<Item = &str> {
        self.path
            .split('/')
            .filter_map(|s| s.split('.').next())
            .filter(|s| !s.is_empty())
    }
}

fn truncate(s: &str, max: usize) -> &str {
    if s.len() <= max {
        return s;
    }
    let mut end = max;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page(url: &str) -> ScreenContext {
        ScreenContext {
            url: url.to_owned(),
            ..Default::default()
        }
    }

    fn scene(url: &str, hint: &str) -> ScreenContext {
        ScreenContext {
            scene_hint: Some(hint.to_owned()),
            ..page(url)
        }
    }

    fn kind(ctx: &ScreenContext) -> Option<String> {
        evaluate_proactive(ctx).map(|s| s.kind)
    }

    fn assert_urls(expected: &str, urls: &[&str]) {
        for url in urls {
            assert_eq!(kind(&page(url)).as_deref(), Some(expected), "{url}");
        }
    }

    #[test]
    fn mail_urls_trigger_reply_draft() {
        assert_urls(
            "mail_reply_draft",
            &[
                "https://mail.google.com/mail/u/0/#inbox",
                "https://mail.naver.com/v2/folders/0",
                "https://gw.example.co.kr/app/mail",
                "https://outlook.live.com/mail/0/",
                "https://outlook.office.com/mail/",
                "HTTPS://Mail.Google.COM:443/mail",
                "mail.naver.com",
            ],
        );
    }

    #[test]
    fn invoice_urls_trigger_summary() {
        assert_urls(
            "invoice_summary",
            &[
                "https://example.com/invoices",
                "https://example.com/account/billing",
                "https://billing.example.com/",
                "https://example.com/erp/invoiceList.do",
                "https://example.com/billing-history",
            ],
        );
    }

    #[test]
    fn youtube_watch_triggers_video_summary() {
        assert_urls(
            "video_summary",
            &[
                "https://www.youtube.com/watch?v=abc123",
                "https://youtube.com/watch?v=abc123&t=10",
                "https://m.youtube.com/watch?v=abc123",
            ],
        );
    }

    #[test]
    fn x_and_threads_trigger_thread_reply() {
        assert_urls(
            "social_thread_reply",
            &[
                "https://x.com/user/status/123",
                "https://twitter.com/user/status/123?s=20",
                "https://mobile.twitter.com/user",
                "https://www.threads.net/@user/post/abc",
                "https://www.threads.com/@user",
                "https://x.com/home",
            ],
        );
    }

    #[test]
    fn instagram_and_tiktok_trigger_reel_reaction() {
        assert_urls(
            "social_reel_reaction",
            &[
                "https://www.instagram.com/reel/abc/",
                "https://instagram.com/p/abc",
                "https://www.tiktok.com/@user/video/123",
                "https://www.tiktok.com/foryou",
            ],
        );
        let mut ctx = page("https://www.instagram.com/reel/abc/");
        let base = evaluate_proactive(&ctx).expect("reel").confidence;
        ctx.has_video = true;
        assert!(evaluate_proactive(&ctx).expect("reel").confidence > base);
    }

    #[test]
    fn social_non_content_pages_stay_silent() {
        for url in [
            "https://x.com/",
            "https://x.com/i/flow/login",
            "https://twitter.com/login",
            "https://x.com/settings/account",
            "https://www.instagram.com/",
            "https://www.instagram.com/accounts/login/",
            "https://www.tiktok.com/login",
            "https://notx.com/user/status/1",
            "https://example.com/?u=https://x.com/a/status/1",
            "https://x.com.evil.io/a/status/1",
        ] {
            assert_eq!(evaluate_proactive(&page(url)), None, "{url}");
        }
    }

    #[test]
    fn form_urls_trigger_autofill() {
        assert_urls(
            "form_autofill",
            &[
                "https://shop.example.com/checkout",
                "https://checkout.example.com/pay/1",
                "https://example.com/careers/apply",
                "https://docs.google.com/forms/d/e/x/viewform",
                "https://forms.gle/abc",
                "https://example.com/contact-form.html",
            ],
        );
    }

    #[test]
    fn general_pages_stay_silent() {
        for url in [
            "",
            "about:blank",
            "chrome://settings/forms",
            "data:text/html,<a href=/checkout>",
            "https://www.google.com/search?q=invoice+billing+checkout",
            "https://example.com/platform/information",
            "https://example.com/blog/how-to-write-an-invoice",
            "https://git-scm.com/docs/git-checkout",
            "https://github.com/actions/checkout",
            "https://www.youtube.com/",
            "https://www.youtube.com/watchlist",
            "https://notyoutube.com/watch?v=1",
            "https://example.com/?next=https://mail.google.com/",
            "https://mail.google.com@example.com/",
            "https://news.example.com/article/123",
        ] {
            assert_eq!(evaluate_proactive(&page(url)), None, "{url}");
        }
    }

    #[test]
    fn dom_signals_alone_stay_silent() {
        let ctx = ScreenContext {
            unread_hint: Some(5),
            has_video: true,
            has_form: true,
            ..page("https://example.com/")
        };
        assert_eq!(evaluate_proactive(&ctx), None);
    }

    #[test]
    fn title_needs_a_matching_dom_signal() {
        let mut inbox = page("https://intranet.example.com/");
        inbox.title = "받은편지함".to_owned();
        assert_eq!(kind(&inbox), None);
        inbox.unread_hint = Some(2);
        assert_eq!(kind(&inbox).as_deref(), Some("mail_reply_draft"));

        let mut form = page("https://example.com/step2");
        form.title = "장학금 신청서".to_owned();
        assert_eq!(kind(&form), None);
        form.has_form = true;
        assert_eq!(kind(&form).as_deref(), Some("form_autofill"));
    }

    #[test]
    fn every_scene_hint_triggers_without_url_signals() {
        for (hint, expected) in [
            ("mail_inbox", "mail_reply_draft"),
            ("invoice_table", "invoice_summary"),
            ("video_player", "video_summary"),
            ("form_page", "form_autofill"),
            (" Form_Page ", "form_autofill"),
        ] {
            let ctx = scene("https://example.com/", hint);
            assert_eq!(kind(&ctx).as_deref(), Some(expected), "{hint}");
        }
    }

    #[test]
    fn scene_hint_overrides_url() {
        let ctx = scene("https://mail.google.com/", "invoice_table");
        assert_eq!(kind(&ctx).as_deref(), Some("invoice_summary"));

        let ctx = scene("https://www.youtube.com/watch?v=1", "form_page");
        assert_eq!(kind(&ctx).as_deref(), Some("form_autofill"));
    }

    #[test]
    fn unknown_scene_hint_falls_back_to_url() {
        let ctx = scene("https://example.com/checkout", "landscape");
        assert_eq!(kind(&ctx).as_deref(), Some("form_autofill"));
        assert_eq!(kind(&scene("https://example.com/", "landscape")), None);
    }

    #[test]
    fn unread_count_shapes_mail_suggestion() {
        let mut ctx = page("https://mail.google.com/");
        ctx.unread_hint = Some(3);
        let suggestion = evaluate_proactive(&ctx).expect("unread mail");
        assert!(suggestion.title.contains("3통"));

        ctx.unread_hint = Some(0);
        assert_eq!(evaluate_proactive(&ctx), None);
        ctx.scene_hint = Some("mail_inbox".to_owned());
        assert_eq!(evaluate_proactive(&ctx), None);
    }

    #[test]
    fn confidence_ranks_by_signal_strength() {
        let score = |ctx: &ScreenContext| evaluate_proactive(ctx).expect("trigger").confidence;
        let url = page("https://example.com/checkout");
        let mut url_dom = url.clone();
        url_dom.has_form = true;
        let mut scene_dom = url_dom.clone();
        scene_dom.scene_hint = Some("form_page".to_owned());

        assert!(score(&url) < score(&url_dom));
        assert!(score(&url_dom) < score(&scene_dom));
        assert!(score(&scene_dom) <= 1.0);
    }

    #[test]
    fn latency_is_recorded_and_under_5ms() {
        let huge = "가".repeat(1_000_000);
        let mut oversized = page(&format!("https://example.com/checkout/{huge}"));
        oversized.title = huge;

        for ctx in [
            page("https://mail.google.com/"),
            page("https://example.com/invoices"),
            page("https://www.youtube.com/watch?v=1"),
            oversized,
        ] {
            let wall = Instant::now();
            let suggestion = evaluate_proactive(&ctx).expect("trigger");
            let wall_ms = wall.elapsed().as_secs_f64() * 1000.0;

            assert!(suggestion.elapsed_ms >= 0.0);
            assert!(suggestion.elapsed_ms <= wall_ms);
            assert!(wall_ms < 5.0, "took {wall_ms} ms");
        }
    }
}
