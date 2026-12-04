//! File path index for quick open.

use std::collections::HashSet;
use std::path::Path;
use std::sync::mpsc;

use ignore::WalkState;
use nucleo_matcher::pattern::{AtomKind, CaseMatching, Normalization, Pattern};
use nucleo_matcher::{Config, Matcher, Utf32Str};
use serde::Serialize;
use unicode_segmentation::UnicodeSegmentation;

use crate::gitignore::walk_builder_with_ignored_files;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QuickOpenItem {
    /// Path relative to the project root, with forward slashes.
    pub path: String,
    /// The higher the better the match; `0` for an empty pattern.
    pub score: u32,
    /// Character indices (Unicode code points) in `path` that match the pattern, ascending;
    /// used for highlighting.
    pub indices: Vec<u32>,
    /// Git ignores the file (e.g. `.env`).
    pub ignored: bool,
}

/// A sorted list of project file paths, for fuzzy matching.
///
/// Files that Git ignores are listed when the folder they are in is not ignored, such as `.env` or `debug.log`
/// (as Zed does), so they can be found even though VS Code leaves them out. Folders that are ignored, such as
/// `node_modules/` or `target/`, are left out with everything in them.
#[derive(Debug, Clone, Default)]
pub struct FileIndex {
    /// Sorted ascending (per byte) and without duplicates.
    paths: Vec<String>,
    /// The paths in `paths` that Git ignores.
    ignored: HashSet<String>,
}

impl FileIndex {
    /// Walks `root`, skipping the folders Git ignores (files it ignores are marked); hidden files are included,
    /// `.git` is not. Symlinks to files are recorded but symlinks to folders are not followed. Blocking.
    pub fn build(root: &Path) -> FileIndex {
        let root = &crate::fs::absolute(root).unwrap_or_else(|_| root.to_path_buf());
        let (tx, rx) = mpsc::channel::<(String, bool)>();
        let (walker, rules) = walk_builder_with_ignored_files(root);
        walker.build_parallel().run(|| {
            let tx = tx.clone();
            let rules = rules.clone();
            Box::new(move |entry| {
                let Ok(entry) = entry else { return WalkState::Continue };
                let Some(file_type) = entry.file_type() else { return WalkState::Continue };
                if file_type.is_dir() {
                    return WalkState::Continue;
                }
                if file_type.is_symlink() && !std::fs::metadata(entry.path()).is_ok_and(|m| m.is_file()) {
                    return WalkState::Continue;
                }
                if let Ok(rel) = entry.path().strip_prefix(root) {
                    let ignored = entry.path().parent().is_some_and(|parent| rules.is_entry_ignored(parent, entry.path(), false));
                    let _ = tx.send((to_slash(rel), ignored));
                }
                WalkState::Continue
            })
        });
        drop(tx);
        let mut ignored = HashSet::new();
        let mut paths: Vec<String> = rx
            .into_iter()
            .filter(|(path, _)| !path.is_empty())
            .map(|(path, is_ignored)| {
                if is_ignored {
                    ignored.insert(path.clone());
                }
                path
            })
            .collect();
        paths.sort_unstable();
        paths.dedup();
        FileIndex { paths, ignored }
    }

    /// Number of files in the index.
    pub fn len(&self) -> usize {
        self.paths.len()
    }

    pub fn is_empty(&self) -> bool {
        self.paths.is_empty()
    }

    /// All paths in the index, sorted ascending.
    pub fn paths(&self) -> &[String] {
        &self.paths
    }

    /// Whether Git ignores the file at `rel_path` (as listed in the index).
    pub fn is_ignored(&self, rel_path: &str) -> bool {
        self.ignored.contains(rel_path)
    }

