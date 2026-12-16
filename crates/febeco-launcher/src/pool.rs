//! Warm pool of several isolated Chrome instances with round-robin dispatch.
//!
//! Measured on the reference workstation: two warm Chromes cut latency by
//! 29.9% against one, while four to six made latency worse and used 7.6-10.3 GB
//! of RAM. [`recommended_pool_size`] encodes that sweet spot.

use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

use febeco_contracts::{FebecoError, FebecoResult, LaunchConfig};
use tokio::task::JoinSet;

use crate::{launch, RunningBrowser};

/// Default first DevTools port of a pool; slot `i` uses `base_port + i`.
pub const DEFAULT_POOL_BASE_PORT: u16 = 9230;

/// The number of warm Chromes to keep for a machine with `logical_cpus`.
///
/// 1 up to 4 logical CPUs, 2 up to 32, and 3 above that.
pub fn recommended_pool_size(logical_cpus: usize) -> usize {
    match logical_cpus {
        0..=4 => 1,
        5..=32 => 2,
        _ => 3,
    }
}

/// How to start a [`WarmChromePool`].
#[derive(Debug, Clone)]
pub struct WarmPoolConfig {
    /// Number of browsers.
    pub size: usize,
    /// DevTools port of slot 0; slot `i` uses `base_port + i`.
    pub base_port: u16,
    /// Parent of the per-slot profiles `slot-0`, `slot-1`, ...
    pub base_profile_dir: PathBuf,
    /// Settings shared by every slot; its `port` and `profile_dir` are replaced.
    pub base_launch: LaunchConfig,
}

impl Default for WarmPoolConfig {
    fn default() -> Self {
        let cpus = std::thread::available_parallelism().map_or(1, |n| n.get());
        Self {
            size: recommended_pool_size(cpus),
            base_port: DEFAULT_POOL_BASE_PORT,
            base_profile_dir: std::env::temp_dir().join("febeco-pool"),
            base_launch: LaunchConfig::default(),
        }
    }
}

/// The launch settings of one pool slot.
#[derive(Debug, Clone)]
pub struct PoolSlotPlan {
    pub index: usize,
    pub port: u16,
    pub profile_dir: PathBuf,
    pub config: LaunchConfig,
}

/// One slot per browser, each with its own port and isolated profile directory.
///
/// Slots whose port would pass `u16::MAX` are left out.
pub fn plan_pool_slots(cfg: &WarmPoolConfig) -> Vec<PoolSlotPlan> {
    (0..cfg.size)
        .map_while(|index| {
            let port = u16::try_from(index)
                .ok()
                .and_then(|i| cfg.base_port.checked_add(i))?;
            let profile_dir = cfg.base_profile_dir.join(format!("slot-{index}"));
            let config = LaunchConfig {
                port,
                profile_dir: profile_dir.clone(),
                ..cfg.base_launch.clone()
            };
            Some(PoolSlotPlan {
                index,
                port,
                profile_dir,
                config,
            })
        })
        .collect()
}

/// Lock-free round-robin over a fixed list of ports.
#[derive(Debug, Default)]
struct RoundRobin {
    ports: Vec<u16>,
    next: AtomicUsize,
}

impl RoundRobin {
    fn new(ports: Vec<u16>) -> Self {
        Self {
            ports,
            next: AtomicUsize::new(0),
        }
    }

    fn next(&self) -> Option<u16> {
        if self.ports.is_empty() {
            return None;
        }
        let turn = self.next.fetch_add(1, Ordering::Relaxed);
        Some(self.ports[turn % self.ports.len()])
    }
}

/// Several running browsers, handed out in turn by [`WarmChromePool::next_port`].
///
/// Dropping the pool kills every browser.
#[derive(Debug)]
pub struct WarmChromePool {
    browsers: Vec<RunningBrowser>,
    dispatch: RoundRobin,
}

