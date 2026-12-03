//! The latest published release of a GitHub repository, for the "new version available" notice.

use reqwest::header::ACCEPT;
use serde::Deserialize;

use crate::error::{ForgeError, Result};
use crate::http::{client, send, status_error};
use crate::model::RepoRef;

/// A published release.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Release {
    /// The release's tag, e.g. `v0.4.0`.
    pub tag: String,
    /// The release page, where the installers are.
    pub html_url: String,
}

#[derive(Deserialize)]
struct GhRelease {
    tag_name: String,
    html_url: String,
}

/// The latest release of `repo` on GitHub; `api_base` is `https://api.github.com` outside tests.
/// GitHub leaves drafts and pre-releases out of this answer. No login is used: the request carries
/// nothing but the user agent.
pub async fn latest_release(api_base: &str, repo: &RepoRef) -> Result<Release> {
    let url = format!("{}/repos/{}/{}/releases/latest", api_base.trim_end_matches('/'), repo.owner, repo.name);
    let request = client()?.get(url).header(ACCEPT, "application/vnd.github+json").header("X-GitHub-Api-Version", "2022-11-28");
    let reply = send(request, "github.com").await?;
    if !reply.status.is_success() {
        return Err(status_error(&reply, "github.com"));
    }
    let release: GhRelease = serde_json::from_slice(&reply.body)
        .map_err(|err| ForgeError::invalid_response(format!("The release information from github.com could not be understood: {err}")))?;
    Ok(Release { tag: release.tag_name, html_url: release.html_url })
}