    /// Fuzzy matching against relative paths (smart case, path-aware scoring from
    /// `nucleo-matcher`). Space-separated words must all match. An empty pattern
    /// returns the first `limit` paths alphabetically, the files Git ignores last.
    ///
    /// Results are sorted by descending score, then files Git does not ignore first, then shorter paths first.
    pub fn query(&self, pattern: &str, limit: usize) -> Vec<QuickOpenItem> {
        if limit == 0 {
            return Vec::new();
        }
        let pattern = pattern.trim();
        if pattern.is_empty() {
            let (ignored, tracked): (Vec<&String>, Vec<&String>) = self.paths.iter().partition(|path| self.ignored.contains(*path));
            return tracked
                .into_iter()
                .chain(ignored)
                .take(limit)
                .map(|path| QuickOpenItem { path: path.clone(), score: 0, indices: Vec::new(), ignored: self.ignored.contains(path) })
                .collect();
        }

        let mut matcher = Matcher::new(Config::DEFAULT.match_paths());
        let pattern = Pattern::new(pattern, CaseMatching::Smart, Normalization::Smart, AtomKind::Fuzzy);
        let mut buf = Vec::new();

        let mut scored: Vec<(u32, &String)> = Vec::new();
        for path in &self.paths {
            if let Some(score) = pattern.score(Utf32Str::new(path, &mut buf), &mut matcher) {
                scored.push((score, path));
            }
        }
        let ignored = |path: &String| self.ignored.contains(path);
        let order = |a: &(u32, &String), b: &(u32, &String)| {
            b.0.cmp(&a.0).then_with(|| ignored(a.1).cmp(&ignored(b.1))).then_with(|| a.1.len().cmp(&b.1.len())).then_with(|| a.1.cmp(b.1))
        };
        if scored.len() > limit {
            scored.select_nth_unstable_by(limit - 1, order);
            scored.truncate(limit);
        }
        scored.sort_unstable_by(order);

        // Match indices are only computed for the results that are actually returned.
        let mut raw = Vec::new();
        scored
            .into_iter()
            .map(|(score, path)| {
                raw.clear();
                pattern.indices(Utf32Str::new(path, &mut buf), &mut matcher, &mut raw);
                raw.sort_unstable();
                raw.dedup();
                QuickOpenItem { path: path.clone(), score, indices: char_indices(path, &raw), ignored: self.ignored.contains(path) }
            })
            .collect()
    }

    /// Adds one file; has no effect if it is already there.
    pub fn add(&mut self, rel_path: &str) {
        self.insert(rel_path, false);
    }

    /// Adds one file that Git ignores (or marks it ignored if it is already there).
    pub fn add_ignored(&mut self, rel_path: &str) {
        self.insert(rel_path, true);
    }

    fn insert(&mut self, rel_path: &str, ignored: bool) {
        let path = clean(rel_path);
        if path.is_empty() {
            return;
        }
        if ignored {
            self.ignored.insert(path.clone());
        } else {
            self.ignored.remove(&path);
        }
        if let Err(pos) = self.paths.binary_search(&path) {
            self.paths.insert(pos, path);
        }
    }

    /// Removes one file; if `rel_path` is a folder, all files under it are removed too.
    pub fn remove(&mut self, rel_path: &str) {
        let path = clean(rel_path);
        if path.is_empty() {
            return;
        }
        if let Ok(pos) = self.paths.binary_search(&path) {
            self.paths.remove(pos);
            self.ignored.remove(&path);
        }
        let prefix = format!("{path}/");
        let start = self.paths.partition_point(|p| p.as_str() < prefix.as_str());
        let len = self.paths[start..].iter().take_while(|p| p.starts_with(&prefix)).count();
        for removed in self.paths.drain(start..start + len) {
            self.ignored.remove(&removed);
        }
    }
}

/// `nucleo-matcher` indexes per grapheme cluster for non-ASCII text; convert to code point indices.
fn char_indices(path: &str, grapheme_indices: &[u32]) -> Vec<u32> {
    if path.is_ascii() {
        return grapheme_indices.to_vec();
    }
    let mut starts = Vec::new();
    let mut chars = 0u32;
    for grapheme in path.graphemes(true) {
        starts.push(chars);
        chars += grapheme.chars().count() as u32;
    }
    grapheme_indices.iter().filter_map(|&i| starts.get(i as usize).copied()).collect()
}

/// A relative path with forward slashes as the separator.
pub(crate) fn to_slash(rel: &Path) -> String {
    let mut out = String::new();
    for component in rel.components() {
        if !out.is_empty() {
            out.push('/');
        }
        out.push_str(&component.as_os_str().to_string_lossy());
    }
    out
}

