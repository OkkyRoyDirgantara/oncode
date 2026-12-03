//! The Remote Explorer: the server's side of the mapped folder, listed folder by folder as they are opened.
//! A file opens by downloading it to its place in the folder; the menus download, compare, reveal and
//! delete, and the top offers the profile, Refresh and Open SSH in Terminal.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::{ContextMenuExt as _, PopupMenu, PopupMenuItem};
use gpui_kit::component::{h_flex, v_flex, ActiveTheme as _, Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    div, px, AnyElement, App, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _, Render, SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, TestSupportExt as _,
    WeakEntity, Window,
};
use oncode_core::api::sftp as sftp_api;
use oncode_sftp::RemoteEntry;
use oncode_ui::overlay::{self, Confirm};
use oncode_ui::{spawn_core, Lucide};

use crate::actions;
use crate::state::{FolderEvent, SftpFolder};

pub const SIDEBAR_ID: &str = "sftp";

/// One shown row: a path relative to the mapped folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub path: String,
    pub depth: usize,
    pub entry: RemoteEntry,
}

pub struct RemoteExplorer {
    folder: Entity<SftpFolder>,
    /// Listings by folder (relative; empty for the top). `Err` holds why it could not be read.
    listings: HashMap<String, Result<Vec<RemoteEntry>, String>>,
    expanded: HashSet<String>,
    loading: HashSet<String>,
    /// The row revealed last (from "Reveal in Remote Explorer").
    selected: Option<String>,
    /// Folders asked for again while they were being listed: listed once more when that answer arrives.
    stale: HashSet<String>,
    _subscription: Subscription,
}

impl RemoteExplorer {
    pub fn new(folder: Entity<SftpFolder>, cx: &mut Context<Self>) -> Self {
        let subscription = cx.subscribe(&folder, |this: &mut Self, _, event: &FolderEvent, cx| match event {
            FolderEvent::ConfigChanged => this.refresh(cx),
            // After a transfer that changed the server, keeping the rows meanwhile.
            FolderEvent::RemoteChanged => this.reload_shown(cx),
            FolderEvent::Saved(_) => {}
        });
        let pending = folder.update(cx, |folder, _| folder.pending_reveal.take());
        let mut this = Self { folder, listings: HashMap::new(), expanded: HashSet::new(), loading: HashSet::new(), selected: None, stale: HashSet::new(), _subscription: subscription };
        this.load(String::new(), cx);
        if let Some(relative) = pending {
            this.reveal(&relative, cx);
        }
        this
    }

