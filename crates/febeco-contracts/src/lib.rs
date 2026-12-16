use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use thiserror::Error;

pub mod context_vault;

#[derive(Debug, Error)]
pub enum FebecoError {
    #[error("chrome binary not found: {0}")]
    ChromeNotFound(String),
    #[error("failed to launch chrome: {0}")]
    LaunchFailed(String),
    #[error("cdp error: {0}")]
    Cdp(String),
    #[error("tab not found: {0}")]
    TabNotFound(String),
    #[error("element ref not found: {0}")]
    RefNotFound(String),
    #[error("operation timed out: {0}")]
    Timeout(String),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("protocol error: {0}")]
    Protocol(String),
    #[error("internal error: {0}")]
    Internal(String),
}

pub type FebecoResult<T> = Result<T, FebecoError>;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum LoadMode {
    #[default]
    Standard,
    Turbo,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum GpuTier {
    NvidiaBlackwellFp4,
    NvidiaAdaFp8,
    NvidiaCudaInt4,
    GenericGpuVulkan,
    #[default]
    CpuOnly,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
pub struct FeatureToggles {
    #[serde(default)]
    pub block_bloat: bool,
    #[serde(default)]
    pub media_boost: bool,
    #[serde(default)]
    pub turbo: bool,
    #[serde(default)]
    pub pro_accel: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct HardwareProfile {
    pub gpu_name: String,
    pub vram_mb: u64,
    pub tier: GpuTier,
    pub has_cuda_dll: bool,
    pub has_tensorrt_dll: bool,
    pub recommended_quant: String,
    pub hw_video_decode: bool,
    pub probe_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct AccelPluginInfo {
    pub loaded: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub plugin_path: Option<PathBuf>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub plugin_version: Option<String>,
    pub active_backend: String,
    pub active_quant: String,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, Default, PartialEq)]
pub struct GpuFrameHandle {
    pub shared_handle: u64,
    pub width: u32,
    pub height: u32,
    pub dxgi_format: u32,
    pub capture_ms: f64,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, Default, PartialEq)]
pub struct AccelProfTimings {
    pub interop_ms: f64,
    pub infer_ms: f64,
    pub post_ms: f64,
    pub ax_overlap_ms: f64,
    pub total_ms: f64,
    pub zero_copy: bool,
    pub cuda_graph: bool,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, Default, PartialEq, Eq)]
pub struct AccelProfileFlags {
    pub tf32: bool,
    pub fp8: bool,
    pub nvfp4: bool,
    pub cuda_graph: bool,
    pub direct_io: bool,
    pub pinned_io: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
pub struct ProactiveSuggestion {
    pub kind: String,
    pub title: String,
    pub action_hint: String,
    pub confidence: f32,
    pub elapsed_ms: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LaunchConfig {
    pub chrome_path: Option<PathBuf>,
    pub profile_dir: PathBuf,
    pub port: u16,
    pub inherit_profile: Option<PathBuf>,
    pub block_bloat: bool,
    pub headless: bool,
    #[serde(default)]
    pub turbo: bool,
    #[serde(default)]
    pub media_boost: bool,
    #[serde(default)]
    pub pro_accel: bool,
    #[serde(default)]
    pub gpu_tier: Option<GpuTier>,
    #[serde(default)]
    pub extra_args: Vec<String>,
}

impl Default for LaunchConfig {
    fn default() -> Self {
        Self {
            chrome_path: None,
            profile_dir: std::env::temp_dir().join("febeco-profile"),
            port: 9222,
            inherit_profile: None,
            block_bloat: false,
            headless: false,
            turbo: false,
            media_boost: false,
            pro_accel: false,
            gpu_tier: None,
            extra_args: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LaunchInfo {
    pub pid: u32,
    pub port: u16,
    pub ws_debugger_url: String,
    pub browser_version: String,
    pub chrome_path: PathBuf,
    pub profile_dir: PathBuf,
    pub startup_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TabInfo {
    pub id: String,
    pub title: String,
    pub url: String,
    pub is_agent_tab: bool,
    pub active: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SnapshotNode {
    pub ref_id: String,
    pub role: String,
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
    pub focused: bool,
    pub backend_node_id: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SnapshotResult {
    pub tab_id: String,
    pub url: String,
    pub title: String,
    pub nodes: Vec<SnapshotNode>,
    pub elapsed_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ActionRequest {
    Click {
        ref_id: String,
    },
    Type {
        ref_id: String,
        text: String,
        #[serde(default)]
        clear_first: bool,
    },
    Press {
        key: String,
    },
    Scroll {
        delta_y: i32,
    },
    Select {
        ref_id: String,
        value: String,
    },
    Batch {
        actions: Vec<ActionRequest>,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct DiffSummary {
    pub url_changed: bool,
    pub new_url: String,
    pub added_nodes: usize,
    pub removed_nodes: usize,
    pub changed_nodes: usize,
    pub summary: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ActionResult {
    pub ok: bool,
    pub diff: DiffSummary,
    pub elapsed_ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RunScriptResult {
    pub ok: bool,
    pub value: serde_json::Value,
    pub elapsed_ms: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct BlockStats {
    pub blocked_requests: u64,
    pub enabled: bool,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum ScreenshotFormat {
    #[default]
    Png,
    Jpeg,
    Webp,
}

impl ScreenshotFormat {
    pub fn mime_type(self) -> &'static str {
        match self {
            Self::Png => "image/png",
            Self::Jpeg => "image/jpeg",
            Self::Webp => "image/webp",
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub struct ScreenshotOptions {
    #[serde(default)]
    pub format: ScreenshotFormat,
    #[serde(default = "default_screenshot_quality")]
    pub quality: u8,
    #[serde(default)]
    pub max_width: Option<u32>,
    #[serde(default)]
    pub skip_if_unchanged: bool,
}

fn default_screenshot_quality() -> u8 {
    82
}

impl Default for ScreenshotOptions {
    fn default() -> Self {
        Self {
            format: ScreenshotFormat::Png,
            quality: default_screenshot_quality(),
            max_width: None,
            skip_if_unchanged: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScreenshotResult {
    pub bytes: Vec<u8>,
    pub mime_type: String,
    pub width: u32,
    pub height: u32,
    pub unchanged: bool,
    pub elapsed_ms: f64,
    pub backend: String,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum CollabMode {
    #[default]
    Idle,
    Working,
    NeedsHuman,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
pub struct CollabState {
    pub mode: CollabMode,
    pub label: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, Default, PartialEq, Eq)]
pub struct PdfOptions {
    #[serde(default)]
    pub landscape: bool,
    #[serde(default = "default_print_background")]
    pub print_background: bool,
}

fn default_print_background() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
pub struct DiscardReport {
    pub discarded_tabs: Vec<String>,
    pub skipped_tabs: Vec<String>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum ExpertKind {
    #[default]
    Pure,
    Media,
    Social,
    AgentTurbo,
}

impl ExpertKind {
    pub fn badge_label(self) -> &'static str {
        match self {
            Self::Pure => "Pure",
            Self::Media => "Media",
            Self::Social => "Social",
            Self::AgentTurbo => "Turbo",
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum RouterMode {
    #[default]
    AutoMoe,
    PureLocked,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
pub struct TabRouteDecision {
    pub expert: ExpertKind,
    pub host: String,
    pub reason: String,
    pub pure_override: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
pub struct MemoryGuardStats {
    pub processes_trimmed: usize,
    pub before_mb: f64,
    pub after_mb: f64,
    pub saved_mb: f64,
    pub saved_pct: f64,
    pub elapsed_ms: f64,
}

#[async_trait]
pub trait BrowserBackend: Send + Sync {
    async fn list_tabs(&self) -> FebecoResult<Vec<TabInfo>>;
    async fn new_tab(&self, url: Option<&str>, agent_tab: bool) -> FebecoResult<TabInfo>;
    async fn close_tab(&self, tab_id: &str) -> FebecoResult<()>;
    async fn navigate(&self, tab_id: &str, url: &str) -> FebecoResult<TabInfo>;
    async fn snapshot(&self, tab_id: &str) -> FebecoResult<SnapshotResult>;
    /// Returns a compact structured AXTree delta relative to the tab's cached
    /// snapshot (`backendDOMNodeId`-keyed), or `Ok(None)` if no baseline exists.
    async fn snapshot_delta(&self, _tab_id: &str) -> FebecoResult<Option<String>> {
        Ok(None)
    }
    async fn act(&self, tab_id: &str, action: ActionRequest) -> FebecoResult<ActionResult>;
    async fn read_markdown(&self, tab_id: &str) -> FebecoResult<String>;
    async fn grep_page(&self, tab_id: &str, query: &str) -> FebecoResult<Vec<String>>;
    async fn run_script(&self, tab_id: &str, js: &str) -> FebecoResult<RunScriptResult>;
    async fn screenshot_png(&self, tab_id: &str) -> FebecoResult<Vec<u8>>;
    async fn set_tracker_blocking(&self, enabled: bool) -> FebecoResult<BlockStats>;
    async fn block_stats(&self) -> FebecoResult<BlockStats>;
    async fn set_load_mode(&self, mode: LoadMode) -> FebecoResult<LoadMode> {
        Ok(mode)
    }
    async fn load_mode(&self) -> FebecoResult<LoadMode> {
        Ok(LoadMode::Standard)
    }
    async fn set_media_boost(&self, enabled: bool) -> FebecoResult<BlockStats> {
        Ok(BlockStats {
            blocked_requests: 0,
            enabled,
        })
    }
    async fn media_boost(&self) -> FebecoResult<bool> {
        Ok(false)
    }
    async fn screenshot_with_options(
        &self,
        tab_id: &str,
        _opts: ScreenshotOptions,
    ) -> FebecoResult<ScreenshotResult> {
        let t0 = std::time::Instant::now();
        let bytes = self.screenshot_png(tab_id).await?;
        Ok(ScreenshotResult {
            bytes,
            mime_type: ScreenshotFormat::Png.mime_type().to_string(),
            width: 0,
            height: 0,
            unchanged: false,
            elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
            backend: "cdp-png-fallback".to_string(),
        })
    }
    async fn print_pdf(&self, _tab_id: &str, _opts: PdfOptions) -> FebecoResult<Vec<u8>> {
        Err(FebecoError::Protocol(
            "print_pdf not supported by backend".into(),
        ))
    }
    async fn set_collab_state(
        &self,
        _tab_id: &str,
        state: CollabState,
    ) -> FebecoResult<CollabState> {
        Ok(state)
    }
    async fn discard_inactive_tabs(&self, keep_tab_ids: &[String]) -> FebecoResult<DiscardReport> {
        Ok(DiscardReport {
            discarded_tabs: Vec::new(),
            skipped_tabs: keep_tab_ids.to_vec(),
        })
    }
    async fn apply_tab_expert(
        &self,
        _tab_id: &str,
        expert: ExpertKind,
    ) -> FebecoResult<ExpertKind> {
        Ok(expert)
    }
    async fn set_router_mode(&self, mode: RouterMode) -> FebecoResult<RouterMode> {
        Ok(mode)
    }
    async fn router_mode(&self) -> FebecoResult<RouterMode> {
        Ok(RouterMode::AutoMoe)
    }
}