fn clean(rel_path: &str) -> String {
    let path = rel_path.replace('\\', "/");
    let path = path.trim_start_matches("./").trim_matches('/');
    path.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn write(path: &Path, text: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    fn index_of(paths: &[&str]) -> FileIndex {
        let mut index = FileIndex::default();
        for path in paths {
            index.add(path);
        }
        index
    }

    fn paths(items: &[QuickOpenItem]) -> Vec<&str> {
        items.iter().map(|i| i.path.as_str()).collect()
    }

    #[test]
    fn build_respects_gitignore_and_skips_git() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        write(&root.join(".git/HEAD"), "ref: refs/heads/main\n");
        write(&root.join(".git/info/exclude"), "local-notes.md\n");
        write(&root.join(".gitignore"), "target/\n*.log\n");
        write(&root.join(".env"), "");
        write(&root.join("Cargo.toml"), "");
        write(&root.join("local-notes.md"), "");
        write(&root.join("debug.log"), "");
        write(&root.join("src/main.rs"), "");
        write(&root.join("src/util/mod.rs"), "");
        write(&root.join("src/util/.gitignore"), "generated.rs\n");
        write(&root.join("src/util/generated.rs"), "");
        write(&root.join("target/debug/app"), "");
        fs::create_dir_all(root.join("empty-dir")).unwrap();

        let index = FileIndex::build(root);
        // Ignored files are listed (and marked), ignored folders are not.
        assert_eq!(
            index.paths(),
            [".env", ".gitignore", "Cargo.toml", "debug.log", "local-notes.md", "src/main.rs", "src/util/.gitignore", "src/util/generated.rs", "src/util/mod.rs"]
        );
        assert_eq!(index.len(), 9);
        assert!(!index.is_empty());
        let ignored: Vec<&str> = index.paths().iter().filter(|p| index.is_ignored(p)).map(String::as_str).collect();
        assert_eq!(ignored, ["debug.log", "local-notes.md", "src/util/generated.rs"]);
    }

    #[test]
    fn a_gitignored_env_file_is_found_after_the_files_git_tracks() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        write(&root.join(".git/HEAD"), "ref: refs/heads/main\n");
        write(&root.join(".gitignore"), ".env\nnode_modules/\n");
        write(&root.join(".env"), "SECRET=1\n");
        write(&root.join(".env.example"), "SECRET=\n");
        write(&root.join("node_modules/dotenv/.env"), "");
        write(&root.join("src/app.ts"), "");
        let index = FileIndex::build(root);

        let items = index.query(".env", 10);
        assert_eq!(paths(&items), [".env.example", ".env"], "found; nothing from node_modules");
        assert_eq!(items.iter().map(|i| i.ignored).collect::<Vec<_>>(), [false, true]);
        // With equal scores, the files Git tracks come first; an empty pattern lists ignored files last.
        let mut index = index_of(&["b.env", "a.env"]);
        index.add_ignored("a.env");
        assert_eq!(paths(&index.query("env", 10)), ["b.env", "a.env"]);
        assert_eq!(paths(&index.query("", 10)), ["b.env", "a.env"]);
    }

    #[test]
    fn ignored_marks_follow_adds_and_removes() {
        let mut index = index_of(&["src/a.rs"]);
        index.add_ignored(".env");
        index.add_ignored("logs/x.log");
        assert!(index.is_ignored(".env") && index.is_ignored("logs/x.log") && !index.is_ignored("src/a.rs"));
        // No longer ignored (its rule was removed): added again as a regular file.
        index.add(".env");
        assert!(!index.is_ignored(".env"));
        index.remove("logs");
        assert_eq!(index.paths(), [".env", "src/a.rs"]);
        index.add("logs/x.log");
        assert!(!index.is_ignored("logs/x.log"), "a removed file loses its mark");
    }

    #[test]
    fn empty_pattern_lists_first_paths_alphabetically() {
        let index = index_of(&["src/main.rs", "Cargo.toml", "README.md", "src/lib.rs"]);
        let items = index.query("", 3);
        assert_eq!(paths(&items), ["Cargo.toml", "README.md", "src/lib.rs"]);
        assert!(items.iter().all(|i| i.score == 0 && i.indices.is_empty()));
        assert_eq!(index.query("  ", 10).len(), 4);
        assert!(index.query("", 0).is_empty());
    }

    #[test]
    fn fuzzy_query_finds_and_ranks() {
        let index = index_of(&[
            "src/main.rs",
            "src/domain/manager_settings.rs",
            "docs/manual.md",
            "src/lib.rs",
            "tests/main_test.rs",
            "Cargo.toml",
        ]);

        let items = index.query("mnrs", 10);
        assert_eq!(items[0].path, "src/main.rs");
        assert_eq!(items[0].indices, [4, 7, 9, 10]);
        assert!(items[0].score > 0);
        assert!(!paths(&items).contains(&"Cargo.toml"));
        assert!(!paths(&items).contains(&"docs/manual.md"));
        // Descending score.
        assert!(items.windows(2).all(|w| w[0].score >= w[1].score));

        let items = index.query("main", 10);
        assert_eq!(paths(&items)[..2], ["src/main.rs", "tests/main_test.rs"]);
        assert_eq!(items[0].indices, [4, 5, 6, 7]);

        // A match on the file name beats a scattered match.
        let items = index.query("lib", 10);
        assert_eq!(items[0].path, "src/lib.rs");

        // The result count limit keeps the best ones.
        let top = index.query("rs", 2);
        assert_eq!(top.len(), 2);
        assert_eq!(paths(&top), paths(&index.query("rs", 10))[..2]);

        assert!(index.query("zzzz", 10).is_empty());
    }

    #[test]
    fn query_is_smart_case_and_space_separated() {
        let index = index_of(&["README.md", "src/readme_gen.rs", "docs/Intro.md"]);
        assert_eq!(index.query("readme", 10).len(), 2);
        // An uppercase letter in the pattern makes the match case-sensitive.
        assert_eq!(paths(&index.query("README", 10)), ["README.md"]);
        // Two words: both must match.
        assert_eq!(paths(&index.query("src gen", 10)), ["src/readme_gen.rs"]);
        assert_eq!(paths(&index.query("docs/intro", 10)), ["docs/Intro.md"]);
    }

    #[test]
    fn equal_scores_prefer_shorter_paths() {
        let index = index_of(&["b/x.rs", "a/x.rs", "abc/x.rs"]);
        let items = index.query("x.rs", 10);
        assert_eq!(items[0].score, items[1].score);
        assert_eq!(paths(&items)[..2], ["a/x.rs", "b/x.rs"]);
    }

    #[test]
    fn indices_are_char_offsets_for_non_ascii_paths() {
        let index = index_of(&["recipes/café/menu.txt"]);
        let items = index.query("menu", 10);
        assert_eq!(items.len(), 1);
        let chars: Vec<char> = items[0].path.chars().collect();
        let matched: String = items[0].indices.iter().map(|&i| chars[i as usize]).collect();
        assert_eq!(matched, "menu");
        assert_eq!(items[0].indices, [13, 14, 15, 16]);
    }

    #[test]
    fn add_and_remove_keep_the_index_sorted() {
        let mut index = index_of(&["src/b.rs", "src/a.rs"]);
        index.add("src/a.rs");
        index.add("./src/c.rs");
        index.add("win\\style\\path.rs");
        assert_eq!(index.paths(), ["src/a.rs", "src/b.rs", "src/c.rs", "win/style/path.rs"]);
        assert_eq!(paths(&index.query("path", 5)), ["win/style/path.rs"]);

        index.remove("src/b.rs");
        assert_eq!(index.paths(), ["src/a.rs", "src/c.rs", "win/style/path.rs"]);
        index.remove("not/found.rs");
        assert_eq!(index.len(), 3);
    }

    #[test]
    fn remove_drops_everything_under_a_directory() {
        let mut index = index_of(&["src", "src-old/x.rs", "src.bak", "src/a.rs", "src/deep/b.rs", "srcx/y.rs", "z.rs"]);
        index.remove("src/");
        assert_eq!(index.paths(), ["src-old/x.rs", "src.bak", "srcx/y.rs", "z.rs"]);
        index.remove("srcx");
        assert_eq!(index.paths(), ["src-old/x.rs", "src.bak", "z.rs"]);
    }

    #[test]
    fn item_serializes_as_camel_case() {
        let item = QuickOpenItem { path: "a/b".into(), score: 7, indices: vec![0, 2], ignored: false };
        assert_eq!(serde_json::to_value(&item).unwrap(), serde_json::json!({ "path": "a/b", "score": 7, "indices": [0, 2], "ignored": false }));
    }
}
