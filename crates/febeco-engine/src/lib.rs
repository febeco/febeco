//! Direct Rust CDP browser engine (AXTree snapshot, act, diff, run, tracker blocking, tab isolation).
pub mod avif;
mod blocklist;
mod cdp;
mod diff;
mod engine;
mod firewall_badge;
mod http;
mod input;
mod screenshot;
mod scripts;
mod snapshot;

pub use blocklist::{
    blocked_url_patterns, is_blocked_url, media_boost_url_patterns, turbo_blocked_url_patterns,
    MEDIA_BOOST_PATTERNS, TRACKER_DOMAINS, TURBO_ASSET_PATTERNS,
};
pub use diff::{render_compact_delta, structured_diff, StructuredDelta};
pub use engine::CdpEngine;
pub use febeco_contracts::{BrowserBackend, FebecoError, FebecoResult, LoadMode};
pub use firewall_badge::{firewall_badge_script, FirewallBadge, FIREWALL_SUMMARY_MAX_CHARS};
pub use screenshot::{dirty_rect_clip, is_avif};
