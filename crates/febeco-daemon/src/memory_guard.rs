//! Browser working-set trimmer and Linux `/proc` RSS memory guard.
//!
//! - On Windows this calls `K32EmptyWorkingSet` and `K32GetProcessMemoryInfo`
//!   (kernel32) through direct FFI, so no external crate is needed.
//! - On Linux this scans `/proc/<pid>/comm` and `/proc/<pid>/statm` directly
//!   without spawning subprocesses to track browser RSS and drive the idle-tab
//!   discard policy.
//! - Other platforms get a stub that reports zero processes.

use std::path::Path;

use febeco_contracts::MemoryGuardStats;
use serde::Serialize;

const BYTES_PER_MB: f64 = 1024.0 * 1024.0;
const LINUX_COMM_MAX_LEN: usize = 15;

/// Process image names whose working sets are trimmed on Windows.
#[cfg_attr(not(windows), allow(dead_code))]
pub const TARGET_PROCESSES: &[&str] = &["febeco-runtime.exe", "chrome.exe", "febeco.exe"];

/// Process names tracked in `/proc/<pid>/comm` on Linux.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub const LINUX_TARGET_PROCESSES: &[&str] = &[
    "febeco-runtime",
    "chrome",
    "chromium",
    "febeco",
    "febeco-browser",
];

/// Default RSS threshold (MB) above which idle tabs become eligible for discard.
pub const DEFAULT_IDLE_DISCARD_THRESHOLD_MB: f64 = 1500.0;

/// Default minimum number of idle tabs before discarding.
pub const DEFAULT_MIN_IDLE_TABS: usize = 2;

/// Snapshot of discovered browser processes and total resident memory (MB).
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize)]
pub struct LinuxMemorySnapshot {
    pub process_count: usize,
    pub total_rss_mb: f64,
}

/// Policy deciding when idle tabs should be discarded under memory pressure.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct MemoryGuardPolicy {
    pub idle_discard_threshold_mb: f64,
    pub min_idle_tabs: usize,
}

impl Default for MemoryGuardPolicy {
    fn default() -> Self {
        Self {
            idle_discard_threshold_mb: DEFAULT_IDLE_DISCARD_THRESHOLD_MB,
            min_idle_tabs: DEFAULT_MIN_IDLE_TABS,
        }
    }
}

/// Builds the stats record from before/after totals in bytes.
pub fn build_stats(
    processes_trimmed: usize,
    before_bytes: u64,
    after_bytes: u64,
    elapsed_ms: f64,
) -> MemoryGuardStats {
    let before_mb = before_bytes as f64 / BYTES_PER_MB;
    let after_mb = after_bytes as f64 / BYTES_PER_MB;
    let saved_mb = (before_mb - after_mb).max(0.0);
    let saved_pct = if before_mb > 0.0 {
        saved_mb / before_mb * 100.0
    } else {
        0.0
    };
    MemoryGuardStats {
        processes_trimmed,
        before_mb,
        after_mb,
        saved_mb,
        saved_pct,
        elapsed_ms,
    }
}

/// True when `name` is one of [`TARGET_PROCESSES`] (case-insensitive).
#[cfg_attr(not(windows), allow(dead_code))]
pub fn is_target(name: &str) -> bool {
    TARGET_PROCESSES
        .iter()
        .any(|t| t.eq_ignore_ascii_case(name))
}

/// True when a Linux `/proc/<pid>/comm` value matches [`LINUX_TARGET_PROCESSES`]
/// (exact name or 15-char `/proc/<pid>/comm` truncation, case-insensitive).
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub fn is_linux_target(comm: &str) -> bool {
    let name = comm.trim();
    if name.is_empty() {
        return false;
    }
    // Ubuntu/Debian `chromium-browser` truncates to 15 chars in `/proc/<pid>/comm`.
    if name.eq_ignore_ascii_case("chromium-browse") {
        return true;
    }
    LINUX_TARGET_PROCESSES.iter().any(|&target| {
        let truncated = &target[..target.len().min(LINUX_COMM_MAX_LEN)];
        name.eq_ignore_ascii_case(target) || name.eq_ignore_ascii_case(truncated)
    })
}

