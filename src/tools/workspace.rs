//! Workspace root confinement for file tools.
//!
//! Every path used by a file tool is validated against the canonical workspace
//! root. Symlinks are resolved first and must remain inside the root, including
//! for files that do not exist yet (the nearest existing ancestor is checked).
//! Both reading and writing inside `.git` are refused for file tools so the
//! agent cannot inspect credential-bearing git metadata or rewrite hooks.

use std::fs;
use std::path::{Component, Path, PathBuf};

use crate::util::random_hex;

const MAX_PATH_BYTES: usize = 4096;

#[derive(Clone, Debug)]
pub struct Workspace {
    root: PathBuf,
}

impl Workspace {
    /// Canonicalise a workspace directory.
    pub fn new(path: &Path) -> Result<Self, String> {
        let root = fs::canonicalize(path)
            .map_err(|error| format!("cannot open workspace '{}': {error}", path.display()))?;
        if !root.is_dir() {
            return Err(format!("workspace '{}' is not a directory", root.display()));
        }
        if root.file_name().is_some_and(|name| name == ".git") {
            return Err(
                "refusing to use a .git directory as the workspace; open the repository root instead"
                    .to_owned(),
            );
        }
        Ok(Self { root })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Workspace-relative display path using forward slashes.
    pub fn relative_display(&self, canonical: &Path) -> String {
        match canonical.strip_prefix(&self.root) {
            Ok(relative) if relative.as_os_str().is_empty() => ".".to_owned(),
            Ok(relative) => relative.to_string_lossy().replace('\\', "/"),
            Err(_) => canonical.display().to_string(),
        }
    }

    fn join_raw(&self, raw: &str) -> Result<PathBuf, String> {
        if raw.is_empty() {
            return Err("path must not be empty".to_owned());
        }
        if raw.len() > MAX_PATH_BYTES {
            return Err("path is too long".to_owned());
        }
        if raw.contains('\0') {
            return Err("path contains a NUL byte".to_owned());
        }
        let path = Path::new(raw);
        let joined = if path.is_absolute() {
            path.to_path_buf()
        } else {
            self.root.join(path)
        };
        Ok(joined)
    }

    fn inside_root(&self, canonical: &Path) -> bool {
        canonical.starts_with(&self.root)
    }

    fn is_protected_target(&self, canonical: &Path) -> bool {
        let Ok(relative) = canonical.strip_prefix(&self.root) else {
            return true;
        };
        relative
            .components()
            .any(|component| component.as_os_str() == ".git")
    }

    /// Resolve an existing path that must stay inside the workspace.
    pub fn resolve_existing(&self, raw: &str) -> Result<PathBuf, String> {
        let joined = self.join_raw(raw)?;
        let canonical = fs::canonicalize(&joined)
            .map_err(|_| format!("path '{raw}' does not exist or is not accessible"))?;
        if !self.inside_root(&canonical) {
            return Err(format!(
                "path '{raw}' resolves outside the workspace and was refused"
            ));
        }
        if self.is_protected_target(&canonical) {
            return Err(
                "file tools may not access .git internals; use run_command with git instead"
                    .to_owned(),
            );
        }
        Ok(canonical)
    }

    /// Resolve an existing directory inside the workspace.
    pub fn resolve_existing_dir(&self, raw: &str) -> Result<PathBuf, String> {
        let canonical = self.resolve_existing(raw)?;
        if !canonical.is_dir() {
            return Err(format!("path '{raw}' is not a directory"));
        }
        Ok(canonical)
    }

    /// Resolve the target for a create/overwrite operation.
    ///
    /// Returns the canonical target path. Symlinks are followed only when
    /// their final target is inside the workspace; writes inside `.git` and
    /// directory or root targets are refused.
    pub fn resolve_for_write(&self, raw: &str) -> Result<PathBuf, String> {
        let joined = self.join_raw(raw)?;
        if raw.ends_with('/') || raw.ends_with('\\') {
            return Err("path must name a file, not a directory".to_owned());
        }
        match fs::symlink_metadata(&joined) {
            Ok(_) => {
                let canonical = fs::canonicalize(&joined).map_err(|_| {
                    format!("path '{raw}' is a broken symlink or cannot be resolved")
                })?;
                if !self.inside_root(&canonical) {
                    return Err(format!(
                        "path '{raw}' resolves outside the workspace and was refused"
                    ));
                }
                if canonical == self.root || canonical.is_dir() {
                    return Err(format!("path '{raw}' is a directory, not a file"));
                }
                if self.is_protected_target(&canonical) {
                    return Err("writing inside .git is not allowed".to_owned());
                }
                Ok(canonical)
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                // Walk up to the nearest existing ancestor and validate it.
                let mut ancestor = joined.as_path();
                let mut missing: Vec<&std::ffi::OsStr> = Vec::new();
                loop {
                    match fs::symlink_metadata(ancestor) {
                        Ok(_) => break,
                        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                            let Some(name) = ancestor.file_name() else {
                                return Err(format!("path '{raw}' is not valid"));
                            };
                            missing.push(name);
                            let Some(parent) = ancestor.parent() else {
                                return Err(format!("path '{raw}' is not valid"));
                            };
                            ancestor = parent;
                        }
                        Err(error) => {
                            return Err(format!("cannot inspect path '{raw}': {error}"));
                        }
                    }
                }
                let ancestor_canonical = fs::canonicalize(ancestor)
                    .map_err(|_| format!("path '{raw}' cannot be resolved (broken symlink?)"))?;
                if !self.inside_root(&ancestor_canonical) {
                    return Err(format!(
                        "path '{raw}' resolves outside the workspace and was refused"
                    ));
                }
                if !ancestor_canonical.is_dir() {
                    // A parent component is an existing file.
                    return Err(format!("path '{raw}' has a parent that is not a directory"));
                }
                let mut target = ancestor_canonical;
                for component in missing.into_iter().rev() {
                    target.push(component);
                }
                if target == self.root {
                    return Err(format!("path '{raw}' is the workspace root, not a file"));
                }
                if !target.starts_with(&self.root) {
                    return Err(format!(
                        "path '{raw}' resolves outside the workspace and was refused"
                    ));
                }
                if self.is_protected_target(&target) {
                    return Err("writing inside .git is not allowed".to_owned());
                }
                // Reject lexical `.` / `..` leftovers and empty names.
                if target.file_name().is_none() {
                    return Err(format!("path '{raw}' is not a valid file path"));
                }
                Ok(target)
            }
            Err(error) => Err(format!("cannot inspect path '{raw}': {error}")),
        }
    }

