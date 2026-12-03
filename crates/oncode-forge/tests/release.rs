//! The latest-release lookup (new-version notice) against a mock HTTP server.

mod common;

use common::{assert_error, header, received, repo};
use oncode_forge::release::{latest_release, Release};
use oncode_forge::ForgeErrorCode;
use serde_json::json;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

#[tokio::test]
async fn latest_release_reads_the_tag_and_page_without_a_login() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/app/releases/latest"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "tag_name": "v0.4.0",
            "html_url": "https://github.com/acme/app/releases/tag/v0.4.0",
            "name": "OnCode v0.4.0",
            "draft": false,
            "prerelease": false,
        })))
        .mount(&server)
        .await;

    let release = latest_release(&format!("{}/", server.uri()), &repo("github.com", "acme", "app")).await.unwrap();
    assert_eq!(release, Release { tag: "v0.4.0".into(), html_url: "https://github.com/acme/app/releases/tag/v0.4.0".into() });

    let requests = received(&server).await;
    assert_eq!(requests.len(), 1);
    assert_eq!(header(&requests[0], "authorization"), None, "no credentials are sent");
    assert_eq!(header(&requests[0], "user-agent"), Some("OnCode"));
}

#[tokio::test]
async fn missing_release_and_rate_limit_are_errors() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/none/releases/latest"))
        .respond_with(ResponseTemplate::new(404).set_body_json(json!({"message": "Not Found"})))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/acme/busy/releases/latest"))
        .respond_with(ResponseTemplate::new(403).insert_header("x-ratelimit-remaining", "0").set_body_json(json!({"message": "API rate limit exceeded"})))
        .mount(&server)
        .await;

    let missing = latest_release(&server.uri(), &repo("github.com", "acme", "none")).await.unwrap_err();
    assert_error(&missing, ForgeErrorCode::NotFound, "no-token-is-sent");
    let busy = latest_release(&server.uri(), &repo("github.com", "acme", "busy")).await.unwrap_err();
    assert_error(&busy, ForgeErrorCode::RateLimited, "no-token-is-sent");
}
