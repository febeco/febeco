//! Guards the Febeco profile against sharing a directory with the user's own browsers.
//!
//! Chrome locks its user-data directory and rewrites it freely, so pointing Febeco at the
//! user's everyday Chrome profile, or at the BrowserOS neo agent browser profile
//! (`~/.config/browser-claw`), would corrupt or hijack that browser. Any overlap — the same
//! directory, one inside the other, either direction — is refused before launch.

use std::ffi::OsString;
use std::path::{Component, Path, PathBuf};

use febeco_contracts::{FebecoError, FebecoResult};

/// User-data directories of browsers Febeco must never share, for `os`.
pub fn protected_profile_dirs(os: &str, env: impl Fn(&str) -> Option<OsString>) -> Vec<PathBuf> {
    let dir = |key: &str| env(key).filter(|v| !v.is_empty()).map(PathBuf::from);
    let join =
        |root: &Path, parts: &[&str]| parts.iter().fold(root.to_path_buf(), |p, s| p.join(s));
    let mut out = Vec::new();
    match os {
        "windows" => {
            if let Some(local) = dir("LOCALAPPDATA") {
                for parts in [
                    &["Google", "Chrome", "User Data"][..],
                    &["Google", "Chrome Dev", "User Data"],
                    &["Google", "Chrome Beta", "User Data"],
                    &["Google", "Chrome SxS", "User Data"],
                    &["Chromium", "User Data"],
                    &["Microsoft", "Edge", "User Data"],
                    &["BrowserOS", "User Data"],
                    &["browser-claw"],
                ] {
                    out.push(join(&local, parts));
                }
            }
            if let Some(roaming) = dir("APPDATA") {
                out.push(roaming.join("browser-claw"));
            }
        }
        "macos" => {
            if let Some(home) = dir("HOME") {
                let support = home.join("Library").join("Application Support");
                for parts in [
                    &["Google", "Chrome"][..],
                    &["Google", "Chrome Dev"],
                    &["Google", "Chrome Beta"],
                    &["Google", "Chrome Canary"],
                    &["Chromium"],
                    &["Microsoft Edge"],
                    &["BrowserOS"],
                    &["browser-claw"],
                ] {
                    out.push(join(&support, parts));
                }
                out.push(home.join(".config").join("browser-claw"));
            }
        }
        _ => {
            let config = dir("XDG_CONFIG_HOME").or_else(|| dir("HOME").map(|h| h.join(".config")));
            let mut roots: Vec<PathBuf> = config.into_iter().collect();
            // `~/.config` is also checked when XDG_CONFIG_HOME points elsewhere.
            if let Some(home_config) = dir("HOME").map(|h| h.join(".config")) {
                if !roots.contains(&home_config) {
                    roots.push(home_config);
                }
            }
            for root in &roots {
                for name in [
                    "google-chrome",
                    "google-chrome-unstable",
                    "google-chrome-beta",
                    "google-chrome-canary",
                    "chromium",
                    "microsoft-edge",
                    "BrowserOS",
                    "browser-claw",
                ] {
                    out.push(root.join(name));
                }
            }
            if let Some(home) = dir("HOME") {
                out.push(home.join("snap").join("chromium"));
            }
        }
    }
    out
}

/// Refuses a Febeco profile directory that overlaps a protected browser profile.
pub fn ensure_isolated_profile(profile_dir: &Path) -> FebecoResult<()> {
    let protected = protected_profile_dirs(std::env::consts::OS, |k| std::env::var_os(k));
    check_isolation(profile_dir, &protected)
}

pub(crate) fn check_isolation(profile_dir: &Path, protected: &[PathBuf]) -> FebecoResult<()> {
    let profile = normalize(profile_dir);
    for dir in protected {
        let other = normalize(dir);
        if overlaps(&profile, &other) {
            return Err(FebecoError::LaunchFailed(format!(
                "profile directory {} overlaps another browser's profile {}; \
                 use a dedicated Febeco profile directory",
                profile_dir.display(),
                dir.display()
            )));
        }
    }
    Ok(())
}

fn overlaps(a: &Path, b: &Path) -> bool {
    a.starts_with(b) || b.starts_with(a)
}