/// Parses `/proc/<pid>/statm` (`size resident shared ...`) and returns resident
/// set size in bytes (`resident_pages * page_size`).
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub fn parse_statm_rss_bytes(statm: &str, page_size: u64) -> Option<u64> {
    let resident_pages: u64 = statm.split_whitespace().nth(1)?.parse().ok()?;
    resident_pages.checked_mul(page_size)
}

/// Returns true when browser RSS and idle tab count meet `policy` thresholds.
pub fn should_discard_idle_tabs(rss_mb: f64, idle_tabs: usize, policy: &MemoryGuardPolicy) -> bool {
    if !rss_mb.is_finite()
        || !policy.idle_discard_threshold_mb.is_finite()
        || policy.idle_discard_threshold_mb <= 0.0
        || idle_tabs == 0
    {
        return false;
    }
    rss_mb >= policy.idle_discard_threshold_mb && idle_tabs >= policy.min_idle_tabs
}

/// Scans a procfs directory (normally `/proc`) for Linux target browser
/// processes and returns `(process_count, total_rss_bytes)`.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub fn scan_proc_dir(proc_root: &Path, page_size: u64) -> (usize, u64) {
    let Ok(entries) = std::fs::read_dir(proc_root) else {
        return (0, 0);
    };
    let mut process_count = 0usize;
    let mut total_rss_bytes = 0u64;
    for entry in entries.flatten() {
        let file_name = entry.file_name();
        let Some(name) = file_name.to_str() else {
            continue;
        };
        if name.is_empty() || !name.bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        let pid_dir = entry.path();
        let Ok(comm) = std::fs::read_to_string(pid_dir.join("comm")) else {
            continue;
        };
        if !is_linux_target(&comm) {
            continue;
        }
        let Ok(statm) = std::fs::read_to_string(pid_dir.join("statm")) else {
            continue;
        };
        if let Some(rss_bytes) = parse_statm_rss_bytes(&statm, page_size) {
            process_count += 1;
            total_rss_bytes = total_rss_bytes.saturating_add(rss_bytes);
        }
    }
    (process_count, total_rss_bytes)
}

/// Samples Linux browser process count and total RSS MB from `/proc`.
/// On non-Linux platforms this returns an empty snapshot.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub fn sample_linux_browser_memory() -> LinuxMemorySnapshot {
    #[cfg(target_os = "linux")]
    {
        imp::sample_browser_memory()
    }
    #[cfg(not(target_os = "linux"))]
    {
        LinuxMemorySnapshot::default()
    }
}

/// Samples browser process count and resident memory on the current platform.
pub fn sample_browser_memory() -> LinuxMemorySnapshot {
    #[cfg(target_os = "linux")]
    {
        sample_linux_browser_memory()
    }
    #[cfg(not(target_os = "linux"))]
    {
        imp::sample_browser_memory()
    }
}

/// Trims (Windows) or samples (Linux) browser process memory and returns stats.
pub fn trim_browser_memory() -> MemoryGuardStats {
    imp::trim_browser_memory()
}

#[cfg(windows)]
mod imp {
    use super::{build_stats, is_target, LinuxMemorySnapshot, BYTES_PER_MB};
    use febeco_contracts::MemoryGuardStats;
    use std::ffi::c_void;
    use std::time::Instant;

    type Handle = *mut c_void;
    const INVALID_HANDLE_VALUE: Handle = -1isize as Handle;
    const TH32CS_SNAPPROCESS: u32 = 0x2;
    const PROCESS_QUERY_INFORMATION: u32 = 0x0400;
    const PROCESS_SET_QUOTA: u32 = 0x0100;

    #[repr(C)]
    struct ProcessEntry32W {
        dw_size: u32,
        cnt_usage: u32,
        th32_process_id: u32,
        th32_default_heap_id: usize,
        th32_module_id: u32,
        cnt_threads: u32,
        th32_parent_process_id: u32,
        pc_pri_class_base: i32,
        dw_flags: u32,
        sz_exe_file: [u16; 260],
    }

