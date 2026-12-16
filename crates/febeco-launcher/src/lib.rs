//! Lightweight Chrome/Chromium launcher & profile session inheritance.

mod args;
mod branding;
mod discovery;
mod isolation;
mod pool;
mod process;
mod session;
#[cfg(test)]
mod test_util;

pub use args::{build_lightweight_args, build_lightweight_args_for_os, TargetOs};
pub use branding::{brand_runtime, rebrand_pak, PRODUCT_NAME};
pub use discovery::{
    find_chrome_binary, is_chrome_for_testing, CFT_MARKER_FILE, CHROMIUM_BIN_ENV,
    CHROMIUM_ROOT_ENV, THIN_FORK_BIN, THIN_FORK_DEFAULT_ROOT,
};
pub use febeco_contracts::{FebecoError, FebecoResult, LaunchConfig, LaunchInfo};
pub use isolation::{ensure_isolated_profile, protected_profile_dirs};
pub use pool::{
    plan_pool_slots, recommended_pool_size, PoolSlotPlan, WarmChromePool, WarmPoolConfig,
    DEFAULT_POOL_BASE_PORT,
};
pub use process::{launch, RunningBrowser};
pub use session::inherit_session;
