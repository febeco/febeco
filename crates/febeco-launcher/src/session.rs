//! Selective copy of login/session state between browser profiles.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use febeco_contracts::{FebecoError, FebecoResult};

const LOCAL_STATE: &str = "Local State";
const DEFAULT_PROFILE: &str = "Default";
/// SQLite databases, relative to a profile directory.
const DATABASES: [&str; 4] = ["Cookies", "Network/Cookies", "Login Data", "Web Data"];
const SQLITE_SIDECARS: [&str; 2] = ["-journal", "-wal"];
const PLAIN_FILES: [&str; 1] = ["Preferences"];
const LOCAL_STORAGE: &str = "Local Storage";

/// Copies login/session files from `source_profile` into `target_profile` and
/// returns the number of files copied. The source is only ever read.
///
/// `source_profile` may be a user-data directory (`Local State`, `Default`,
/// `Profile N`) or a single profile directory inside one; the latter lands in
/// `target_profile/Default` together with the parent's `Local State`. Any other
/// directory is mirrored as is. Caches are never copied.
///
/// Close the source browser first: on Windows it locks its cookie database.
pub fn inherit_session(source_profile: &Path, target_profile: &Path) -> FebecoResult<usize> {
    let source = fs::canonicalize(source_profile)
        .map_err(|e| annotate(e, "cannot open source profile", source_profile))?;
    if !source.is_dir() {
        return Err(FebecoError::Internal(format!(
            "source profile is not a directory: {}",
            source.display()
        )));
    }
    let target = resolve(target_profile)?;
    if target.starts_with(&source) || source.starts_with(&target) {
        return Err(FebecoError::Internal(format!(
            "source and target profiles overlap: {} / {}",
            source.display(),
            target.display()
        )));
    }

    let mut copy = Copier {
        source_root: source.clone(),
        copied: 0,
    };
    let parent_state = source.parent().map(|p| p.join(LOCAL_STATE));

    if source.join(LOCAL_STATE).is_file() || source.join(DEFAULT_PROFILE).is_dir() {
        copy.file(&source.join(LOCAL_STATE), &target.join(LOCAL_STATE))?;
        for name in profile_names(&source)? {
            copy.profile(&source.join(&name), &target.join(&name))?;
        }
    } else if let Some(state) = parent_state.filter(|s| s.is_file()) {
        // The Local State next to the profile holds the cookie encryption key.
        copy.source_root = state.parent().unwrap_or(&source).to_path_buf();
        copy.file(&state, &target.join(LOCAL_STATE))?;
        copy.profile(&source, &target.join(DEFAULT_PROFILE))?;
    } else {
        copy.file(&source.join(LOCAL_STATE), &target.join(LOCAL_STATE))?;
        copy.profile(&source, &target)?;
    }
    Ok(copy.copied)
}

fn profile_names(user_data_dir: &Path) -> io::Result<Vec<std::ffi::OsString>> {
    let mut names = Vec::new();
    for entry in fs::read_dir(user_data_dir)? {
        let entry = entry?;
        let name = entry.file_name();
        let text = name.to_string_lossy();
        if entry.file_type()?.is_dir() && (text == DEFAULT_PROFILE || text.starts_with("Profile "))
        {
            names.push(name);
        }
    }
    Ok(names)
}

/// Canonicalizes the existing part of a path that may not exist yet.
fn resolve(path: &Path) -> io::Result<PathBuf> {
    let absolute = std::path::absolute(path)?;
    for ancestor in absolute.ancestors() {
        if let Ok(real) = fs::canonicalize(ancestor) {
            let rest = absolute.strip_prefix(ancestor).unwrap_or(Path::new(""));
            return Ok(real.join(rest));
        }
    }
    Ok(absolute)
}

fn annotate(error: io::Error, what: &str, path: &Path) -> FebecoError {
    FebecoError::Io(io::Error::new(
        error.kind(),
        format!("{what} {}: {error}", path.display()),
    ))
}

fn sidecar(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    PathBuf::from(name)
}