impl WarmChromePool {
    /// Starts every slot of `cfg` concurrently and waits until all are ready.
    ///
    /// If any slot fails, the ones already started are shut down and the first
    /// error is returned.
    pub async fn launch(cfg: WarmPoolConfig) -> FebecoResult<Self> {
        if cfg.size == 0 {
            return Err(FebecoError::LaunchFailed(
                "pool size must be non-zero".into(),
            ));
        }
        let plans = plan_pool_slots(&cfg);
        if plans.len() != cfg.size {
            return Err(FebecoError::LaunchFailed(format!(
                "{} slots from port {} do not fit below port 65536",
                cfg.size, cfg.base_port
            )));
        }

        let mut tasks = JoinSet::new();
        for plan in plans {
            tasks.spawn(async move { (plan.index, launch(plan.config).await) });
        }
        let mut started = Vec::with_capacity(cfg.size);
        let mut failure = None;
        while let Some(joined) = tasks.join_next().await {
            match joined {
                Ok((index, Ok(browser))) => started.push((index, browser)),
                Ok((index, Err(e))) => {
                    tracing::warn!(index, error = %e, "pool slot failed to launch");
                    failure.get_or_insert(e);
                }
                Err(e) => {
                    failure.get_or_insert(FebecoError::Internal(format!(
                        "pool launch task failed: {e}"
                    )));
                }
            }
        }
        if let Some(e) = failure {
            for (_, mut browser) in started {
                let _ = browser.shutdown().await;
            }
            return Err(e);
        }

        started.sort_by_key(|(index, _)| *index);
        let browsers: Vec<_> = started.into_iter().map(|(_, b)| b).collect();
        let dispatch = RoundRobin::new(browsers.iter().map(|b| b.info.port).collect());
        Ok(Self { browsers, dispatch })
    }

    pub fn len(&self) -> usize {
        self.browsers.len()
    }

    pub fn is_empty(&self) -> bool {
        self.browsers.is_empty()
    }

    /// The DevTools ports, in slot order.
    pub fn ports(&self) -> Vec<u16> {
        self.browsers.iter().map(|b| b.info.port).collect()
    }

    /// The running browsers, in slot order.
    pub fn browsers(&self) -> &[RunningBrowser] {
        &self.browsers
    }

    /// The next browser's DevTools port, cycling through the slots in order.
    /// `None` once the pool is empty.
    pub fn next_port(&self) -> Option<u16> {
        self.dispatch.next()
    }

