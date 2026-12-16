//! `Network.setBlockedURLs` patterns: tracker / ad domains, Turbo-mode assets and
//! the opt-in media boost list.

use febeco_contracts::{ExpertKind, LoadMode};

/// Domains blocked together with all of their subdomains.
pub const TRACKER_DOMAINS: &[&str] = &[
    "doubleclick.net",
    "googlesyndication.com",
    "googleadservices.com",
    "googletagservices.com",
    "google-analytics.com",
    "analytics.google.com",
    "googletagmanager.com",
    "adservice.google.com",
    "facebook.net",
    "hotjar.com",
    "hotjar.io",
    "segment.io",
    "segment.com",
    "mixpanel.com",
    "mxpnl.com",
    "amplitude.com",
    "fullstory.com",
    "clarity.ms",
    "taboola.com",
    "outbrain.com",
    "criteo.com",
    "criteo.net",
    "scorecardresearch.com",
    "quantserve.com",
    "adnxs.com",
    "amazon-adsystem.com",
    "rubiconproject.com",
    "pubmatic.com",
    "moatads.com",
    "chartbeat.com",
    "chartbeat.net",
    "ads-twitter.com",
    "bat.bing.com",
];

/// Images, fonts and media dropped in Turbo mode, with and without a query string
/// where that form is common.
pub const TURBO_ASSET_PATTERNS: &[&str] = &[
    "*.png",
    "*.png?*",
    "*.jpg",
    "*.jpg?*",
    "*.jpeg",
    "*.jpeg?*",
    "*.gif",
    "*.gif?*",
    "*.webp",
    "*.webp?*",
    "*.svg",
    "*.svg?*",
    "*.ico",
    "*.ico?*",
    "*.woff",
    "*.woff?*",
    "*.woff2",
    "*.woff2?*",
    "*.ttf",
    "*.otf",
    "*.mp4",
    "*.webm",
    "*.mp3",
];

/// Naver and YouTube ad / logging endpoints dropped when media boost is on.
///
/// `googlevideo.com` carries the video streams themselves and must never be
/// matched by anything in this list.
pub const MEDIA_BOOST_PATTERNS: &[&str] = &[
    // Naver
    "*://*.veta.naver.com/*",
    "*://veta.naver.com/*",
    "*://ssl.pstatic.net/tveta/*",
    "*://ssl.pstatic.net/melona/*",
    "*://lcs.naver.com/*",
    "*://nlog.naver.com/*",
    "*://cc.naver.com/*",
    "*://wcs.naver.net/*",
    "*://ntm.pstatic.net/*",
    "*://adcr.naver.com/*",
    "*://tivan.naver.com/*",
    "*://m.ad.search.naver.com/*",
    "*://*.ad.naver.com/*",
    "*://wet.naver.com/*",
    // YouTube / Google
    "*://*.youtube.com/api/stats/*",
    "*://s.youtube.com/api/stats/*",
    "*://*.youtube.com/youtubei/v1/log_event*",
    "*://*.youtube.com/pagead/*",
    "*://*.youtube.com/ptracking*",
    "*://*.youtube.com/pcs/activeview*",
    "*://play.google.com/log*",
    "*://*.doubleclick.net/*",
    "*://*.googlesyndication.com/*",
    "*://*.googleadservices.com/*",
    "*://jnn-pa.googleapis.com/*",
    "*://www.gstatic.com/cv/*",
];

/// Telemetry / logging endpoints of Instagram, Threads, X and TikTok, dropped by
/// the Social expert. Feed, image, video stream, DM and login endpoints must
/// never be matched by anything in this list.
pub const SOCIAL_BOOST_PATTERNS: &[&str] = &[
    // Instagram
    "*://graph.instagram.com/logging_client_events*",
    "*://i.instagram.com/api/v1/logs*",
    // Threads
    "*://threads.net/ajax/bz*",
    "*://*.threads.net/ajax/bz*",
    "*://threads.com/ajax/bz*",
    "*://*.threads.com/ajax/bz*",
    // X
    "*://x.com/i/api/1.1/jot*",
    "*://*.x.com/i/api/1.1/jot*",
    "*://twitter.com/i/api/1.1/jot*",
    "*://*.twitter.com/i/api/1.1/jot*",
    "*://analytics.twitter.com/*",
    // TikTok
    "*://mon.tiktokv.com/*",
    "*://mcs-sg.tiktokv.com/*",
    "*://log-va.tiktokv.com/*",
    "*://analytics.tiktok.com/*",
];