struct Copier {
    source_root: PathBuf,
    copied: usize,
}

impl Copier {
    fn profile(&mut self, source: &Path, target: &Path) -> FebecoResult<()> {
        for name in DATABASES {
            let from = source.join(name);
            if !from.is_file() {
                continue;
            }
            let to = target.join(name);
            self.file(&from, &to)?;
            for suffix in SQLITE_SIDECARS {
                let from_sidecar = sidecar(&from, suffix);
                let to_sidecar = sidecar(&to, suffix);
                if from_sidecar.is_file() {
                    self.file(&from_sidecar, &to_sidecar)?;
                } else {
                    // A leftover journal would be replayed onto the new database.
                    self.guard(&to_sidecar)?;
                    remove_file_if_present(&to_sidecar)?;
                }
            }
        }
        for name in PLAIN_FILES {
            self.file(&source.join(name), &target.join(name))?;
        }
        let storage = source.join(LOCAL_STORAGE);
        if storage.is_dir() {
            let to = target.join(LOCAL_STORAGE);
            self.guard(&to)?;
            // Mixing two LevelDB stores corrupts them, so replace wholesale.
            if to.exists() {
                fs::remove_dir_all(&to).map_err(|e| annotate(e, "cannot replace", &to))?;
            }
            self.tree(&storage, &to)?;
        }
        Ok(())
    }

    fn tree(&mut self, source: &Path, target: &Path) -> FebecoResult<()> {
        for entry in fs::read_dir(source).map_err(|e| annotate(e, "cannot read", source))? {
            let entry = entry?;
            let kind = entry.file_type()?;
            let name = entry.file_name();
            let text = name.to_string_lossy();
            if kind.is_dir() {
                if !text.to_ascii_lowercase().contains("cache") {
                    self.tree(&entry.path(), &target.join(&name))?;
                }
            } else if kind.is_file() && text != "LOCK" {
                self.file(&entry.path(), &target.join(&name))?;
            }
        }
        Ok(())
    }

    /// Refuses destinations that lead back into the source through a link.
    fn guard(&self, target: &Path) -> FebecoResult<()> {
        let parent = target.parent().unwrap_or(target);
        if resolve(parent)?.starts_with(&self.source_root) {
            return Err(FebecoError::Internal(format!(
                "target path resolves into the source profile: {}",
                target.display()
            )));
        }
        Ok(())
    }

    /// Copies one file; a source that does not exist is skipped.
    fn file(&mut self, source: &Path, target: &Path) -> FebecoResult<()> {
        if !source.is_file() {
            return Ok(());
        }
        self.guard(target)?;
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent).map_err(|e| annotate(e, "cannot create", parent))?;
        }
        // Unlink first so that a linked destination is never written through.
        remove_file_if_present(target)?;
        fs::copy(source, target).map_err(|e| {
            annotate(
                e,
                "cannot copy (is the source browser still running?)",
                source,
            )
        })?;
        self.copied += 1;
        Ok(())
    }
}

