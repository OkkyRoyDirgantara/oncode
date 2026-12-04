//! The Sync preview tab: what a sync would transfer, computed before anything is sent. The user unticks
//! files, and deleting files that exist only on the target is off until they ask for it.

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{h_flex, v_flex, ActiveTheme as _, Disableable as _, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    div, px, App, AppContext as _, Context, Entity, FocusHandle, Focusable, InteractiveElement as _, IntoElement, ParentElement as _, Render, SharedString, StatefulInteractiveElement as _, Styled as _, Task,
    TestSupportExt as _, Window,
};
use oncode_core::api::sftp as sftp_api;
use oncode_sftp::{Action, Direction, PlanItem, Reason, SyncPlan};
use oncode_ui::{overlay, spawn_core, Env, Lucide, TabContent, TabData, TabKind, ViewTab};
use serde_json::json;

use crate::state::SftpFolder;

pub const TAB_KIND: &str = "sftpSync";

/// A sync tab for `direction` of the mapped folder, or of `folder` (an absolute path inside it).
pub fn sync_tab(root: &str, profile: &str, direction: Direction, folder: Option<&str>) -> TabData {
    let (arrow, key) = match direction {
        Direction::LocalToRemote => ("Local → ", "up"),
        Direction::RemoteToLocal => ("Remote → ", "down"),
    };
    let title = match direction {
        Direction::LocalToRemote => format!("Sync: {arrow}{profile}"),
        Direction::RemoteToLocal => format!("Sync: {profile} → Local"),
    };
    TabData::new(TAB_KIND, title, json!({ "root": root, "profile": profile, "direction": key, "folder": folder })).with_id(format!("sftp-sync:{root}:{profile}:{key}:{}", folder.unwrap_or_default()))
}

enum PlanState {
    Loading,
    Ready(SyncPlan),
    Failed(String),
    Running,
    Done(String),
}

pub struct SyncView {
    env: Env,
    root: String,
    profile: String,
    direction: Direction,
    folder: Option<String>,
    state: PlanState,
    /// Whether each plan item is kept (deletes start unticked).
    kept: Vec<bool>,
    focus_handle: FocusHandle,
    _task: Task<()>,
}

