use std::ffi::OsString;
use std::path::{Path, PathBuf};

use febeco_contracts::{FebecoError, FebecoResult};

/// Environment variable naming an explicit Febeco/Chromium binary.
pub const CHROMIUM_BIN_ENV: &str = "FEBECO_CHROMIUM_BIN";

/// Environment variable naming the root of the C-2 thin-fork Chromium checkout
/// (the directory holding `src/`). Defaults to `$HOME/nvme-builds/chromium-febeco`.
pub const CHROMIUM_ROOT_ENV: &str = "FEBECO_CHROMIUM_ROOT";

/// Default thin-fork checkout root, relative to `$HOME`.
pub const THIN_FORK_DEFAULT_ROOT: &str = "nvme-builds/chromium-febeco";

/// Output of the C-2 thin-fork Chromium build, relative to the checkout root.
pub const THIN_FORK_BIN: &str = "src/out/FebecoRelease/chrome";

/// Locates a Chromium-based browser.
///
/// An explicit `override_path` is authoritative: if it is not a file, this
/// fails instead of silently picking a different browser. Otherwise the
/// search order is:
///
/// 1. `FEBECO_CHROMIUM_BIN` (authoritative too: a dangling value is an error)
/// 2. the bundled `runtime/chrome(.exe)` next to the Febeco executable
/// 3. the C-2 Febeco thin-fork build output on Linux ([`THIN_FORK_BIN`] under
///    `FEBECO_CHROMIUM_ROOT`, default `$HOME/nvme-builds/chromium-febeco`)
/// 4. system Chrome Dev, Chrome, Canary, Chromium, Edge
pub fn find_chrome_binary(override_path: Option<&Path>) -> FebecoResult<PathBuf> {
    resolve_binary(
        override_path,
        std::env::consts::OS,
        |key| std::env::var_os(key),
        find_bundled_runtime,
    )
}

/// Source of a resolved browser binary, in preference order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Source {
    Override,
    Env,
    Bundled,
    ThinFork,
    System,
}

fn resolve_binary(
    override_path: Option<&Path>,
    os: &str,
    env: impl Fn(&str) -> Option<OsString>,
    bundled: impl FnOnce() -> Option<PathBuf>,
) -> FebecoResult<PathBuf> {
    resolve_with_source(override_path, os, env, bundled).map(|(path, _)| path)
}

fn resolve_with_source(
    override_path: Option<&Path>,
    os: &str,
    env: impl Fn(&str) -> Option<OsString>,
    bundled: impl FnOnce() -> Option<PathBuf>,
) -> FebecoResult<(PathBuf, Source)> {
    if let Some(path) = override_path {
        return explicit_file(path, "override path").map(|p| (p, Source::Override));
    }
    if let Some(value) = env(CHROMIUM_BIN_ENV).filter(|v| !v.is_empty()) {
        return explicit_file(Path::new(&value), CHROMIUM_BIN_ENV).map(|p| (p, Source::Env));
    }
    // Standalone bundled Chromium runtime next to febeco(.exe): unchanged behaviour.
    if let Some(path) = bundled() {
        return Ok((path, Source::Bundled));
    }
    if let Some(path) = thin_fork_candidates(os, &env)
        .into_iter()
        .find(|p| p.is_file())
    {
        return Ok((path, Source::ThinFork));
    }
    let candidates = candidates(os, &env);
    first_file(&candidates)
        .map(|p| (p, Source::System))
        .ok_or_else(|| {
            FebecoError::ChromeNotFound(format!(
                "no {CHROMIUM_BIN_ENV}, bundled runtime, Febeco thin-fork build or \
                 Chrome/Chromium/Edge installation found ({} locations checked)",
                candidates.len()
            ))
        })
}

fn explicit_file(path: &Path, what: &str) -> FebecoResult<PathBuf> {
    if path.is_file() {
        Ok(path.to_path_buf())
    } else {
        Err(FebecoError::ChromeNotFound(format!(
            "{what} is not a file: {}",
            path.display()
        )))
    }
}

