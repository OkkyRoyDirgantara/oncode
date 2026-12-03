//! The new-version notice: an automatic check a little after launch (at most once a day, see
//! `oncode_core::api::update`) and Help → Check for Updates.

use std::time::Duration;

use gpui_kit::component::notification::NotificationType;
use gpui_kit::{App, Window};
use oncode_core::api::update::{self as update_api, UpdateInfo};

use crate::app::{core, spawn_core};
use crate::commands::Command;
use crate::overlay::{self, NoticeAction};
use crate::workbench::Workbench;

/// The automatic check waits this long after launch, so it does not compete with opening the folder.
const AUTOMATIC_DELAY: Duration = Duration::from_secs(10);

pub(crate) fn register(workbench: &mut Workbench) {
    workbench.register_command(Command::new("update.check", "Check for Updates…", |_, window, cx| check_now(window, cx)).category("Help"));
}

/// Starts the automatic check. Called once per process, after the first window opened (not from
/// [`crate::init`], which tests call too).
pub fn start_automatic_check(cx: &mut App) {
    cx.spawn(async move |cx| {
        cx.background_executor().timer(AUTOMATIC_DELAY).await;
        let task = cx.update(|cx| {
            let core = core(cx);
            spawn_core(cx, async move { update_api::update_check(&core, false).await })
        });
        // Failures of the automatic check are not shown: being offline is not worth a message.
        let Ok(Some(info)) = task.await else { return };
        cx.update(|cx| {
            let window = cx.active_window().or_else(|| cx.windows().first().copied());
            if let Some(window) = window {
                let _ = window.update(cx, |_, window, cx| show(&info, window, cx));
            }
        });
    })
    .detach();
}

/// Help → Check for Updates: always asks, and says so when there is nothing newer.
fn check_now(window: &mut Window, cx: &mut App) {
    let core = core(cx);
    let task = spawn_core(cx, async move { update_api::update_check(&core, true).await });
    let handle = window.window_handle();
    cx.spawn(async move |cx| {
        let result = task.await;
        let _ = handle.update(cx, |_, window, cx| match result {
            Ok(Some(info)) => show(&info, window, cx),
            Ok(None) => overlay::toast_success(format!("OnCode {} is up to date.", update_api::current_version()), window, cx),
            Err(error) => overlay::show_error(&error, window, cx),
        });
    })
    .detach();
}

fn show(info: &UpdateInfo, window: &mut Window, cx: &mut App) {
    let (version, url) = (info.version.clone(), info.url.clone());
    overlay::notify(
        NotificationType::Info,
        "update-available",
        format!("OnCode {} is available", info.version),
        format!("You are using {}.", update_api::current_version()),
        vec![
            NoticeAction::new("update-skip", "Skip This Version", move |_, cx| {
                let (core, version) = (core(cx), version.clone());
                spawn_core(cx, async move { update_api::update_skip(&core, &version) }).detach();
            }),
            NoticeAction::new("update-download", "Download", move |_, cx| {
                // The address comes from GitHub's answer: only web pages are opened.
                if url.starts_with("https://") || url.starts_with("http://") {
                    cx.open_url(&url);
                }
            })
            .primary(),
        ],
        window,
        cx,
    );
}