    /// Create a fresh temporary sibling path (never inside `.git`).
    pub fn temp_sibling(target: &Path) -> PathBuf {
        let name = target
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("file");
        target.with_file_name(format!(".{name}.aster-{}.tmp", random_hex(6)))
    }

    /// Whether a lexical path contains `.git` (used by tests and diagnostics).
    pub fn has_git_component(path: &Path) -> bool {
        path.components()
            .any(|component| matches!(component, Component::Normal(name) if name == ".git"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn workspace() -> (tempfile::TempDir, Workspace) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("repo");
        fs::create_dir_all(root.join("src")).unwrap();
        fs::write(root.join("src/main.rs"), "fn main() {}\n").unwrap();
        fs::create_dir_all(root.join(".git")).unwrap();
        fs::write(root.join(".git/config"), "[core]\n").unwrap();
        let ws = Workspace::new(&root).unwrap();
        (dir, ws)
    }

    #[test]
    fn refuses_a_dot_git_directory_as_workspace_root() {
        let dir = tempfile::tempdir().unwrap();
        let git_dir = dir.path().join(".git");
        fs::create_dir_all(&git_dir).unwrap();
        let error = Workspace::new(&git_dir).unwrap_err();
        assert!(error.contains(".git"));
    }

    #[test]
    fn resolves_existing_files_inside_workspace() {
        let (_guard, ws) = workspace();
        let path = ws.resolve_existing("src/main.rs").unwrap();
        assert_eq!(ws.relative_display(&path), "src/main.rs");
        assert!(ws.resolve_existing("src/../src/main.rs").is_ok());
        assert!(ws.resolve_existing("./src").unwrap().is_dir());
    }

    #[test]
    fn refuses_traversal_and_absolute_outside_paths() {
        let (guard, ws) = workspace();
        let outside = guard.path().join("secret.txt");
        fs::write(&outside, "secret").unwrap();
        assert!(ws.resolve_existing("../secret.txt").is_err());
        assert!(ws.resolve_existing(outside.to_str().unwrap()).is_err());
        assert!(ws.resolve_for_write("../evil.txt").is_err());
        assert!(ws.resolve_for_write(outside.to_str().unwrap()).is_err());
        assert!(ws.resolve_existing("/etc/passwd").is_err());
    }

    #[test]
    fn refuses_symlink_escape_for_read_and_write() {
        let (guard, ws) = workspace();
        let outside_dir = guard.path().join("outside");
        fs::create_dir_all(&outside_dir).unwrap();
        fs::write(outside_dir.join("target.txt"), "out").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&outside_dir, ws.root().join("linkdir")).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(outside_dir.join("target.txt"), ws.root().join("linkfile"))
            .unwrap();
        assert!(ws.resolve_existing("linkdir/target.txt").is_err());
        assert!(ws.resolve_existing("linkfile").is_err());
        assert!(ws.resolve_for_write("linkdir/new.txt").is_err());
        assert!(ws.resolve_for_write("linkfile").is_err());
        assert!(ws.resolve_for_write("newdir/new.txt").is_ok());
    }

    #[test]
    fn allows_symlink_that_stays_inside_workspace() {
        let (_guard, ws) = workspace();
        #[cfg(unix)]
        std::os::unix::fs::symlink(ws.root().join("src/main.rs"), ws.root().join("alias.rs"))
            .unwrap();
        let target = ws.resolve_for_write("alias.rs").unwrap();
        assert_eq!(ws.relative_display(&target), "src/main.rs");
    }

    #[test]
    fn refuses_writes_inside_dot_git() {
        let (_guard, ws) = workspace();
        assert!(ws.resolve_for_write(".git/config").is_err());
        assert!(ws.resolve_for_write(".git/hooks/pre-commit").is_err());
        assert!(ws.resolve_for_write(".git/new-file").is_err());
        assert!(ws.resolve_existing(".git/config").is_err());
        assert!(ws.resolve_existing_dir(".git").is_err());
    }

    #[test]
    fn refuses_directories_and_missing_parents_that_are_files() {
        let (_guard, ws) = workspace();
        assert!(ws.resolve_for_write("src").is_err());
        assert!(ws.resolve_for_write("src/").is_err());
        assert!(ws.resolve_for_write("src/main.rs/child.txt").is_err());
        assert!(ws.resolve_for_write(".git").is_err());
    }

    #[cfg(unix)]
    #[test]
    fn refuses_broken_symlinks_for_write() {
        let (_guard, ws) = workspace();
        std::os::unix::fs::symlink(ws.root().join("missing-target"), ws.root().join("dangling"))
            .unwrap();
        assert!(ws.resolve_for_write("dangling").is_err());
    }
}
