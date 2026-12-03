//! The new-version notice: whether a newer release of OnCode is published on GitHub.
//!
//! Only notifies; downloading and installing is left to the user (an installer that replaces itself
//! needs a signing key the project does not have yet). The automatic check runs at most once a day
//! and can be turned off with `workbench.checkForUpdates`.

use std::time::{SystemTime, UNIX_EPOCH};

use oncode_forge::release::latest_release;
use oncode_forge::{parse_remote_url, ForgeErrorCode};
use semver::Version;

use crate::error::{AppError, AppResult};
use crate::state::Shared;

/// GitHub's REST API, where releases are looked up.
pub const GITHUB_API: &str = "https://api.github.com";

/// The repository whose releases are checked: `repository` in the workspace's `Cargo.toml`.
const REPOSITORY: &str = env!("CARGO_PKG_REPOSITORY");

/// Seconds between two automatic checks.
const CHECK_INTERVAL: f64 = 24.0 * 60.0 * 60.0;

/// A release newer than the running app.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateInfo {
    /// The new version, without the tag's `v` (e.g. `0.4.0`).
    pub version: String,
    /// The release page.
    pub url: String,
}

/// The running app's version.
pub fn current_version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}

/// `v0.4.0` or `0.4.0` → a version; anything else is not a release this app understands.
fn parse_version(text: &str) -> Option<Version> {
    Version::parse(text.trim().trim_start_matches('v')).ok()
}

/// Whether an automatic check is due: never checked, more than a day ago, or the clock went backwards.
pub fn is_due(last_check: Option<f64>, now: f64) -> bool {
    match last_check {
        None => true,
        Some(last) => now - last >= CHECK_INTERVAL || now < last,
    }
}

/// Whether `latest` should be offered to someone running `current`: it must be newer, and not the
/// version they chose to skip (a manual check offers it anyway). Pre-releases are never offered.
pub fn should_notify(current: &str, latest: &str, skipped: Option<&str>, manual: bool) -> bool {
    let (Some(current), Some(latest)) = (parse_version(current), parse_version(latest)) else { return false };
    if !latest.pre.is_empty() || latest <= current {
        return false;
    }
    manual || skipped.and_then(parse_version).is_none_or(|skipped| skipped != latest)
}

fn now() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0)
}

/// Checks for a newer release. `manual` is Help → Check for Updates: it ignores the setting, the daily
/// limit, and a skipped version. `Ok(None)` means there is nothing to offer (or the automatic check is
/// off or not due); errors are for the manual check to show.
pub async fn update_check(core: &Shared, manual: bool) -> AppResult<Option<UpdateInfo>> {
    if !manual {
        if !core.user_settings().workbench.check_for_updates || !is_due(core.store.last_update_check(), now()) {
            return Ok(None);
        }
        // Recorded before asking, so a failing check (offline, rate limit) is not repeated at every launch.
        core.store.set_last_update_check(now());
    }
    let repo = parse_remote_url(REPOSITORY).ok_or_else(|| AppError::new("update", "This build does not know where its releases are published."))?;
    let release = latest_release(&core.update_api_base(), &repo).await.map_err(|error| match error.code {
        ForgeErrorCode::NotFound => AppError::new("update", "No release of OnCode has been published yet."),
        _ => AppError::new("update", error.message),
    })?;
    let version = release.tag.trim().trim_start_matches('v').to_string();
    let skipped = core.store.skipped_version();
    if !should_notify(current_version(), &version, skipped.as_deref(), manual) {
        return Ok(None);
    }
    Ok(Some(UpdateInfo { version, url: release.html_url }))
}

/// "Skip This Version": the automatic check does not offer `version` again.
pub fn update_skip(core: &Shared, version: &str) {
    core.store.set_skipped_version(version);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::TestCore;
    use serde_json::json;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    #[test]
    fn only_a_newer_release_that_was_not_skipped_is_offered() {
        assert!(should_notify("0.3.0", "0.4.0", None, false));
        assert!(should_notify("0.3.0", "v0.3.1", None, false));
        assert!(!should_notify("0.3.0", "0.3.0", None, false), "same version");
        assert!(!should_notify("0.4.0", "0.3.9", None, false), "older");
        assert!(!should_notify("0.3.0", "0.4.0-beta.1", None, true), "pre-release");
        assert!(!should_notify("0.3.0", "nightly", None, true), "not a version");

        assert!(!should_notify("0.3.0", "0.4.0", Some("0.4.0"), false), "skipped");
        assert!(should_notify("0.3.0", "0.4.0", Some("0.4.0"), true), "a manual check offers it anyway");
        assert!(should_notify("0.3.0", "0.4.1", Some("0.4.0"), false), "a newer one than the skipped version");
    }

    #[test]
    fn the_automatic_check_runs_at_most_once_a_day() {
        assert!(is_due(None, 1000.0));
        assert!(!is_due(Some(1000.0), 1000.0 + 3600.0));
        assert!(is_due(Some(1000.0), 1000.0 + CHECK_INTERVAL));
        assert!(is_due(Some(1000.0), 10.0), "a clock that went backwards");
    }

    #[test]
    fn the_repository_is_known() {
        let repo = parse_remote_url(REPOSITORY).expect("repository in Cargo.toml");
        assert_eq!(repo.host, "github.com");
    }

    async fn mock_release(tag: &str) -> MockServer {
        let server = MockServer::start().await;
        let repo = parse_remote_url(REPOSITORY).unwrap();
        Mock::given(method("GET"))
            .and(path(format!("/repos/{}/{}/releases/latest", repo.owner, repo.name)))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "tag_name": tag, "html_url": format!("https://example.test/releases/{tag}") })))
            .mount(&server)
            .await;
        server
    }

    #[tokio::test]
    async fn the_automatic_check_follows_the_setting_the_daily_limit_and_a_skipped_version() {
        let t = TestCore::new();
        let server = mock_release("v99.0.0").await;
        t.core.set_update_api_base(&server.uri());

        let found = update_check(&t.core, false).await.unwrap().expect("a newer release");
        assert_eq!(found, UpdateInfo { version: "99.0.0".into(), url: "https://example.test/releases/v99.0.0".into() });
        assert!(update_check(&t.core, false).await.unwrap().is_none(), "checked less than a day ago");
        assert!(update_check(&t.core, true).await.unwrap().is_some(), "a manual check is not limited");

        update_skip(&t.core, "99.0.0");
        assert!(update_check(&t.core, true).await.unwrap().is_some(), "a manual check offers a skipped version");
        t.core.store.set_last_update_check(0.0);
        assert!(update_check(&t.core, false).await.unwrap().is_none(), "skipped");

        let mut settings = t.core.user_settings();
        settings.workbench.check_for_updates = false;
        t.core.set_user_settings(settings).unwrap();
        t.core.store.set_last_update_check(0.0);
        assert_eq!(server.received_requests().await.unwrap().len(), 4);
        assert!(update_check(&t.core, false).await.unwrap().is_none());
        assert_eq!(server.received_requests().await.unwrap().len(), 4, "turned off: nothing is sent");
    }

    #[tokio::test]
    async fn a_missing_release_is_explained() {
        let t = TestCore::new();
        let server = MockServer::start().await;
        t.core.set_update_api_base(&server.uri());
        let error = update_check(&t.core, true).await.unwrap_err();
        assert_eq!(error.to_string(), "No release of OnCode has been published yet.");
    }
}