    /// Kills every browser and empties the pool. Every browser is shut down
    /// even if one fails; the first error is returned.
    pub async fn shutdown_all(&mut self) -> FebecoResult<()> {
        self.dispatch = RoundRobin::default();
        let mut result = Ok(());
        for mut browser in self.browsers.drain(..) {
            if let Err(e) = browser.shutdown().await {
                if result.is_ok() {
                    result = Err(e);
                }
            }
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::TempDir;
    use std::collections::HashSet;
    use std::sync::Arc;

    #[test]
    fn pool_size_follows_measured_sweet_spot() {
        for cpus in 0..=4 {
            assert_eq!(recommended_pool_size(cpus), 1, "{cpus}");
        }
        for cpus in 5..=32 {
            assert_eq!(recommended_pool_size(cpus), 2, "{cpus}");
        }
        for cpus in [33, 64, 128, usize::MAX] {
            assert_eq!(recommended_pool_size(cpus), 3, "{cpus}");
        }
    }

    #[test]
    fn default_config_uses_recommended_size_and_vanilla_launch() {
        let cfg = WarmPoolConfig::default();
        let cpus = std::thread::available_parallelism().unwrap().get();
        assert_eq!(cfg.size, recommended_pool_size(cpus));
        assert!((1..=3).contains(&cfg.size));
        assert_eq!(cfg.base_port, DEFAULT_POOL_BASE_PORT);
        let base = &cfg.base_launch;
        assert!(!base.block_bloat && !base.media_boost && !base.turbo && !base.pro_accel);
        assert!(base.extra_args.is_empty());
    }

    fn pool_config(size: usize, base_port: u16) -> WarmPoolConfig {
        WarmPoolConfig {
            size,
            base_port,
            base_profile_dir: "pool".into(),
            base_launch: LaunchConfig {
                headless: true,
                block_bloat: true,
                extra_args: vec!["--window-size=800,600".into()],
                ..LaunchConfig::default()
            },
        }
    }

    #[test]
    fn plans_distinct_ports_and_isolated_profiles() {
        let plans = plan_pool_slots(&pool_config(3, 9400));
        assert_eq!(plans.len(), 3);
        for (i, plan) in plans.iter().enumerate() {
            assert_eq!(plan.index, i);
            assert_eq!(plan.port, 9400 + i as u16);
            assert_eq!(
                plan.profile_dir,
                PathBuf::from("pool").join(format!("slot-{i}"))
            );
            assert_eq!(plan.config.port, plan.port);
            assert_eq!(plan.config.profile_dir, plan.profile_dir);
            assert!(plan.config.headless && plan.config.block_bloat);
            assert_eq!(plan.config.extra_args, ["--window-size=800,600"]);
        }
        let ports: HashSet<_> = plans.iter().map(|p| p.port).collect();
        let dirs: HashSet<_> = plans.iter().map(|p| &p.profile_dir).collect();
        assert_eq!(ports.len(), 3);
        assert_eq!(dirs.len(), 3);
    }

    #[test]
    fn plan_is_empty_for_size_zero_and_stops_at_last_port() {
        assert!(plan_pool_slots(&pool_config(0, 9400)).is_empty());
        let plans = plan_pool_slots(&pool_config(4, u16::MAX - 1));
        let ports: Vec<_> = plans.iter().map(|p| p.port).collect();
        assert_eq!(ports, [u16::MAX - 1, u16::MAX]);
    }

    #[test]
    fn round_robin_cycles_through_ports_in_order() {
        let rr = RoundRobin::new(vec![9230, 9231]);
        let turns: Vec<_> = (0..5).map(|_| rr.next().unwrap()).collect();
        assert_eq!(turns, [9230, 9231, 9230, 9231, 9230]);

        let single = RoundRobin::new(vec![9300]);
        assert_eq!(single.next(), Some(9300));
        assert_eq!(single.next(), Some(9300));

        assert_eq!(RoundRobin::default().next(), None);
    }

    #[test]
    fn round_robin_is_balanced_across_threads() {
        let rr = Arc::new(RoundRobin::new(vec![1, 2, 3]));
        let handles: Vec<_> = (0..4)
            .map(|_| {
                let rr = Arc::clone(&rr);
                std::thread::spawn(move || (0..300).map(|_| rr.next().unwrap()).collect::<Vec<_>>())
            })
            .collect();
        let mut counts = [0usize; 3];
        for handle in handles {
            for port in handle.join().unwrap() {
                counts[usize::from(port) - 1] += 1;
            }
        }
        assert_eq!(counts, [400, 400, 400]);
    }

    #[tokio::test]
    async fn launch_rejects_empty_or_overflowing_pool() {
        assert!(matches!(
            WarmChromePool::launch(pool_config(0, 9400)).await,
            Err(FebecoError::LaunchFailed(m)) if m.contains("non-zero")
        ));
        assert!(matches!(
            WarmChromePool::launch(pool_config(3, u16::MAX - 1)).await,
            Err(FebecoError::LaunchFailed(m)) if m.contains("65536")
        ));
    }

    #[tokio::test]
    async fn launch_reports_a_failing_slot() {
        let tmp = TempDir::new();
        // The binary is resolved before any port is bound, so the port is moot.
        let mut cfg = pool_config(2, 9480);
        cfg.base_profile_dir = tmp.path().join("pool");
        cfg.base_launch.chrome_path = Some(tmp.path().join("missing-chrome"));
        assert!(matches!(
            WarmChromePool::launch(cfg).await,
            Err(FebecoError::ChromeNotFound(_))
        ));
    }

    #[tokio::test]
    #[ignore = "needs an installed Chromium-based browser"]
    async fn launches_dispatches_and_shuts_down_a_real_pool() {
        let tmp = TempDir::new();
        let cfg = WarmPoolConfig {
            size: 2,
            base_port: 9460,
            base_profile_dir: tmp.path().join("pool"),
            base_launch: LaunchConfig {
                headless: true,
                ..LaunchConfig::default()
            },
        };
        let mut pool = WarmChromePool::launch(cfg).await.unwrap();
        assert_eq!(pool.len(), 2);
        assert_eq!(pool.ports(), [9460, 9461]);
        let turns: Vec<_> = (0..4).map(|_| pool.next_port().unwrap()).collect();
        assert_eq!(turns, [9460, 9461, 9460, 9461]);
        pool.shutdown_all().await.unwrap();
        assert!(pool.is_empty());
        assert_eq!(pool.next_port(), None);
        pool.shutdown_all().await.unwrap();
    }
}
