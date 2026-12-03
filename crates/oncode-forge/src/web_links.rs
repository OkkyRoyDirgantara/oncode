//! Links to a file, its lines, or a commit on the forge's website ("Open on Remote", "Copy Permalink").

use crate::model::{ForgeKind, RepoRef};

/// What a link points at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkTarget<'a> {
    /// A file as it is in commit `rev`, optionally with a line range (1-based, inclusive).
    File { rev: &'a str, path: &'a str, lines: Option<(u32, u32)> },
    /// A commit.
    Commit { sha: &'a str },
}

/// Percent-encodes one path segment: everything but unreserved characters and a few that are safe in a path.
fn encode_segment(segment: &str) -> String {
    let mut out = String::with_capacity(segment.len());
    for byte in segment.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' | b'!' | b'$' | b'&' | b'\'' | b'(' | b')' | b'*' | b'+' | b',' | b';' | b'=' | b':' | b'@' => out.push(byte as char),
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

fn encode_path(path: &str) -> String {
    path.split('/').filter(|s| !s.is_empty()).map(encode_segment).collect::<Vec<_>>().join("/")
}

/// The web address of `target` in `repo`. `web` is the site's origin without a trailing slash
/// (`https://github.com`, or a GitHub Enterprise / self-hosted GitLab address).
pub fn web_link(kind: ForgeKind, web: &str, repo: &RepoRef, target: LinkTarget) -> String {
    let base = format!("{}/{}/{}", web.trim_end_matches('/'), repo.owner, repo.name);
    // GitLab puts its own pages under `/-/`, so they cannot clash with group or project names.
    let dash = match kind {
        ForgeKind::GitHub => "",
        ForgeKind::GitLab => "/-",
    };
    match target {
        LinkTarget::Commit { sha } => format!("{base}{dash}/commit/{sha}"),
        LinkTarget::File { rev, path, lines } => {
            let mut url = format!("{base}{dash}/blob/{rev}/{}", encode_path(path));
            match (kind, lines) {
                (_, None) => {}
                (_, Some((start, end))) if end <= start => url.push_str(&format!("#L{start}")),
                (ForgeKind::GitHub, Some((start, end))) => url.push_str(&format!("#L{start}-L{end}")),
                (ForgeKind::GitLab, Some((start, end))) => url.push_str(&format!("#L{start}-{end}")),
            }
            url
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn repo(owner: &str, name: &str) -> RepoRef {
        RepoRef { host: "example".into(), owner: owner.into(), name: name.into() }
    }

    #[test]
    fn github_links() {
        let r = repo("acme", "app");
        let sha = "3f2c1a0b9e8d7c6b5a4f3e2d1c0b9a8f7e6d5c4b";
        assert_eq!(web_link(ForgeKind::GitHub, "https://github.com", &r, LinkTarget::File { rev: sha, path: "src/main.rs", lines: Some((10, 14)) }), format!("https://github.com/acme/app/blob/{sha}/src/main.rs#L10-L14"));
        assert_eq!(web_link(ForgeKind::GitHub, "https://github.com/", &r, LinkTarget::File { rev: sha, path: "README.md", lines: Some((3, 3)) }), format!("https://github.com/acme/app/blob/{sha}/README.md#L3"));
        assert_eq!(web_link(ForgeKind::GitHub, "https://github.com", &r, LinkTarget::File { rev: sha, path: "a.txt", lines: None }), format!("https://github.com/acme/app/blob/{sha}/a.txt"));
        assert_eq!(web_link(ForgeKind::GitHub, "https://github.com", &r, LinkTarget::Commit { sha }), format!("https://github.com/acme/app/commit/{sha}"));
    }

    #[test]
    fn gitlab_links_with_subgroups_and_enterprise_bases() {
        let r = repo("group/sub", "proj");
        assert_eq!(web_link(ForgeKind::GitLab, "https://gitlab.com", &r, LinkTarget::File { rev: "abc1234", path: "lib/x.py", lines: Some((5, 9)) }), "https://gitlab.com/group/sub/proj/-/blob/abc1234/lib/x.py#L5-9");
        assert_eq!(web_link(ForgeKind::GitLab, "https://git.example.com", &r, LinkTarget::Commit { sha: "abc1234" }), "https://git.example.com/group/sub/proj/-/commit/abc1234");
        assert_eq!(web_link(ForgeKind::GitHub, "https://ghe.example.com", &repo("o", "r"), LinkTarget::Commit { sha: "abc1234" }), "https://ghe.example.com/o/r/commit/abc1234");
    }

    #[test]
    fn paths_are_encoded_per_segment() {
        let r = repo("acme", "app");
        assert_eq!(web_link(ForgeKind::GitHub, "https://github.com", &r, LinkTarget::File { rev: "abc1234", path: "docs/my notes #1?.md", lines: None }), "https://github.com/acme/app/blob/abc1234/docs/my%20notes%20%231%3F.md");
        assert_eq!(web_link(ForgeKind::GitHub, "https://github.com", &r, LinkTarget::File { rev: "abc1234", path: "naïve.txt", lines: None }), "https://github.com/acme/app/blob/abc1234/na%C3%AFve.txt");
    }
}