    /// Lists folder `relative` on the server.
    fn load(&mut self, relative: String, cx: &mut Context<Self>) {
        if !self.loading.insert(relative.clone()) {
            // The answer on its way may predate the change that asked for this.
            self.stale.insert(relative);
            return;
        }
        let (core, root, profile) = {
            let folder = self.folder.read(cx);
            (folder.env.core.clone(), folder.root.clone(), folder.profile.clone())
        };
        if !self.folder.read(cx).valid_config().is_some() {
            self.loading.remove(&relative);
            return;
        }
        let dir = relative.clone();
        let task = spawn_core(cx, async move { sftp_api::sftp_list(&core, root, profile, dir).await });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                this.loading.remove(&relative);
                let again = this.stale.remove(&relative);
                this.listings.insert(relative.clone(), result.map_err(|e| e.message));
                if again {
                    this.load(relative, cx);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Lists everything shown again (Refresh, another profile).
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        self.listings.clear();
        self.reload_shown(cx);
    }

    /// Lists the shown folders again without clearing them first, so the tree does not flicker.
    fn reload_shown(&mut self, cx: &mut Context<Self>) {
        let open: Vec<String> = std::iter::once(String::new()).chain(self.expanded.iter().cloned()).collect();
        for dir in open {
            self.load(dir, cx);
        }
    }

    fn toggle(&mut self, path: String, cx: &mut Context<Self>) {
        if self.expanded.remove(&path) {
            cx.notify();
            return;
        }
        self.expanded.insert(path.clone());
        if !self.listings.contains_key(&path) {
            self.load(path, cx);
        }
        cx.notify();
    }

    /// Opens the folders above `relative` and highlights it.
    pub fn reveal(&mut self, relative: &str, cx: &mut Context<Self>) {
        let parts: Vec<&str> = relative.split('/').filter(|p| !p.is_empty()).collect();
        for depth in 1..parts.len() {
            let dir = parts[..depth].join("/");
            self.expanded.insert(dir.clone());
            if !self.listings.contains_key(&dir) {
                self.load(dir, cx);
            }
        }
        self.selected = Some(relative.to_string());
        cx.notify();
    }

    /// The rows shown, in tree order.
    pub fn rows(&self) -> Vec<Row> {
        fn walk(this: &RemoteExplorer, dir: &str, depth: usize, out: &mut Vec<Row>) {
            let Some(Ok(entries)) = this.listings.get(dir) else { return };
            for entry in entries {
                let path = if dir.is_empty() { entry.name.clone() } else { format!("{dir}/{}", entry.name) };
                out.push(Row { path: path.clone(), depth, entry: entry.clone() });
                if entry.is_dir && this.expanded.contains(&path) {
                    walk(this, &path, depth + 1, out);
                }
            }
        }
        let mut rows = Vec::new();
        walk(self, "", 0, &mut rows);
        rows
    }

    /// The local path a remote path corresponds to.
    fn local_path(&self, relative: &str, cx: &App) -> Option<String> {
        let folder = self.folder.read(cx);
        let (_, profile) = folder.active_profile()?;
        let prefix = profile.local_prefix();
        let base = if prefix.is_empty() { Path::new(&folder.root).to_path_buf() } else { Path::new(&folder.root).join(prefix) };
        Some(base.join(relative).to_string_lossy().into_owned())
    }

    fn menu(this: &WeakEntity<Self>, row: &Row, mut menu: PopupMenu, cx: &App) -> PopupMenu {
        let Some(explorer) = this.upgrade() else { return menu };
        let Some(local) = explorer.read(cx).local_path(&row.path, cx) else { return menu };
        let folder = explorer.read(cx).folder.clone();
        let item = |label: &str, run: Box<dyn Fn(&mut Window, &mut App)>| {
            let run: std::rc::Rc<dyn Fn(&mut Window, &mut App)> = std::rc::Rc::from(run);
            PopupMenuItem::new(label.to_string()).on_click(move |_, window, cx| {
                let run = run.clone();
                window.defer(cx, move |window, cx| run(window, cx));
            })
        };
        if !row.entry.is_dir {
            let (folder_open, local_open) = (folder.clone(), local.clone());
            menu = menu.item(item("Open", Box::new(move |window, cx| actions::open_remote_file(&folder_open, local_open.clone(), window, cx))));
            let (folder_diff, local_diff) = (folder.clone(), local.clone());
            menu = menu.item(item("Diff with Local", Box::new(move |window, cx| actions::diff_with_remote(&folder_diff, local_diff.clone(), window, cx))));
        }
        let (folder_download, local_download) = (folder.clone(), local.clone());
        menu = menu.item(item(if row.entry.is_dir { "Download Folder" } else { "Download" }, Box::new(move |window, cx| actions::download_paths(&folder_download, vec![local_download.clone()], window, cx))));
        let local_reveal = local.clone();
        menu = menu.item(item("Reveal in Explorer", Box::new(move |window, cx| oncode_ui::execute("explorer.revealInExplorer", serde_json::json!([local_reveal.clone()]), window, cx))));
        let (relative, weak) = (row.path.clone(), this.clone());
        menu.separator().item(item("Delete on Server…", Box::new(move |window, cx| delete(&weak, relative.clone(), window, cx))))
    }

    fn render_row(&self, index: usize, row: &Row, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let path = row.path.clone();
        let is_dir = row.entry.is_dir;
        let expanded = self.expanded.contains(&row.path);
        let selected = self.selected.as_deref() == Some(row.path.as_str());
        let local = self.local_path(&row.path, cx);
        let folder = self.folder.clone();
        let weak = cx.weak_entity();
        let menu_row = row.clone();
        h_flex()
            .id(SharedString::from(format!("sftp-remote-{index}")))
            .test_support()
            .group("sftp-row")
            .w_full()
            .h(px(22.))
            .pl(px(8. + 12. * row.depth.min(16) as f32))
            .pr_1()
            .gap_1()
            .text_sm()
            .cursor_pointer()
            .when(selected, |el| el.bg(theme.list_active))
            .hover(|style| style.bg(theme.list_hover))
            .child(div().w(px(14.)).flex_none().when(is_dir, |el| el.child(Icon::new(if expanded { Lucide::ChevronDown } else { Lucide::ChevronRight }).xsmall().text_color(theme.muted_foreground))))
            .child(Icon::new(if is_dir { Lucide::Folder } else { Lucide::File }).xsmall().text_color(theme.muted_foreground))
            .child(div().flex_1().min_w_0().truncate().child(SharedString::from(row.entry.name.clone())))
            .child(
                Button::new(SharedString::from(format!("sftp-remote-download-{index}")))
                    .ghost()
                    .xsmall()
                    .icon(Lucide::Download)
                    .tooltip(if is_dir { "Download Folder" } else { "Download" })
                    .on_click({
                        let (folder, local) = (folder.clone(), local.clone());
                        move |_, window, cx| {
                            cx.stop_propagation();
                            if let Some(local) = local.clone() {
                                actions::download_paths(&folder, vec![local], window, cx);
                            }
                        }
                    }),
            )
            .on_click(cx.listener(move |this, _, window, cx| {
                this.selected = Some(path.clone());
                if is_dir {
                    this.toggle(path.clone(), cx);
                } else if let Some(local) = local.clone() {
                    actions::open_remote_file(&folder, local, window, cx);
                }
            }))
            .context_menu(move |menu, _, cx| Self::menu(&weak, &menu_row, menu, cx))
            .into_any_element()
    }
}

/// Removes a file or folder on the server, after asking.
fn delete(explorer: &WeakEntity<RemoteExplorer>, relative: String, window: &mut Window, cx: &mut App) {
    let Some(entity) = explorer.upgrade() else { return };
    let folder = entity.read(cx).folder.clone();
    let answer = overlay::confirm(Confirm::new("Delete on the server?", format!("{relative} is removed from the server. Your local copy stays."), "Delete").danger(), window, cx);
    let explorer = explorer.clone();
    window
        .spawn(cx, async move |cx| {
            if !answer.await {
                return;
            }
            if !actions::ensure_destination(&folder, cx).await {
                return;
            }
            let Ok(task) = cx.update(|_, cx| {
                let folder = folder.read(cx);
                let (core, root, profile) = (folder.env.core.clone(), folder.root.clone(), folder.profile.clone());
                let relative = relative.clone();
                spawn_core(cx, async move { sftp_api::sftp_delete_remote(&core, root, profile, relative).await })
            }) else {
                return;
            };
            let result = task.await;
            let _ = cx.update(|window, cx| match result {
                Ok(()) => {
                    let _ = explorer.update(cx, |explorer, cx| explorer.refresh(cx));
                }
                Err(error) => overlay::show_error(&error, window, cx),
            });
        })
        .detach();
}

impl Render for RemoteExplorer {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let folder = self.folder.read(cx);
        let profile = folder.profile_name();
        let header = h_flex()
            .w_full()
            .h(px(28.))
            .flex_none()
            .pl_3()
            .pr_1()
            .gap_0p5()
            .border_b_1()
            .border_color(theme.border)
            .child(div().min_w_0().truncate().text_xs().font_weight(gpui_kit::FontWeight::SEMIBOLD).child(SharedString::from(folder.active_profile().map(|(_, p)| p.host).unwrap_or_default())))
            .child(div().flex_1())
            .when_some(profile.clone(), |el, profile| {
                el.child(Button::new("sftp-remote-profile").ghost().xsmall().label(profile).tooltip("Switch Profile").on_click(|_, window, cx| oncode_ui::execute("sftp.setProfile", serde_json::Value::Null, window, cx)))
            })
            .child(Button::new("sftp-remote-ssh").ghost().xsmall().icon(Lucide::SquareTerminal).tooltip("Open SSH in Terminal").on_click({
                let folder = self.folder.clone();
                move |_, window, cx| actions::open_ssh_terminal(&folder, window, cx)
            }))
            .child(Button::new("sftp-remote-refresh").ghost().xsmall().icon(Lucide::RefreshCw).tooltip("Refresh").on_click(cx.listener(|this, _, _, cx| this.refresh(cx))));
        let message = |text: String, cx: &App| div().id("sftp-remote-message").test_support().px_3().py_3().text_sm().text_color(cx.theme().muted_foreground).child(SharedString::from(text)).into_any_element();
        let body = match (&folder.config, self.listings.get("")) {
            (None, _) => message("This folder has no .oncode/sftp.json.".into(), cx),
            (Some(Err(problem)), _) => message(problem.clone(), cx),
            (Some(Ok(_)), None) => message("Connecting…".into(), cx),
            (Some(Ok(_)), Some(Err(problem))) => message(problem.clone(), cx),
            (Some(Ok(_)), Some(Ok(entries))) if entries.is_empty() => message("The folder on the server is empty.".into(), cx),
            (Some(Ok(_)), Some(Ok(_))) => {
                let rows = self.rows();
                // The root row's menu: Open SSH in Terminal.
                let folder_entity = self.folder.clone();
                v_flex()
                    .id("sftp-remote-rows")
                    .size_full()
                    .overflow_y_scroll()
                    .children(rows.iter().enumerate().map(|(index, row)| self.render_row(index, row, cx)))
                    .child(div().id("sftp-remote-blank").flex_1().min_h(px(40.)).context_menu(move |menu: PopupMenu, _, _| {
                        let folder = folder_entity.clone();
                        menu.item(PopupMenuItem::new("Open SSH in Terminal").on_click(move |_, window, cx| actions::open_ssh_terminal(&folder, window, cx)))
                    }))
                    .into_any_element()
            }
        };
        v_flex().id("sftp-remote-explorer").size_full().child(header).child(div().flex_1().min_h_0().child(body))
    }
}