    #[repr(C)]
    struct ProcessMemoryCounters {
        cb: u32,
        page_fault_count: u32,
        peak_working_set_size: usize,
        working_set_size: usize,
        quota_peak_paged_pool_usage: usize,
        quota_paged_pool_usage: usize,
        quota_peak_non_paged_pool_usage: usize,
        quota_non_paged_pool_usage: usize,
        pagefile_usage: usize,
        peak_pagefile_usage: usize,
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn CreateToolhelp32Snapshot(flags: u32, pid: u32) -> Handle;
        fn Process32FirstW(snapshot: Handle, entry: *mut ProcessEntry32W) -> i32;
        fn Process32NextW(snapshot: Handle, entry: *mut ProcessEntry32W) -> i32;
        fn OpenProcess(access: u32, inherit: i32, pid: u32) -> Handle;
        fn CloseHandle(handle: Handle) -> i32;
        fn K32EmptyWorkingSet(process: Handle) -> i32;
        fn K32GetProcessMemoryInfo(
            process: Handle,
            counters: *mut ProcessMemoryCounters,
            cb: u32,
        ) -> i32;
    }

    fn target_pids() -> Vec<u32> {
        let mut pids = Vec::new();
        // SAFETY: plain Win32 snapshot enumeration; the handle is closed below
        // and `entry` is a correctly sized, initialised out-parameter.
        unsafe {
            let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
            if snap == INVALID_HANDLE_VALUE || snap.is_null() {
                return pids;
            }
            let mut entry: ProcessEntry32W = std::mem::zeroed();
            entry.dw_size = std::mem::size_of::<ProcessEntry32W>() as u32;
            let mut ok = Process32FirstW(snap, &mut entry);
            while ok != 0 {
                let len = entry
                    .sz_exe_file
                    .iter()
                    .position(|&c| c == 0)
                    .unwrap_or(entry.sz_exe_file.len());
                let name = String::from_utf16_lossy(&entry.sz_exe_file[..len]);
                if is_target(&name) {
                    pids.push(entry.th32_process_id);
                }
                ok = Process32NextW(snap, &mut entry);
            }
            CloseHandle(snap);
        }
        pids
    }

    /// # Safety
    /// `handle` must be a valid process handle.
    unsafe fn working_set(handle: Handle) -> Option<u64> {
        let mut c: ProcessMemoryCounters = std::mem::zeroed();
        c.cb = std::mem::size_of::<ProcessMemoryCounters>() as u32;
        (K32GetProcessMemoryInfo(handle, &mut c, c.cb) != 0).then_some(c.working_set_size as u64)
    }

    pub fn sample_browser_memory() -> LinuxMemorySnapshot {
        let (mut count, mut total_bytes) = (0usize, 0u64);
        for pid in target_pids() {
            // SAFETY: handle comes from OpenProcess and is closed on every path.
            unsafe {
                let h = OpenProcess(PROCESS_QUERY_INFORMATION, 0, pid);
                if h.is_null() {
                    continue;
                }
                if let Some(ws) = working_set(h) {
                    count += 1;
                    total_bytes = total_bytes.saturating_add(ws);
                }
                CloseHandle(h);
            }
        }
        LinuxMemorySnapshot {
            process_count: count,
            total_rss_mb: total_bytes as f64 / BYTES_PER_MB,
        }
    }

    pub fn trim_browser_memory() -> MemoryGuardStats {
        let start = Instant::now();
        let (mut trimmed, mut before, mut after) = (0usize, 0u64, 0u64);
        for pid in target_pids() {
            // SAFETY: handle comes from OpenProcess and is closed on every path.
            unsafe {
                let h = OpenProcess(PROCESS_QUERY_INFORMATION | PROCESS_SET_QUOTA, 0, pid);
                if h.is_null() {
                    continue;
                }
                if let Some(b) = working_set(h) {
                    if K32EmptyWorkingSet(h) != 0 {
                        trimmed += 1;
                        before += b;
                        after += working_set(h).unwrap_or(b);
                    }
                }
                CloseHandle(h);
            }
        }
        build_stats(
            trimmed,
            before,
            after,
            start.elapsed().as_secs_f64() * 1000.0,
        )
    }
}

#[cfg(target_os = "linux")]
mod imp {
    use super::{build_stats, scan_proc_dir, LinuxMemorySnapshot, BYTES_PER_MB};
    use febeco_contracts::MemoryGuardStats;
    use std::ffi::c_int;
    use std::path::Path;
    use std::time::Instant;

