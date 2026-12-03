//! Help → Check for Updates against a mock GitHub.

use gpui_kit::test::TestWindowExt as _;
use gpui_kit::TestAppContext;
use oncode_ui::testing::{TestApp, TestWindow};
use serde_json::json;
use wiremock::matchers::{method, path_regex};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn find(window: &TestWindow, cx: &mut TestAppContext, id: &'static str) -> bool {
    window.update(cx, |window, cx| {
        window.render_frame(cx);
        window.try_find(id).is_some()
    })
}

async fn wait_for(window: &TestWindow, cx: &mut TestAppContext, id: &'static str) {
    for _ in 0..300 {
        if find(window, cx, id) {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
        cx.run_until_parked();
    }
    panic!("{id} did not appear");
}

fn mock_github(app: &TestApp, tag: &'static str) -> MockServer {
    app.runtime.block_on(async {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path_regex(r"^/repos/[^/]+/[^/]+/releases/latest$"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "tag_name": tag, "html_url": format!("https://example.test/releases/{tag}") })))
            .mount(&server)
            .await;
        server
    })
}

#[gpui_kit::test]
async fn check_for_updates_offers_a_newer_release_and_remembers_a_skipped_one(cx: &mut TestAppContext) {
    let app = TestApp::new(cx);
    let server = mock_github(&app, "v99.0.0");
    app.core.set_update_api_base(&server.uri());
    let window = app.open(None, cx).await;

    assert!(window.run_command(cx, "update.check"));
    wait_for(&window, cx, "update-available").await;
    assert!(find(&window, cx, "update-download"));

    window.update(cx, |window, cx| window.click("update-skip", cx));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while app.core.store.skipped_version().as_deref() != Some("99.0.0") {
        assert!(std::time::Instant::now() < deadline, "the skipped version was not stored");
        std::thread::sleep(std::time::Duration::from_millis(20));
        cx.run_until_parked();
    }
}

#[gpui_kit::test]
async fn check_for_updates_says_when_oncode_is_up_to_date(cx: &mut TestAppContext) {
    let app = TestApp::new(cx);
    let server = mock_github(&app, "v0.0.1");
    app.core.set_update_api_base(&server.uri());
    let window = app.open(None, cx).await;

    assert!(window.run_command(cx, "update.check"));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while app.runtime.block_on(server.received_requests()).unwrap_or_default().is_empty() {
        assert!(std::time::Instant::now() < deadline, "GitHub was not asked");
        std::thread::sleep(std::time::Duration::from_millis(20));
        cx.run_until_parked();
    }
    for _ in 0..10 {
        cx.run_until_parked();
    }
    assert!(!find(&window, cx, "update-available"), "nothing newer: no notification");
}