/// Febeco C-2 thin-fork build outputs for `os`.
fn thin_fork_candidates(os: &str, env: &impl Fn(&str) -> Option<OsString>) -> Vec<PathBuf> {
    if os != "linux" {
        return Vec::new();
    }
    let root = env(CHROMIUM_ROOT_ENV)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            env("HOME")
                .filter(|v| !v.is_empty())
                .map(|home| PathBuf::from(home).join(THIN_FORK_DEFAULT_ROOT))
        });
    root.map(|r| vec![r.join(THIN_FORK_BIN)])
        .unwrap_or_default()
}

fn find_bundled_runtime() -> Option<PathBuf> {
    let bins: &[&str] = if cfg!(windows) {
        &["febeco-runtime.exe", "chrome.exe"]
    } else {
        &["febeco-runtime", "chrome"]
    };
    let mut dirs = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            dirs.push(dir.join("runtime"));
            if let Some(parent) = dir.parent() {
                dirs.push(parent.join("share").join("febeco").join("runtime"));
                if let Some(grand) = parent.parent() {
                    dirs.push(grand.join("runtime"));
                }
            }
        }
    }
    #[cfg(target_os = "linux")]
    if let Some(home) = std::env::var_os("HOME").filter(|v| !v.is_empty()) {
        dirs.push(
            PathBuf::from(home)
                .join(".local")
                .join("share")
                .join("febeco")
                .join("runtime"),
        );
    }
    dirs.push(PathBuf::from("runtime"));
    for dir in dirs {
        for bin in bins {
            let candidate = dir.join(bin);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

/// Marker file the Windows runtime build writes next to a Chrome for Testing binary.
pub const CFT_MARKER_FILE: &str = "CHROME_FOR_TESTING";

/// Whether `chrome` is a Chrome for Testing build (bundled runtime with the
/// [`CFT_MARKER_FILE`] marker). Such builds show a non-dismissable
/// "only for automated testing" infobar unless launched with `--test-type=gpu`.
pub fn is_chrome_for_testing(chrome: &Path) -> bool {
    chrome
        .parent()
        .is_some_and(|dir| dir.join(CFT_MARKER_FILE).is_file())
}

fn first_file(candidates: &[PathBuf]) -> Option<PathBuf> {
    candidates.iter().find(|p| p.is_file()).cloned()
}

/// Candidate executables for `os`, in preference order.
fn candidates(os: &str, env: &impl Fn(&str) -> Option<OsString>) -> Vec<PathBuf> {
    let dir = |key: &str| env(key).filter(|v| !v.is_empty()).map(PathBuf::from);
    let mut out = Vec::new();
    match os {
        "windows" => {
            let roots: Vec<PathBuf> = ["ProgramFiles", "ProgramFiles(x86)", "LOCALAPPDATA"]
                .into_iter()
                .filter_map(&dir)
                .collect();
            let browsers: [&[&str]; 5] = [
                &["Google", "Chrome Dev", "Application", "chrome.exe"],
                &["Google", "Chrome", "Application", "chrome.exe"],
                &["Google", "Chrome SxS", "Application", "chrome.exe"],
                &["Chromium", "Application", "chrome.exe"],
                &["Microsoft", "Edge", "Application", "msedge.exe"],
            ];
            for parts in browsers {
                for root in &roots {
                    out.push(parts.iter().fold(root.clone(), |p, part| p.join(part)));
                }
            }
        }
        "macos" => {
            let mut roots = vec![PathBuf::from("/Applications")];
            roots.extend(dir("HOME").map(|home| home.join("Applications")));
            for name in [
                "Google Chrome Dev",
                "Google Chrome",
                "Google Chrome Canary",
                "Chromium",
                "Microsoft Edge",
            ] {
                for root in &roots {
                    out.push(root.join(format!("{name}.app/Contents/MacOS/{name}")));
                }
            }
        }
        _ => {
            let mut roots: Vec<PathBuf> = env("PATH")
                .map(|path| std::env::split_paths(&path).collect())
                .unwrap_or_default();
            roots.extend(["/usr/bin", "/usr/local/bin", "/snap/bin"].map(PathBuf::from));
            for name in [
                "google-chrome-unstable",
                "google-chrome",
                "google-chrome-stable",
                "google-chrome-canary",
                "chromium",
                "chromium-browser",
                "microsoft-edge",
                "microsoft-edge-stable",
                "microsoft-edge-dev",
            ] {
                out.extend(roots.iter().map(|root| root.join(name)));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::TempDir;

    fn env(key: &str) -> Option<OsString> {
        match key {
            "ProgramFiles" => Some("PF".into()),
            "ProgramFiles(x86)" => Some("PF86".into()),
            "LOCALAPPDATA" => Some("LOCAL".into()),
            "HOME" => Some("/home/u".into()),
            "PATH" => Some("/custom/bin".into()),
            _ => None,
        }
    }

    fn position(list: &[PathBuf], needle: &str) -> usize {
        list.iter()
            .position(|p| p.to_string_lossy().replace('\\', "/").contains(needle))
            .unwrap_or_else(|| panic!("{needle} missing from {list:?}"))
    }

    #[test]
    fn chrome_for_testing_is_detected_by_marker_only() {
        let tmp = TempDir::new();
        let bin = tmp.path().join("febeco-runtime.exe");
        std::fs::write(&bin, b"").unwrap();
        assert!(!is_chrome_for_testing(&bin));
        std::fs::write(tmp.path().join(CFT_MARKER_FILE), b"159").unwrap();
        assert!(is_chrome_for_testing(&bin));
    }

    #[test]
    fn override_is_used_when_it_exists() {
        let tmp = TempDir::new();
        let exe = tmp.write("my-chrome", "");
        assert_eq!(find_chrome_binary(Some(&exe)).unwrap(), exe);
    }

    #[test]
    fn missing_or_directory_override_is_an_error() {
        let tmp = TempDir::new();
        for bad in [tmp.path().join("nope"), tmp.path().to_path_buf()] {
            assert!(matches!(
                find_chrome_binary(Some(&bad)),
                Err(FebecoError::ChromeNotFound(_))
            ));
        }
    }

    #[test]
    fn windows_preference_order() {
        let list = candidates("windows", &env);
        assert_eq!(list.len(), 15);
        let order = [
            "Chrome Dev/",
            "Google/Chrome/",
            "Chrome SxS/",
            "Chromium/",
            "msedge.exe",
        ]
        .map(|n| position(&list, n));
        assert!(order.windows(2).all(|w| w[0] < w[1]), "{order:?}");
        // Flavour outranks install root: per-user Dev beats system Chrome.
        assert!(position(&list, "LOCAL/Google/Chrome Dev") < position(&list, "PF/Google/Chrome/"));
    }

    #[test]
    fn macos_and_linux_candidates() {
        let mac = candidates("macos", &env);
        assert!(position(&mac, "Google Chrome Dev.app") < position(&mac, "Google Chrome.app"));
        position(
            &mac,
            "/home/u/Applications/Chromium.app/Contents/MacOS/Chromium",
        );
        position(&mac, "Microsoft Edge.app");

        let linux = candidates("linux", &env);
        assert!(position(&linux, "google-chrome-unstable") < position(&linux, "chromium-browser"));
        position(&linux, "/custom/bin/google-chrome");
        position(&linux, "/snap/bin/chromium");
    }

    #[test]
    fn missing_environment_yields_no_windows_candidates() {
        assert!(candidates("windows", &|_| None).is_empty());
    }

    #[test]
    fn first_file_skips_missing_entries() {
        let tmp = TempDir::new();
        let exe = tmp.write("b", "");
        let list = vec![tmp.path().join("a"), exe.clone()];
        assert_eq!(first_file(&list), Some(exe));
        assert_eq!(first_file(&[]), None);
    }

    fn env_with(bin: Option<PathBuf>) -> impl Fn(&str) -> Option<OsString> {
        move |key| match key {
            CHROMIUM_BIN_ENV => bin.clone().map(OsString::from),
            other => env(other),
        }
    }

    #[test]
    fn chromium_bin_env_beats_bundled_and_system() {
        let tmp = TempDir::new();
        let fork = tmp.write("fork/chrome", "");
        let bundled = tmp.write("runtime/chrome", "");
        let (path, source) =
            resolve_with_source(None, "linux", env_with(Some(fork.clone())), || {
                Some(bundled.clone())
            })
            .unwrap();
        assert_eq!((path, source), (fork, Source::Env));
    }

    #[test]
    fn override_beats_chromium_bin_env() {
        let tmp = TempDir::new();
        let exe = tmp.write("explicit", "");
        let fork = tmp.write("fork", "");
        let (path, source) =
            resolve_with_source(Some(&exe), "windows", env_with(Some(fork)), || None).unwrap();
        assert_eq!((path, source), (exe, Source::Override));
    }

    #[test]
    fn dangling_chromium_bin_env_is_an_error_not_a_fallback() {
        let tmp = TempDir::new();
        let bundled = tmp.write("runtime/chrome", "");
        let err = resolve_binary(
            None,
            "linux",
            env_with(Some(tmp.path().join("missing"))),
            || Some(bundled.clone()),
        )
        .unwrap_err();
        assert!(
            matches!(&err, FebecoError::ChromeNotFound(m) if m.contains(CHROMIUM_BIN_ENV)),
            "{err:?}"
        );
    }

    #[test]
    fn empty_chromium_bin_env_is_ignored() {
        let tmp = TempDir::new();
        let bundled = tmp.write("runtime/chrome", "");
        let env = |key: &str| (key == CHROMIUM_BIN_ENV).then(OsString::new);
        let (path, source) =
            resolve_with_source(None, "windows", env, || Some(bundled.clone())).unwrap();
        assert_eq!((path, source), (bundled, Source::Bundled));
    }

    #[test]
    fn bundled_runtime_is_kept_before_thin_fork_and_system() {
        let tmp = TempDir::new();
        let bundled = tmp.write("runtime/chrome", "");
        let (_, source) =
            resolve_with_source(None, "linux", env_with(None), || Some(bundled.clone())).unwrap();
        assert_eq!(source, Source::Bundled);
    }

    #[test]
    fn thin_fork_path_is_linux_only_and_points_at_febeco_release() {
        let home = |key: &str| (key == "HOME").then(|| OsString::from("/home/dev"));
        assert_eq!(
            thin_fork_candidates("linux", &home),
            vec![PathBuf::from(
                "/home/dev/nvme-builds/chromium-febeco/src/out/FebecoRelease/chrome"
            )]
        );
        let root = |key: &str| match key {
            "FEBECO_CHROMIUM_ROOT" => Some(OsString::from("/opt/cr")),
            "HOME" => Some(OsString::from("/home/dev")),
            _ => None,
        };
        assert_eq!(
            thin_fork_candidates("linux", &root),
            vec![PathBuf::from("/opt/cr/src/out/FebecoRelease/chrome")]
        );
        assert!(thin_fork_candidates("linux", &|_: &str| None).is_empty());
        assert!(thin_fork_candidates("windows", &home).is_empty());
        assert!(thin_fork_candidates("macos", &home).is_empty());
    }

    #[test]
    fn thin_fork_or_system_is_used_without_env_and_bundle() {
        // Whatever is installed on this machine, the source must be a fallback
        // tier, and a thin-fork build present on disk must win over system Chrome.
        let env = |key: &str| (key == "HOME").then(|| std::env::var_os("HOME")).flatten();
        let thin = thin_fork_candidates(std::env::consts::OS, &env);
        match resolve_with_source(None, std::env::consts::OS, env, || None) {
            Ok((path, Source::ThinFork)) => assert_eq!(vec![path], thin),
            Ok((_, Source::System)) => assert!(!thin.iter().any(|p| p.is_file())),
            Ok((_, other)) => panic!("unexpected source {other:?}"),
            Err(e) => assert!(matches!(e, FebecoError::ChromeNotFound(_))),
        }
    }
}