    extern "C" {
        fn getpagesize() -> c_int;
    }

    fn page_size_bytes() -> u64 {
        // SAFETY: `getpagesize` is a thread-safe libc call with no preconditions.
        let size = unsafe { getpagesize() };
        if size > 0 {
            size as u64
        } else {
            4096
        }
    }

    pub fn sample_browser_memory() -> LinuxMemorySnapshot {
        let (process_count, total_bytes) = scan_proc_dir(Path::new("/proc"), page_size_bytes());
        LinuxMemorySnapshot {
            process_count,
            total_rss_mb: total_bytes as f64 / BYTES_PER_MB,
        }
    }

    pub fn trim_browser_memory() -> MemoryGuardStats {
        let start = Instant::now();
        let page_size = page_size_bytes();
        let proc_root = Path::new("/proc");
        let (process_count, before_bytes) = scan_proc_dir(proc_root, page_size);
        let after_bytes = if process_count > 0 {
            let (_, after) = scan_proc_dir(proc_root, page_size);
            after
        } else {
            0
        };
        build_stats(
            process_count,
            before_bytes,
            after_bytes,
            start.elapsed().as_secs_f64() * 1000.0,
        )
    }
}

#[cfg(not(any(windows, target_os = "linux")))]
mod imp {
    use super::{build_stats, LinuxMemorySnapshot};
    use febeco_contracts::MemoryGuardStats;

    pub fn sample_browser_memory() -> LinuxMemorySnapshot {
        LinuxMemorySnapshot::default()
    }