/// [`SOCIAL_BOOST_PATTERNS`] in the form `Network.setBlockedURLs` takes.
pub fn social_boost_url_patterns() -> Vec<String> {
    SOCIAL_BOOST_PATTERNS
        .iter()
        .map(|p| p.to_string())
        .collect()
}

/// The block list for a tab pinned to `expert`. `Pure` is always empty; the
/// others add their own patterns on top of the tracker list when `trackers`.
pub(crate) fn expert_blocked_urls(expert: ExpertKind, trackers: bool) -> Vec<String> {
    if expert == ExpertKind::Pure {
        return Vec::new();
    }
    let mut urls = if trackers {
        blocked_url_patterns()
    } else {
        Vec::new()
    };
    match expert {
        ExpertKind::Pure => {}
        ExpertKind::Media => urls.extend(media_boost_url_patterns()),
        ExpertKind::Social => urls.extend(social_boost_url_patterns()),
        ExpertKind::AgentTurbo => urls.extend(turbo_blocked_url_patterns()),
    }
    urls
}

/// [`MEDIA_BOOST_PATTERNS`] in the form `Network.setBlockedURLs` takes.
pub fn media_boost_url_patterns() -> Vec<String> {
    MEDIA_BOOST_PATTERNS.iter().map(|p| p.to_string()).collect()
}

/// [`TURBO_ASSET_PATTERNS`] in the form `Network.setBlockedURLs` takes.
pub fn turbo_blocked_url_patterns() -> Vec<String> {
    TURBO_ASSET_PATTERNS.iter().map(|p| p.to_string()).collect()
}

/// The full list for an agent tab. `Network.setBlockedURLs` replaces whatever was
/// set before, so all sources have to be sent together.
pub(crate) fn agent_blocked_urls(trackers: bool, mode: LoadMode, media_boost: bool) -> Vec<String> {
    let mut urls = if trackers {
        blocked_url_patterns()
    } else {
        Vec::new()
    };
    if mode == LoadMode::Turbo {
        urls.extend(turbo_blocked_url_patterns());
    }
    if media_boost {
        urls.extend(media_boost_url_patterns());
    }
    urls
}

/// Two wildcard patterns per domain: the apex host and any subdomain.
pub fn blocked_url_patterns() -> Vec<String> {
    TRACKER_DOMAINS
        .iter()
        .flat_map(|d| [format!("*://{d}/*"), format!("*://*.{d}/*")])
        .collect()
}