fn remove_file_if_present(path: &Path) -> FebecoResult<()> {
    match fs::remove_file(path) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(annotate(e, "cannot remove", path)),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::TempDir;

    fn read(root: &Path, relative: &str) -> String {
        fs::read_to_string(root.join(relative)).unwrap()
    }

    fn snapshot(root: &Path) -> Vec<(PathBuf, Vec<u8>)> {
        let mut out = Vec::new();
        let mut stack = vec![root.to_path_buf()];
        while let Some(dir) = stack.pop() {
            for entry in fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    stack.push(path);
                } else {
                    out.push((path.clone(), fs::read(&path).unwrap()));
                }
            }
        }
        out.sort();
        out
    }

    fn user_data_dir() -> TempDir {
        let src = TempDir::new();
        for file in [
            "Local State",
            "Default/Cookies",
            "Default/Network/Cookies",
            "Default/Network/Cookies-journal",
            "Default/Login Data",
            "Default/Web Data",
            "Default/Preferences",
            "Default/Local Storage/leveldb/000003.log",
            "Profile 1/Preferences",
            // Must not be copied:
            "Default/Local Storage/leveldb/LOCK",
            "Default/Local Storage/Cache/blob",
            "Default/Cache/data_0",
            "Default/Code Cache/js/x",
            "Default/History",
            "GrShaderCache/data_0",
        ] {
            src.write(file, file);
        }
        src
    }

    #[test]
    fn copies_session_files_from_user_data_dir_without_touching_source() {
        let (src, dst) = (user_data_dir(), TempDir::new());
        let before = snapshot(src.path());
        let target = dst.path().join("new/profile");

        assert_eq!(inherit_session(src.path(), &target).unwrap(), 9);
        assert_eq!(snapshot(&target).len(), 9);
        for file in [
            "Local State",
            "Default/Network/Cookies",
            "Default/Network/Cookies-journal",
            "Default/Local Storage/leveldb/000003.log",
            "Profile 1/Preferences",
        ] {
            assert_eq!(read(&target, file), file);
        }
        assert_eq!(snapshot(src.path()), before);
    }

    #[test]
    fn single_profile_dir_maps_to_default_with_parent_local_state() {
        let (src, dst) = (user_data_dir(), TempDir::new());
        let copied = inherit_session(&src.path().join("Profile 1"), dst.path()).unwrap();
        assert_eq!(copied, 2);
        assert_eq!(read(dst.path(), "Local State"), "Local State");
        assert_eq!(
            read(dst.path(), "Default/Preferences"),
            "Profile 1/Preferences"
        );
    }

    #[test]
    fn standalone_directory_is_mirrored() {
        let (outer, dst) = (TempDir::new(), TempDir::new());
        outer.write("flat/Cookies", "c");
        outer.write("flat/Preferences", "p");
        assert_eq!(
            inherit_session(&outer.path().join("flat"), dst.path()).unwrap(),
            2
        );
        assert_eq!(read(dst.path(), "Cookies"), "c");
    }

    #[test]
    fn stale_target_state_is_replaced() {
        let (src, dst) = (user_data_dir(), TempDir::new());
        dst.write("Default/Cookies", "old");
        let journal = dst.write("Default/Cookies-journal", "old");
        let stale = dst.write("Default/Local Storage/leveldb/999.ldb", "old");

        inherit_session(src.path(), dst.path()).unwrap();
        assert_eq!(read(dst.path(), "Default/Cookies"), "Default/Cookies");
        assert!(!journal.exists());
        assert!(!stale.exists());
    }

    #[test]
    fn hard_linked_target_does_not_modify_source() {
        let (src, dst) = (user_data_dir(), TempDir::new());
        fs::create_dir_all(dst.path().join("Default")).unwrap();
        // Preferences of one profile linked where another file will be written.
        let linked = src.path().join("Default/History");
        fs::hard_link(&linked, dst.path().join("Default/Preferences")).unwrap();

        inherit_session(src.path(), dst.path()).unwrap();
        assert_eq!(read(src.path(), "Default/History"), "Default/History");
        assert_eq!(
            read(dst.path(), "Default/Preferences"),
            "Default/Preferences"
        );
    }

    #[test]
    fn overlapping_source_and_target_are_rejected() {
        let src = user_data_dir();
        let before = snapshot(src.path());
        let inside = src.path().join("child");
        for target in [src.path(), &inside, src.path().parent().unwrap()] {
            assert!(inherit_session(src.path(), target).is_err(), "{target:?}");
        }
        assert_eq!(snapshot(src.path()), before);
    }

    #[test]
    fn missing_source_is_an_error_and_empty_source_copies_nothing() {
        let (src, dst) = (TempDir::new(), TempDir::new());
        assert!(matches!(
            inherit_session(&src.path().join("nope"), dst.path()),
            Err(FebecoError::Io(_))
        ));
        assert_eq!(inherit_session(src.path(), dst.path()).unwrap(), 0);
    }
}