    pub fn trim_browser_memory() -> MemoryGuardStats {
        build_stats(0, 0, 0, 0.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    struct TempProcDir(PathBuf);

    impl TempProcDir {
        fn new(tag: &str) -> Self {
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or_default();
            let dir = std::env::temp_dir().join(format!(
                "febeco-memguard-{tag}-{}-{nanos}",
                std::process::id()
            ));
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        fn add_proc(&self, pid: &str, comm: &str, statm: Option<&str>) {
            let p = self.0.join(pid);
            std::fs::create_dir_all(&p).unwrap();
            std::fs::write(p.join("comm"), comm).unwrap();
            if let Some(s) = statm {
                std::fs::write(p.join("statm"), s).unwrap();
            }
        }
    }

    impl Drop for TempProcDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn stats_compute_savings() {
        let s = build_stats(3, 200 * 1024 * 1024, 50 * 1024 * 1024, 4.0);
        assert_eq!(s.processes_trimmed, 3);
        assert!((s.before_mb - 200.0).abs() < 1e-9);
        assert!((s.saved_mb - 150.0).abs() < 1e-9);
        assert!((s.saved_pct - 75.0).abs() < 1e-9);
    }

    #[test]
    fn stats_never_negative_or_nan() {
        let grew = build_stats(1, 10, 20, 0.0);
        assert_eq!(grew.saved_mb, 0.0);
        let empty = build_stats(0, 0, 0, 0.0);
        assert_eq!(empty.saved_pct, 0.0);
    }

    #[test]
    fn target_names_match_case_insensitively() {
        assert!(is_target("Chrome.EXE"));
        assert!(is_target("febeco.exe"));
        assert!(!is_target("notepad.exe"));
    }

    #[test]
    fn linux_target_names_match_exact_and_truncated_comm() {
        for expected in [
            "chrome",
            "chrome\n",
            "Chrome",
            "chromium",
            "chromium-browse",
            "chromium-browse\n",
            "febeco",
            "febeco-browser",
            "febeco-browser\n",
            "  FEBECO-BROWSER  ",
        ] {
            assert!(
                is_linux_target(expected),
                "expected target match for {expected:?}"
            );
        }
        for rejected in [
            "",
            "   \n",
            "firefox",
            "systemd",
            "chromedriver",
            "febeco-daemon",
            "febeco-a1b2c3d4",
        ] {
            assert!(
                !is_linux_target(rejected),
                "expected rejection for {rejected:?}"
            );
        }
    }

    #[test]
    fn statm_parser_extracts_resident_bytes_and_rejects_malformed() {
        assert_eq!(
            parse_statm_rss_bytes("12345 256 100 10 0 200 0\n", 4096),
            Some(256 * 4096)
        );
        assert_eq!(
            parse_statm_rss_bytes("  100\t512  ", 65536),
            Some(512 * 65536)
        );
        assert_eq!(parse_statm_rss_bytes("100 0 0 0 0 0 0", 4096), Some(0));
        assert_eq!(parse_statm_rss_bytes("", 4096), None);
        assert_eq!(parse_statm_rss_bytes("100", 4096), None);
        assert_eq!(parse_statm_rss_bytes("100 notanumber 0", 4096), None);
        assert_eq!(parse_statm_rss_bytes("100 -5 0", 4096), None);
        assert_eq!(
            parse_statm_rss_bytes(&format!("1 {}", u64::MAX), 4096),
            None
        );
    }

    #[test]
    fn idle_tab_discard_policy_respects_thresholds_and_bounds() {
        let default = MemoryGuardPolicy::default();
        assert_eq!(default.idle_discard_threshold_mb, 1500.0);
        assert_eq!(default.min_idle_tabs, 2);

        // Exact threshold and above.
        assert!(should_discard_idle_tabs(1500.0, 2, &default));
        assert!(should_discard_idle_tabs(2400.5, 5, &default));

        // Below RSS threshold or below min_idle_tabs.
        assert!(!should_discard_idle_tabs(1499.9, 5, &default));
        assert!(!should_discard_idle_tabs(2400.0, 1, &default));
        assert!(!should_discard_idle_tabs(2400.0, 0, &default));

        // Never discard when zero idle tabs exist, even if min_idle_tabs is 0.
        let zero_min = MemoryGuardPolicy {
            idle_discard_threshold_mb: 512.0,
            min_idle_tabs: 0,
        };
        assert!(!should_discard_idle_tabs(1024.0, 0, &zero_min));
        assert!(should_discard_idle_tabs(1024.0, 1, &zero_min));

        // Non-finite or non-positive inputs safely return false.
        assert!(!should_discard_idle_tabs(f64::NAN, 4, &default));
        assert!(!should_discard_idle_tabs(f64::INFINITY, 4, &default));
        let disabled = MemoryGuardPolicy {
            idle_discard_threshold_mb: 0.0,
            min_idle_tabs: 1,
        };
        assert!(!should_discard_idle_tabs(2000.0, 4, &disabled));
    }

    #[test]
    fn proc_scanner_sums_only_matching_browser_processes() {
        let proc = TempProcDir::new("scan");
        proc.add_proc("101", "chrome\n", Some("1000 256 100 0 0 0 0\n"));
        proc.add_proc("102", "febeco-browser\n", Some("2000 512 50 0 0 0 0\n"));
        proc.add_proc("103", "chromium-browse\n", Some("500 128 10 0 0 0 0\n"));
        proc.add_proc("104", "firefox\n", Some("9000 4096 0 0 0 0 0\n"));
        // Matching comm with missing or corrupt statm is skipped safely.
        proc.add_proc("105", "chrome\n", None);
        proc.add_proc("106", "febeco\n", Some("corrupt"));
        // Non-numeric procfs entries are ignored.
        std::fs::write(proc.0.join("cpuinfo"), "processor : 0").unwrap();
        std::fs::create_dir_all(proc.0.join("self")).unwrap();

        let (count, bytes) = scan_proc_dir(&proc.0, 4096);
        assert_eq!(count, 3);
        assert_eq!(bytes, (256 + 512 + 128) * 4096);
    }

    #[test]
    fn sample_linux_memory_is_consistent() {
        let snap = sample_linux_browser_memory();
        assert!(snap.total_rss_mb.is_finite() && snap.total_rss_mb >= 0.0);
        if snap.process_count == 0 {
            assert_eq!(snap.total_rss_mb, 0.0);
        }
    }

    #[test]
    fn trim_runs_and_is_consistent() {
        let s = trim_browser_memory();
        assert!(s.after_mb >= 0.0 && s.saved_mb >= 0.0);
        assert!(s.saved_pct >= 0.0 && s.saved_pct <= 100.0);
        if s.processes_trimmed == 0 {
            assert_eq!(s.before_mb, 0.0);
        }
    }
}
