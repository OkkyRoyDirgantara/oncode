//! The status bar item ("SFTP: staging" and the transfer in progress) and the SFTP Output panel.

use gpui_kit::component::{h_flex, v_flex, ActiveTheme as _, Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{div, px, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _, Render, SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, TestSupportExt as _, Window};
use oncode_ui::Lucide;

use crate::state::{LastResult, SftpFolder};

pub struct SftpStatus {
    folder: Entity<SftpFolder>,
    _subscription: Subscription,
}

impl SftpStatus {
    pub fn new(folder: Entity<SftpFolder>, cx: &mut Context<Self>) -> Self {
        let subscription = cx.observe(&folder, |_, _, cx| cx.notify());
        Self { folder, _subscription: subscription }
    }
}

impl Render for SftpStatus {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let folder = self.folder.read(cx);
        let Some(profile) = folder.profile_name() else { return div().into_any_element() };
        // With several profiles this is the switcher.
        let several = folder.has_several_profiles();
        let theme = cx.theme();
        let activity = match (&folder.progress, &folder.last) {
            (Some(progress), _) => Some((format!("{} {}/{}", if progress.action == "Downloading" { "↓" } else { "↑" }, progress.done + 1, progress.total), theme.muted_foreground)),
            (None, Some(LastResult::Running(name))) => Some((format!("↑ {name}"), theme.muted_foreground)),
            (None, Some(LastResult::Done(name))) => Some((format!("✓ {name}"), theme.success)),
            (None, Some(LastResult::Failed(name))) => Some((format!("✗ {name}"), theme.danger)),
            (None, None) => None,
        };
        h_flex()
            .id("sftp-status")
            .test_support()
            .gap_1()
            .px_1()
            .text_xs()
            .cursor_pointer()
            .hover(|style| style.bg(theme.list_hover))
            .child(Icon::new(Lucide::Server).xsmall())
            .child(SharedString::from(format!("SFTP: {profile}")))
            .when(several, |el| el.child(Icon::new(Lucide::ChevronsUpDown).xsmall().text_color(theme.muted_foreground)))
            .when_some(activity, |el, (text, color)| el.child(div().text_color(color).child(SharedString::from(text))))
            .tooltip(move |window, cx| gpui_kit::component::tooltip::Tooltip::new(if several { "SFTP: switch the active profile" } else { "SFTP profile" }).build(window, cx))
            .on_click(|_, window, cx| oncode_ui::execute("sftp.setProfile", serde_json::Value::Null, window, cx))
            .into_any_element()
    }
}

pub struct SftpOutput {
    folder: Entity<SftpFolder>,
    _subscription: Subscription,
}

impl SftpOutput {
    pub fn new(folder: Entity<SftpFolder>, cx: &mut Context<Self>) -> Self {
        let subscription = cx.observe(&folder, |_, _, cx| cx.notify());
        Self { folder, _subscription: subscription }
    }
}

/// `HH:MM:SS` of a time (seconds since the Unix epoch, UTC).
fn clock(seconds: u64) -> String {
    let day = seconds % 86_400;
    format!("{:02}:{:02}:{:02}", day / 3600, (day % 3600) / 60, day % 60)
}

impl Render for SftpOutput {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let log = &self.folder.read(cx).log;
        let body = if log.is_empty() {
            div().px_3().py_2().text_sm().text_color(theme.muted_foreground).child("SFTP transfers are listed here.").into_any_element()
        } else {
            v_flex()
                .children(log.iter().enumerate().map(|(index, entry)| {
                    h_flex()
                        .id(SharedString::from(format!("sftp-log-{index}")))
                        .px_3()
                        .gap_2()
                        .font_family(theme.mono_font_family.clone())
                        .text_xs()
                        .child(div().flex_none().text_color(theme.muted_foreground).child(SharedString::from(clock(entry.time))))
                        .child(div().flex_none().w(px(70.)).truncate().text_color(theme.muted_foreground).child(SharedString::from(entry.profile.clone())))
                        .child(div().flex_none().w(px(64.)).child(SharedString::from(entry.action.clone())))
                        .child(div().flex_none().max_w(px(360.)).truncate().child(SharedString::from(entry.path.clone())))
                        .child(div().flex_1().min_w_0().text_color(if entry.ok { theme.muted_foreground } else { theme.danger }).child(SharedString::from(entry.message.clone())))
                }))
                .into_any_element()
        };
        div().id("sftp-output").test_support().size_full().overflow_y_scroll().py_1().child(body)
    }
}