/// Absolute, `.`/`..`-free path; symlinks resolved when the path exists.
/// Case-folded on Windows, where paths are case-insensitive.
fn normalize(path: &Path) -> PathBuf {
    let path = std::fs::canonicalize(path)
        .or_else(|_| std::path::absolute(path))
        .unwrap_or_else(|_| path.to_path_buf());
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            Component::Prefix(p) => {
                let raw = p.as_os_str().to_string_lossy();
                out.push(raw.strip_prefix(r"\\?\").unwrap_or(&raw));
            }
            other => out.push(other.as_os_str()),
        }
    }
    if cfg!(windows) {
        PathBuf::from(out.to_string_lossy().to_lowercase())
    } else {
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::TempDir;

    fn env(key: &str) -> Option<OsString> {
        match key {
            "HOME" => Some("/home/u".into()),
            "LOCALAPPDATA" => Some(r"C:\Users\u\AppData\Local".into()),
            "APPDATA" => Some(r"C:\Users\u\AppData\Roaming".into()),
            _ => None,
        }
    }

    fn contains(list: &[PathBuf], needle: &str) -> bool {
        list.iter()
            .any(|p| p.to_string_lossy().replace('\\', "/").ends_with(needle))
    }

    #[test]
    fn linux_protects_user_chrome_and_browseros_neo() {
        let list = protected_profile_dirs("linux", env);
        for needle in [
            "/home/u/.config/google-chrome",
            "/home/u/.config/chromium",
            "/home/u/.config/browser-claw",
            "/home/u/.config/BrowserOS",
            "/home/u/snap/chromium",
        ] {
            assert!(contains(&list, needle), "{needle} missing from {list:?}");
        }
    }

    #[test]
    fn linux_honours_xdg_config_home_and_still_checks_home_config() {
        let list = protected_profile_dirs("linux", |k| match k {
            "XDG_CONFIG_HOME" => Some("/xdg".into()),
            other => env(other),
        });
        assert!(contains(&list, "/xdg/browser-claw"));
        assert!(contains(&list, "/home/u/.config/browser-claw"));
    }

    #[test]
    fn windows_and_macos_protect_user_profiles() {
        let win = protected_profile_dirs("windows", env);
        assert!(contains(&win, "Local/Google/Chrome/User Data"));
        assert!(contains(&win, "Local/Microsoft/Edge/User Data"));
        assert!(contains(&win, "Roaming/browser-claw"));
        let mac = protected_profile_dirs("macos", env);
        assert!(contains(&mac, "Application Support/Google/Chrome"));
        assert!(contains(&mac, "/home/u/.config/browser-claw"));
    }

    #[test]
    fn missing_environment_protects_nothing_instead_of_panicking() {
        for os in ["linux", "windows", "macos"] {
            assert!(protected_profile_dirs(os, |_| None).is_empty(), "{os}");
        }
    }

    #[test]
    fn overlapping_profiles_are_rejected_in_both_directions() {
        let tmp = TempDir::new();
        let claw = tmp.path().join(".config").join("browser-claw");
        let chrome = tmp.path().join(".config").join("google-chrome");
        std::fs::create_dir_all(&claw).unwrap();
        let protected = vec![claw.clone(), chrome.clone()];
        for bad in [
            claw.clone(),
            claw.join("Default"),
            chrome.join("Profile 1"),
            tmp.path().join(".config"),
            claw.join("..").join("browser-claw"),
        ] {
            let err = check_isolation(&bad, &protected).unwrap_err();
            assert!(
                matches!(&err, FebecoError::LaunchFailed(m) if m.contains("overlaps")),
                "{bad:?}: {err:?}"
            );
        }
    }

    #[test]
    fn dedicated_and_sibling_profiles_are_allowed() {
        let tmp = TempDir::new();
        let claw = tmp.path().join(".config").join("browser-claw");
        let protected = vec![claw];
        for ok in [
            tmp.path().join("febeco").join("profile"),
            // A shared name prefix is not an overlap.
            tmp.path().join(".config").join("browser-claw-febeco"),
        ] {
            check_isolation(&ok, &protected).unwrap();
        }
    }

    #[cfg(unix)]
    #[test]
    fn symlink_into_a_protected_profile_is_rejected() {
        let tmp = TempDir::new();
        let claw = tmp.path().join("browser-claw");
        std::fs::create_dir_all(&claw).unwrap();
        let link = tmp.path().join("innocent-profile");
        std::os::unix::fs::symlink(&claw, &link).unwrap();
        assert!(check_isolation(&link, &[claw]).is_err());
    }

    #[test]
    fn real_default_febeco_profile_is_isolated_on_this_machine() {
        let base = std::env::var_os("LOCALAPPDATA")
            .or_else(|| std::env::var_os("HOME"))
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        ensure_isolated_profile(&base.join("febeco").join("profile")).unwrap();
    }
}