impl Focusable for SyncView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl SyncView {
    pub fn new(env: Env, tab: &TabData, cx: &mut Context<Self>) -> Self {
        let direction = if tab.param_str("direction") == Some("down") { Direction::RemoteToLocal } else { Direction::LocalToRemote };
        let mut this = Self {
            env,
            root: tab.param_str("root").unwrap_or_default().to_string(),
            profile: tab.param_str("profile").unwrap_or_default().to_string(),
            direction,
            folder: tab.param_str("folder").map(String::from),
            state: PlanState::Loading,
            kept: Vec::new(),
            focus_handle: cx.focus_handle(),
            _task: Task::ready(()),
        };
        this.load(cx);
        this
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        self.state = PlanState::Loading;
        let (core, root, profile, direction, folder) = (self.env.core.clone(), self.root.clone(), self.profile.clone(), self.direction, self.folder.clone());
        let task = spawn_core(cx, async move { sftp_api::sftp_plan(&core, root, Some(profile), direction, folder).await });
        self._task = cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok(plan) => {
                        this.kept = plan.items.iter().map(|item| item.action != Action::Delete).collect();
                        this.state = PlanState::Ready(plan);
                    }
                    Err(error) => this.state = PlanState::Failed(error.message),
                }
                cx.notify();
            });
        });
    }

    /// The plan's items, for tests.
    pub fn plan(&self) -> Option<&SyncPlan> {
        match &self.state {
            PlanState::Ready(plan) => Some(plan),
            _ => None,
        }
    }

    pub fn result(&self) -> Option<&str> {
        match &self.state {
            PlanState::Done(text) => Some(text),
            _ => None,
        }
    }

    pub fn set_kept(&mut self, index: usize, kept: bool, cx: &mut Context<Self>) {
        if let Some(value) = self.kept.get_mut(index) {
            *value = kept;
            cx.notify();
        }
    }

    fn set_deletes(&mut self, kept: bool, cx: &mut Context<Self>) {
        if let PlanState::Ready(plan) = &self.state {
            for (index, item) in plan.items.iter().enumerate() {
                if item.action == Action::Delete {
                    self.kept[index] = kept;
                }
            }
            cx.notify();
        }
    }

    fn run(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let PlanState::Ready(plan) = &self.state else { return };
        let items: Vec<PlanItem> = plan.items.iter().zip(&self.kept).filter(|(_, kept)| **kept).map(|(item, _)| item.clone()).collect();
        if items.is_empty() {
            return;
        }
        let folder = oncode_ui::Workbench::for_window(window, cx).and_then(|w| crate::sftp_folder(w.read(cx)));
        let (core, root, profile, direction) = (self.env.core.clone(), self.root.clone(), self.profile.clone(), self.direction);
        cx.spawn_in(window, async move |this, cx| {
            // Uploads go to the server only once the user allowed that destination.
            if items.iter().any(|item| item.action == Action::Upload || (item.action == Action::Delete && direction == Direction::LocalToRemote)) {
                let Some(folder) = folder else { return };
                if !crate::actions::ensure_destination(&folder, None, cx).await {
                    return;
                }
            }
            let operation = format!("sftp-sync-{}", core.next_id());
            let _ = this.update(cx, |this, cx| {
                this.state = PlanState::Running;
                cx.notify();
            });
            let Ok(task) = cx.update(|_, cx| spawn_core(cx, async move { sftp_api::sftp_run_plan(&core, root, Some(profile), items, direction, Some(operation)).await })) else { return };
            let result = task.await;
            let _ = this.update_in(cx, |this, window, cx| {
                match result {
                    Ok(summary) => {
                        let mut text = format!("Synced {} file{}.", summary.done, if summary.done == 1 { "" } else { "s" });
                        if !summary.failed.is_empty() {
                            text.push_str(&format!(" {} failed, e.g. {}: {}", summary.failed.len(), summary.failed[0].0, summary.failed[0].1));
                            overlay::toast_error(text.clone(), window, cx);
                        } else {
                            overlay::toast_success(text.clone(), window, cx);
                        }
                        this.state = PlanState::Done(text);
                    }
                    Err(error) => {
                        overlay::show_error(&error, window, cx);
                        this.state = PlanState::Failed(error.message);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn describe(item: &PlanItem, direction: Direction) -> String {
        let size = |bytes: u64| if bytes >= 1024 * 1024 { format!("{:.1} MB", bytes as f64 / 1048576.0) } else if bytes >= 1024 { format!("{:.1} KB", bytes as f64 / 1024.0) } else { format!("{bytes} B") };
        match (item.reason, item.source, item.target) {
            (Reason::New, Some(source), _) => format!("new · {}", size(source.size)),
            (Reason::Changed, Some(source), Some(target)) => format!("changed · {} → {}", size(target.size), size(source.size)),
            (Reason::OnlyOnTarget, _, _) => match direction {
                Direction::LocalToRemote => "only on the server".to_string(),
                Direction::RemoteToLocal => "only in this folder".to_string(),
            },
            _ => String::new(),
        }
    }
}

impl Render for SyncView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let target = match self.direction {
            Direction::LocalToRemote => "the server",
            Direction::RemoteToLocal => "this folder",
        };
        let body = v_flex().id("sftp-sync").size_full().p_4().gap_2().overflow_y_scroll().track_focus(&self.focus_handle).bg(theme.background).text_sm();
        match &self.state {
            PlanState::Loading => body.child(h_flex().gap_2().child(Spinner::new()).child("Comparing the files on both sides…")).into_any_element(),
            PlanState::Running => body.child(h_flex().gap_2().child(Spinner::new()).child("Syncing…")).into_any_element(),
            PlanState::Failed(message) => body
                .child(div().text_color(theme.danger).child(SharedString::from(message.clone())))
                .child(Button::new("sftp-sync-retry").outline().small().label("Compare Again").on_click(cx.listener(|this, _, _, cx| this.load(cx))))
                .into_any_element(),
            PlanState::Done(text) => body
                .child(div().id("sftp-sync-done").test_support().child(SharedString::from(text.clone())))
                .child(Button::new("sftp-sync-again").outline().small().label("Compare Again").on_click(cx.listener(|this, _, _, cx| this.load(cx))))
                .into_any_element(),
            PlanState::Ready(plan) => {
                let transfers = plan.items.iter().filter(|i| i.action != Action::Delete).count();
                let deletes = plan.items.len() - transfers;
                let kept = self.kept.iter().filter(|k| **k).count();
                let all_deletes = deletes > 0 && plan.items.iter().zip(&self.kept).filter(|(i, _)| i.action == Action::Delete).all(|(_, k)| *k);
                let verb = match self.direction {
                    Direction::LocalToRemote => "to upload",
                    Direction::RemoteToLocal => "to download",
                };
                let mut list = v_flex().gap_0p5();
                for (index, item) in plan.items.iter().enumerate() {
                    let action = match item.action {
                        Action::Upload => "Upload",
                        Action::Download => "Download",
                        Action::Delete => "Delete",
                    };
                    list = list.child(
                        h_flex()
                            .gap_2()
                            .child(Checkbox::new(SharedString::from(format!("sftp-sync-item-{index}"))).checked(self.kept[index]).on_change(cx.listener(move |this, value: &bool, _, cx| this.set_kept(index, *value, cx))))
                            .child(div().w(px(64.)).flex_none().text_color(if item.action == Action::Delete { theme.danger } else { theme.foreground }).child(action))
                            .child(div().flex_1().min_w_0().truncate().child(SharedString::from(item.path.clone())))
                            .child(div().flex_none().text_xs().text_color(theme.muted_foreground).child(SharedString::from(Self::describe(item, self.direction)))),
                    );
                }
                body.child(div().text_lg().child(SharedString::from(match self.direction {
                    Direction::LocalToRemote => format!("Sync: Local → {}", self.profile),
                    Direction::RemoteToLocal => format!("Sync: {} → Local", self.profile),
                })))
                .child(div().text_xs().text_color(theme.muted_foreground).child(SharedString::from(format!("{transfers} {verb} · {} unchanged (hidden) · {deletes} only on {target}", plan.unchanged))))
                .child(if plan.items.is_empty() { div().id("sftp-sync-nothing").test_support().child("Both sides are the same: nothing to sync.").into_any_element() } else { list.into_any_element() })
                .child(
                    h_flex()
                        .gap_2()
                        .pt_2()
                        .when(deletes > 0, |el| {
                            el.child(Checkbox::new("sftp-sync-delete").label(format!("Also delete files missing from the source ({deletes})")).checked(all_deletes).on_change(cx.listener(|this, value: &bool, _, cx| this.set_deletes(*value, cx))))
                        })
                        .child(div().flex_1())
                        .child(Button::new("sftp-sync-run").primary().small().icon(Lucide::RefreshCw).label(format!("Sync {kept}")).disabled(kept == 0).on_click(cx.listener(|this, _, window, cx| this.run(window, cx)))),
                )
                .into_any_element()
            }
        }
    }
}

pub struct SyncKind;

impl TabKind for SyncKind {
    fn build(&self, tab: &TabData, env: &Env, _window: &mut Window, cx: &mut App) -> Box<dyn TabContent> {
        let (env, tab) = (env.clone(), tab.clone());
        Box::new(ViewTab(cx.new(|cx| SyncView::new(env, &tab, cx))))
    }

    fn icon(&self, _tab: &TabData) -> Option<Lucide> {
        Some(Lucide::RefreshCw)
    }
}

/// Opens the sync tab.
pub fn open_sync(folder: &Entity<SftpFolder>, direction: Direction, subfolder: Option<String>, window: &mut Window, cx: &mut App) {
    let (root, profile) = {
        let folder = folder.read(cx);
        (folder.root.clone(), folder.profile_name())
    };
    let Some(profile) = profile else { return };
    let tab = sync_tab(&root, &profile, direction, subfolder.as_deref().filter(|f| *f != root));
    if let Some(workbench) = oncode_ui::Workbench::for_window(window, cx) {
        workbench.update(cx, |workbench, cx| {
            workbench.open_tab(tab, oncode_ui::OpenOptions::default(), window, cx);
        });
    }
}