/// Host-based check of whether `url` belongs to a listed tracker domain.
pub fn is_blocked_url(url: &str) -> bool {
    let Ok(parsed) = url::Url::parse(url) else {
        return false;
    };
    let Some(host) = parsed.host_str() else {
        return false;
    };
    let host = host.trim_end_matches('.');
    TRACKER_DOMAINS.iter().any(|d| {
        host == *d
            || host
                .strip_suffix(d)
                .is_some_and(|prefix| prefix.ends_with('.'))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn covers_required_trackers() {
        for d in [
            "doubleclick.net",
            "googlesyndication.com",
            "google-analytics.com",
            "googletagmanager.com",
            "facebook.net",
            "hotjar.com",
            "segment.io",
            "mixpanel.com",
            "taboola.com",
            "outbrain.com",
            "criteo.com",
            "scorecardresearch.com",
        ] {
            assert!(TRACKER_DOMAINS.contains(&d), "missing {d}");
        }
    }

    #[test]
    fn patterns_cover_apex_and_subdomains() {
        let p = blocked_url_patterns();
        assert_eq!(p.len(), TRACKER_DOMAINS.len() * 2);
        assert!(p.contains(&"*://doubleclick.net/*".to_string()));
        assert!(p.contains(&"*://*.doubleclick.net/*".to_string()));
    }

    #[test]
    fn turbo_patterns_cover_heavy_assets_only() {
        let p = turbo_blocked_url_patterns();
        assert_eq!(p.len(), 23);
        for ext in [
            "png", "jpg", "jpeg", "gif", "webp", "svg", "ico", "woff", "woff2",
        ] {
            assert!(p.contains(&format!("*.{ext}")), "missing {ext}");
            assert!(p.contains(&format!("*.{ext}?*")), "missing {ext} query");
        }
        for ext in ["ttf", "otf", "mp4", "webm", "mp3"] {
            assert!(p.contains(&format!("*.{ext}")), "missing {ext}");
        }
        for ext in ["js", "css", "html", "json"] {
            assert!(!p.iter().any(|x| x.contains(&format!(".{ext}"))));
        }
    }

    #[test]
    fn agent_list_combines_all_sources() {
        let trackers = blocked_url_patterns();
        let assets = turbo_blocked_url_patterns();
        let media = media_boost_url_patterns();
        for t in [false, true] {
            for mode in [LoadMode::Standard, LoadMode::Turbo] {
                for boost in [false, true] {
                    let mut expected = Vec::new();
                    if t {
                        expected.extend(trackers.clone());
                    }
                    if mode == LoadMode::Turbo {
                        expected.extend(assets.clone());
                    }
                    if boost {
                        expected.extend(media.clone());
                    }
                    assert_eq!(agent_blocked_urls(t, mode, boost), expected);
                }
            }
        }
    }

    /// Chrome's `setBlockedURLs` matching: the literals between `*`s have to occur
    /// in order, anywhere in the URL.
    fn matches(pattern: &str, url: &str) -> bool {
        let mut rest = url;
        pattern.split('*').all(|part| match rest.find(part) {
            Some(i) => {
                rest = &rest[i + part.len()..];
                true
            }
            None => false,
        })
    }

    fn boosted(url: &str) -> bool {
        MEDIA_BOOST_PATTERNS.iter().any(|p| matches(p, url))
    }

    #[test]
    fn media_boost_covers_naver_and_youtube_telemetry() {
        for url in [
            "https://siape.veta.naver.com/openrtb",
            "https://ssl.pstatic.net/melona/libs/1.js",
            "https://nlog.naver.com/n",
            "https://cc.naver.com/cc?a=1",
            "https://m.ad.search.naver.com/search",
            "https://displayad.ad.naver.com/x",
            "https://wet.naver.com/wet",
            "https://s.youtube.com/api/stats/qoe",
            "https://www.youtube.com/pcs/activeview?xai=1",
            "https://static.doubleclick.net/instream/ad_status.js",
            "https://pagead2.googlesyndication.com/pagead/gen_204",
            "https://www.googleadservices.com/pagead/conversion",
            "https://jnn-pa.googleapis.com/$rpc/x",
            "https://www.gstatic.com/cv/js/sender/v1/cast_sender.js",
            "https://gfp.veta.naver.com/adcall?u=1",
            "https://veta.naver.com/call",
            "https://nam.veta.naver.com/vas",
            "https://lcs.naver.com/m?u=1",
            "https://wcs.naver.net/wcslog.js",
            "https://ntm.pstatic.net/scripts/ntm.js",
            "https://adcr.naver.com/adcr?x=1",
            "https://tivan.naver.com/sc2/1",
            "https://ssl.pstatic.net/tveta/libs/glad/prod/gfp-core.js",
            "https://www.youtube.com/api/stats/watchtime?ns=yt",
            "https://www.youtube.com/youtubei/v1/log_event?alt=json",
            "https://m.youtube.com/pagead/adview",
            "https://www.youtube.com/ptracking?ei=1",
            "https://play.google.com/log?format=json",
            "https://googleads.g.doubleclick.net/pagead/id",
        ] {
            assert!(boosted(url), "not covered: {url}");
        }
    }

    #[test]
    fn media_boost_never_matches_video_streams_or_pages() {
        for p in MEDIA_BOOST_PATTERNS {
            assert!(!p.contains("googlevideo"), "{p}");
        }
        for url in [
            "https://googlevideo.com/videoplayback?expire=1",
            "https://rr3---sn-ab5l6nrr.googlevideo.com/videoplayback?expire=1&itag=248&mime=video%2Fwebm",
            "https://rr1---sn-ab5sznze.googlevideo.com/videoplayback?id=o-A&range=0-65535",
            "https://rr5---sn-ab5l6n67.googlevideo.com/initplayback?source=youtube",
            "https://manifest.googlevideo.com/api/manifest/dash/expire/1",
            "https://redirector.googlevideo.com/videoplayback",
            "https://www.youtube.com/watch?v=abc",
            "https://www.youtube.com/youtubei/v1/player",
            "https://www.youtube.com/api/timedtext?v=abc",
            "https://www.naver.com/",
            "https://ssl.pstatic.net/static/common/logo.png",
            "https://search.naver.com/search.naver?query=a",
            "https://www.youtube.com/youtubei/v1/next",
            "https://www.gstatic.com/youtube/img/logo.svg",
            "https://youtubei.googleapis.com/youtubei/v1/player",
        ] {
            assert!(!boosted(url), "wrongly blocked: {url}");
        }
    }

    fn social_blocked(url: &str) -> bool {
        SOCIAL_BOOST_PATTERNS.iter().any(|p| matches(p, url))
    }

    #[test]
    fn social_patterns_cover_telemetry() {
        for url in [
            "https://graph.instagram.com/logging_client_events",
            "https://i.instagram.com/api/v1/logs/client_event/",
            "https://www.threads.net/ajax/bz?__a=1",
            "https://threads.net/ajax/bz",
            "https://www.threads.com/ajax/bz",
            "https://x.com/i/api/1.1/jot/client_event.json",
            "https://api.x.com/i/api/1.1/jot/error_log.json",
            "https://twitter.com/i/api/1.1/jot/client_event.json",
            "https://analytics.twitter.com/i/adsct",
            "https://mon.tiktokv.com/monitor_browser/collect/batch/",
            "https://mcs-sg.tiktokv.com/v1/list",
            "https://log-va.tiktokv.com/service/2/app_log/",
            "https://analytics.tiktok.com/api/v2/pixel",
        ] {
            assert!(social_blocked(url), "not covered: {url}");
        }
    }

    #[test]
    fn social_patterns_never_block_feed_video_dm_login() {
        for url in [
            "https://www.instagram.com/",
            "https://www.instagram.com/accounts/login/ajax/",
            "https://i.instagram.com/api/v1/feed/timeline/",
            "https://i.instagram.com/api/v1/feed/reels_tray/",
            "https://i.instagram.com/api/v1/direct_v2/inbox/",
            "https://graph.instagram.com/v1/me/media",
            "https://scontent-ssn1-1.cdninstagram.com/v/t50.2886-16/clip.mp4?efg=1",
            "https://scontent.cdninstagram.com/v/t51.2885-15/photo.jpg",
            "https://www.threads.net/",
            "https://www.threads.net/api/graphql",
            "https://www.threads.net/login",
            "https://x.com/home",
            "https://x.com/i/api/graphql/abc/HomeTimeline",
            "https://x.com/i/api/1.1/dm/inbox_initial_state.json",
            "https://x.com/i/api/1.1/account/login.json",
            "https://x.com/i/api/1.1/onboarding/task.json",
            "https://twitter.com/i/api/2/timeline/home.json",
            "https://video.twimg.com/ext_tw_video/1/pu/vid/avc1/720x1280/a.mp4",
            "https://video.twimg.com/amplify_video/1/pl/a.m3u8",
            "https://pbs.twimg.com/media/abc.jpg",
            "https://ton.twitter.com/i/ton/data/dm/1.jpg",
            "https://www.tiktok.com/foryou",
            "https://www.tiktok.com/api/recommend/item_list/?aid=1988",
            "https://www.tiktok.com/api/im/msg/list",
            "https://www.tiktok.com/login",
            "https://v16-webapp-prime.tiktok.com/video/tos/useast2a/x/?a=1988",
            "https://v19.tiktokcdn.com/abc/video.mp4",
            "https://p16-sign.tiktokcdn.com/obj/a.jpeg",
            "https://webcast.tiktok.com/webcast/im/fetch/",
            "https://api16-normal-useast5.tiktokv.com/aweme/v1/feed/",
        ] {
            assert!(!social_blocked(url), "wrongly blocked: {url}");
        }
    }

    #[test]
    fn expert_lists() {
        assert!(expert_blocked_urls(ExpertKind::Pure, true).is_empty());
        let social = expert_blocked_urls(ExpertKind::Social, true);
        assert!(social.starts_with(&blocked_url_patterns()));
        assert!(social.ends_with(&social_boost_url_patterns()));
        assert_eq!(
            expert_blocked_urls(ExpertKind::Social, false),
            social_boost_url_patterns()
        );
        assert!(expert_blocked_urls(ExpertKind::AgentTurbo, false)
            .ends_with(&turbo_blocked_url_patterns()));
        assert!(
            expert_blocked_urls(ExpertKind::Media, false).ends_with(&media_boost_url_patterns())
        );
    }

    #[test]
    fn host_matching() {
        assert!(is_blocked_url("https://doubleclick.net/x"));
        assert!(is_blocked_url("https://stats.g.doubleclick.net/r/collect"));
        assert!(is_blocked_url(
            "https://connect.facebook.net/en_US/fbevents.js"
        ));
        assert!(!is_blocked_url("https://notdoubleclick.net/x"));
        assert!(!is_blocked_url("https://doubleclick.net.example.com/"));
        assert!(!is_blocked_url("https://example.com/?u=doubleclick.net"));
        assert!(!is_blocked_url("about:blank"));
        assert!(!is_blocked_url("not a url"));
    }
}
