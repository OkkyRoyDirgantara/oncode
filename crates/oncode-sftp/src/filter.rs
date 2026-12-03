//! What is never transferred: the `ignore` globs of `sftp.json` and, when `useGitignore` is on, what Git
//! ignores. Local folders are walked with the `ignore` crate (nested `.gitignore` files included); paths
//! on the server are checked against the globs and the folder's top `.gitignore`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use globset::{Glob, GlobSet, GlobSetBuilder};
use ignore::gitignore::{Gitignore, GitignoreBuilder};

use crate::plan::FileStamp;

pub struct Filter {
    root: PathBuf,
    globs: GlobSet,
    gitignore: Option<Gitignore>,
    use_gitignore: bool,
}

/// A pattern without `/` matches a file or folder name at any depth (like `.gitignore`); one with `/`
/// is matched against the whole relative path. A folder that matches leaves out everything inside it.
fn globs(patterns: &[String]) -> GlobSet {
    let mut builder = GlobSetBuilder::new();
    for pattern in patterns.iter().map(|p| p.trim().trim_start_matches("./").trim_end_matches('/')).filter(|p| !p.is_empty()) {
        let base = if pattern.contains('/') { pattern.trim_start_matches('/').to_string() } else { format!("**/{pattern}") };
        for glob in [base.clone(), format!("{base}/**")] {
            if let Ok(glob) = Glob::new(&glob) {
                builder.add(glob);
            }
        }
    }
    builder.build().unwrap_or_else(|_| GlobSet::empty())
}

impl Filter {
    pub fn new(root: &Path, patterns: &[String], use_gitignore: bool) -> Self {
        let gitignore = use_gitignore.then(|| {
            let mut builder = GitignoreBuilder::new(root);
            builder.add(root.join(".gitignore"));
            builder.build().unwrap_or_else(|_| Gitignore::empty())
        });
        Self { root: root.to_path_buf(), globs: globs(patterns), gitignore, use_gitignore }
    }

    /// Whether `relative` (forward slashes, relative to the mapped folder) is left out.
    pub fn is_ignored(&self, relative: &str, is_dir: bool) -> bool {
        let relative = relative.trim_matches('/');
        if relative.is_empty() {
            return false;
        }
        if self.globs.is_match(relative) {
            return true;
        }
        self.gitignore.as_ref().is_some_and(|gitignore| gitignore.matched_path_or_any_parents(relative, is_dir).is_ignore())
    }

    /// The files under `dir` (a folder inside the root, or the root itself) that are not left out, by path
    /// relative to the root. Symbolic links are not followed or listed.
    pub fn walk_local(&self, dir: &Path) -> BTreeMap<String, FileStamp> {
        let mut files = BTreeMap::new();
        let walker = ignore::WalkBuilder::new(dir)
            .hidden(false)
            .parents(self.use_gitignore)
            .git_ignore(self.use_gitignore)
            .git_global(false)
            .git_exclude(self.use_gitignore)
            .ignore(false)
            .require_git(false)
            .follow_links(false)
            .build();
        for entry in walker.flatten() {
            let Some(file_type) = entry.file_type() else { continue };
            if !file_type.is_file() {
                continue;
            }
            let Ok(relative) = entry.path().strip_prefix(&self.root) else { continue };
            let relative = relative.to_string_lossy().replace('\\', "/");
            if self.is_ignored(&relative, false) {
                continue;
            }
            if let Ok(metadata) = entry.metadata() {
                files.insert(relative, FileStamp::of(&metadata));
            }
        }
        files
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_match_anywhere_and_paths_from_the_root() {
        let dir = tempfile::tempdir().unwrap();
        let filter = Filter::new(dir.path(), &["node_modules".into(), ".git".into(), "build/out".into(), "*.log".into()], false);
        assert!(filter.is_ignored("node_modules", true));
        assert!(filter.is_ignored("web/node_modules/x/y.js", false));
        assert!(filter.is_ignored(".git/config", false));
        assert!(filter.is_ignored("build/out/app.js", false));
        assert!(!filter.is_ignored("src/build/out/app.js", false), "a path pattern starts at the root");
        assert!(filter.is_ignored("logs/today.log", false));
        assert!(!filter.is_ignored("src/main.rs", false));
        assert!(!filter.is_ignored("", true));
    }

    #[test]
    fn git_ignored_files_are_left_out_when_asked() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(".gitignore"), "secret.env\ncache/\n").unwrap();
        std::fs::create_dir_all(dir.path().join("cache")).unwrap();
        std::fs::create_dir_all(dir.path().join("src")).unwrap();
        for file in ["secret.env", "cache/a.bin", "src/main.rs", "index.php"] {
            std::fs::write(dir.path().join(file), "x").unwrap();
        }
        let with = Filter::new(dir.path(), &[], true);
        assert!(with.is_ignored("secret.env", false) && with.is_ignored("cache/a.bin", false));
        assert_eq!(with.walk_local(dir.path()).keys().cloned().collect::<Vec<_>>(), [".gitignore", "index.php", "src/main.rs"]);

        let without = Filter::new(dir.path(), &[], false);
        assert_eq!(without.walk_local(dir.path()).len(), 5);
        assert_eq!(without.walk_local(&dir.path().join("src")).keys().cloned().collect::<Vec<_>>(), ["src/main.rs"], "a subfolder, still relative to the root");
    }
}
