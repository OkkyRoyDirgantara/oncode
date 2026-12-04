//! The Remote Explorer: the server's side of the mapped folder, listed folder by folder as they are opened.
//! A file opens by downloading it to its place in the folder; the menus download, compare, reveal and
//! delete, and the top offers the profile switcher, Refresh and Open SSH in Terminal.
//!
//! With several profiles, each is a root of its own (its name, its server, and which one is active), opened and
//! browsed on its own: what is done in a profile's tree goes to that profile's server, whichever profile is active.
//! The active profile (upload on save, the commands, the status bar) is switched from the header, the status bar,
//! or a profile's menu.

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

/// One shown row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    /// The profile whose server the row is on.
    pub profile: String,
    /// Relative to the profile's mapped folder; empty for a profile's own row.
    pub path: String,
    pub depth: usize,
    pub kind: RowKind,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RowKind {
    /// A profile, when the folder has several: its server, whether it is the active one, and whether it is open.
    Profile { destination: String, active: bool, open: bool },
    /// A file or folder on the server.
    Entry(RemoteEntry),
    /// Under an open profile: connecting, why it could not be listed, or that its folder is empty.
    Note { text: String, error: bool },
}

/// What is listed of one profile's server.
#[derive(Default)]
struct Tree {
    /// Listings by folder (relative; empty for the top). `Err` holds why it could not be read.
    listings: HashMap<String, Result<Vec<RemoteEntry>, String>>,
    expanded: HashSet<String>,
    loading: HashSet<String>,
    /// Folders asked for again while they were being listed: listed once more when that answer arrives.
    stale: HashSet<String>,
}

pub struct RemoteExplorer {
    folder: Entity<SftpFolder>,
    /// By profile name.
    trees: HashMap<String, Tree>,
    /// With several profiles: those whose root is open.
    open_profiles: HashSet<String>,
    /// The row revealed or clicked last: (profile, path).
    selected: Option<(String, String)>,
    _subscription: Subscription,
}

impl RemoteExplorer {
    pub fn new(folder: Entity<SftpFolder>, cx: &mut Context<Self>) -> Self {
        let subscription = cx.subscribe(&folder, |this: &mut Self, _, event: &FolderEvent, cx| match event {
            FolderEvent::ConfigChanged => this.refresh(cx),
            FolderEvent::ProfileChanged => this.show_active(cx),
            // After a transfer that changed the server, keeping the rows meanwhile.
            FolderEvent::RemoteChanged => this.reload_shown(cx),
            FolderEvent::Saved(_) => {}
        });
        let pending = folder.update(cx, |folder, _| folder.pending_reveal.take());
        let mut this = Self { folder, trees: HashMap::new(), open_profiles: HashSet::new(), selected: None, _subscription: subscription };
        this.show_active(cx);
        if let Some(relative) = pending {
            this.reveal(&relative, cx);
        }
        this
    }

    fn active(&self, cx: &App) -> Option<String> {
        self.folder.read(cx).profile_name()
    }

    fn several(&self, cx: &App) -> bool {
        self.folder.read(cx).has_several_profiles()
    }

    /// The profiles whose trees are shown: all the open ones with several profiles, otherwise the active one.
    fn shown_profiles(&self, cx: &App) -> Vec<String> {
        let folder = self.folder.read(cx);
        if folder.has_several_profiles() {
            folder.profiles().into_iter().map(|(name, _)| name).filter(|name| self.open_profiles.contains(name)).collect()
        } else {
            folder.profile_name().into_iter().collect()
        }
    }

    /// Shows the active profile's tree (opening its root among several), listing it if it was not yet.
    fn show_active(&mut self, cx: &mut Context<Self>) {
        let Some(active) = self.active(cx) else {
            cx.notify();
            return;
        };
        self.open_profiles.insert(active.clone());
        if !self.trees.get(&active).is_some_and(|tree| tree.listings.contains_key("")) {
            self.load(&active, String::new(), cx);
        }
        cx.notify();
    }

    /// Lists folder `relative` of `profile`'s server.
    fn load(&mut self, profile: &str, relative: String, cx: &mut Context<Self>) {
        if self.folder.read(cx).valid_config().is_none() {
            return;
        }
        let tree = self.trees.entry(profile.to_string()).or_default();
        if !tree.loading.insert(relative.clone()) {
            // The answer on its way may predate the change that asked for this.
            tree.stale.insert(relative);
            return;
        }
        let (core, root) = {
            let folder = self.folder.read(cx);
            (folder.env.core.clone(), folder.root.clone())
        };
        let (dir, name) = (relative.clone(), profile.to_string());
        let task = spawn_core(cx, async move { sftp_api::sftp_list(&core, root, Some(name), dir).await });
        let profile = profile.to_string();
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                let tree = this.trees.entry(profile.clone()).or_default();
                tree.loading.remove(&relative);
                let again = tree.stale.remove(&relative);
                tree.listings.insert(relative.clone(), result.map_err(|e| e.message));
                if again {
                    this.load(&profile, relative, cx);
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    /// Lists everything shown again (Refresh, a changed configuration).
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        // Profiles that are no longer configured go away.
        let configured: HashSet<String> = self.folder.read(cx).profiles().into_iter().map(|(name, _)| name).collect();
        self.trees.retain(|name, _| configured.contains(name));
        self.open_profiles.retain(|name| configured.contains(name));
        for tree in self.trees.values_mut() {
            tree.listings.clear();
        }
        if let Some(active) = self.active(cx) {
            self.open_profiles.insert(active);
        }
        self.reload_shown(cx);
    }

    /// Lists the shown folders again without clearing them first, so the tree does not flicker.
    fn reload_shown(&mut self, cx: &mut Context<Self>) {
        for profile in self.shown_profiles(cx) {
            let expanded: Vec<String> = self.trees.get(&profile).map(|tree| tree.expanded.iter().cloned().collect()).unwrap_or_default();
            for dir in std::iter::once(String::new()).chain(expanded) {
                self.load(&profile, dir, cx);
            }
        }
        cx.notify();
    }

    fn toggle(&mut self, profile: &str, path: String, cx: &mut Context<Self>) {
        let tree = self.trees.entry(profile.to_string()).or_default();
        if tree.expanded.remove(&path) {
            cx.notify();
            return;
        }
        tree.expanded.insert(path.clone());
        if !tree.listings.contains_key(&path) {
            self.load(profile, path, cx);
        }
        cx.notify();
    }

    /// Opens or closes a profile's root (with several profiles); it is listed the first time it opens.
    pub fn toggle_profile(&mut self, profile: &str, cx: &mut Context<Self>) {
        if self.open_profiles.remove(profile) {
            cx.notify();
            return;
        }
        self.open_profiles.insert(profile.to_string());
        if !self.trees.get(profile).is_some_and(|tree| tree.listings.contains_key("")) {
            self.load(profile, String::new(), cx);
        }
        cx.notify();
    }

    /// Opens the folders above `relative` in the active profile's tree and highlights it.
    pub fn reveal(&mut self, relative: &str, cx: &mut Context<Self>) {
        let Some(profile) = self.active(cx) else { return };
        self.open_profiles.insert(profile.clone());
        let parts: Vec<&str> = relative.split('/').filter(|p| !p.is_empty()).collect();
        for depth in 1..parts.len() {
            let dir = parts[..depth].join("/");
            let tree = self.trees.entry(profile.clone()).or_default();
            tree.expanded.insert(dir.clone());
            if !tree.listings.contains_key(&dir) {
                self.load(&profile, dir, cx);
            }
        }
        if !self.trees.get(&profile).is_some_and(|tree| tree.listings.contains_key("")) {
            self.load(&profile, String::new(), cx);
        }
        self.selected = Some((profile, relative.to_string()));
        cx.notify();
    }

    /// The rows shown, in tree order. With one profile its files are listed at the top level; with several, each
    /// profile is a row, followed by its files when it is open.
    pub fn rows(&self, cx: &App) -> Vec<Row> {
        fn walk(tree: &Tree, profile: &str, dir: &str, depth: usize, out: &mut Vec<Row>) {
            let Some(Ok(entries)) = tree.listings.get(dir) else { return };
            for entry in entries {
                let path = if dir.is_empty() { entry.name.clone() } else { format!("{dir}/{}", entry.name) };
                out.push(Row { profile: profile.to_string(), path: path.clone(), depth, kind: RowKind::Entry(entry.clone()) });
                if entry.is_dir && tree.expanded.contains(&path) {
                    walk(tree, profile, &path, depth + 1, out);
                }
            }
        }
        let folder = self.folder.read(cx);
        let mut rows = Vec::new();
        if !folder.has_several_profiles() {
            if let Some(tree) = folder.profile_name().and_then(|name| self.trees.get(&name).map(|tree| (name, tree))) {
                walk(tree.1, &tree.0, "", 0, &mut rows);
            }
            return rows;
        }
        let active = folder.profile_name();
        for (name, profile) in folder.profiles() {
            let open = self.open_profiles.contains(&name);
            rows.push(Row { profile: name.clone(), path: String::new(), depth: 0, kind: RowKind::Profile { destination: profile.destination(), active: active.as_deref() == Some(name.as_str()), open } });
            if !open {
                continue;
            }
            let note = |text: &str, error: bool| Row { profile: name.clone(), path: String::new(), depth: 1, kind: RowKind::Note { text: text.to_string(), error } };
            match self.trees.get(&name).and_then(|tree| tree.listings.get("")) {
                None => rows.push(note("Connecting…", false)),
                Some(Err(problem)) => rows.push(note(problem, true)),
                Some(Ok(entries)) if entries.is_empty() => rows.push(note("The folder on the server is empty.", false)),
                Some(Ok(_)) => walk(&self.trees[&name], &name, "", 1, &mut rows),
            }
        }
        rows
    }

    /// The local path a remote path of `profile` corresponds to.
    fn local_path(&self, profile: &str, relative: &str, cx: &App) -> Option<String> {
        let folder = self.folder.read(cx);
        let (_, profile) = folder.valid_config()?.profile(Some(profile))?;
        let prefix = profile.local_prefix();
        let base = if prefix.is_empty() { Path::new(&folder.root).to_path_buf() } else { Path::new(&folder.root).join(prefix) };
        Some(base.join(relative).to_string_lossy().into_owned())
    }

    fn menu(this: &WeakEntity<Self>, row: &Row, mut menu: PopupMenu, cx: &App) -> PopupMenu {
        let Some(explorer) = this.upgrade() else { return menu };
        let RowKind::Entry(entry) = &row.kind else { return menu };
        let Some(local) = explorer.read(cx).local_path(&row.profile, &row.path, cx) else { return menu };
        let folder = explorer.read(cx).folder.clone();
        let item = |label: &str, run: Box<dyn Fn(&mut Window, &mut App)>| {
            let run: std::rc::Rc<dyn Fn(&mut Window, &mut App)> = std::rc::Rc::from(run);
            PopupMenuItem::new(label.to_string()).on_click(move |_, window, cx| {
                let run = run.clone();
                window.defer(cx, move |window, cx| run(window, cx));
            })
        };
        if !entry.is_dir {
            let (folder_open, local_open, profile) = (folder.clone(), local.clone(), row.profile.clone());
            menu = menu.item(item("Open", Box::new(move |window, cx| actions::open_remote_file(&folder_open, local_open.clone(), Some(&profile), window, cx))));
            let (folder_diff, local_diff, profile) = (folder.clone(), local.clone(), row.profile.clone());
            menu = menu.item(item("Diff with Local", Box::new(move |window, cx| actions::diff_with_remote(&folder_diff, local_diff.clone(), Some(&profile), window, cx))));
        }
        let (folder_download, local_download, profile) = (folder.clone(), local.clone(), row.profile.clone());
        menu = menu.item(item(
            if entry.is_dir { "Download Folder" } else { "Download" },
            Box::new(move |window, cx| actions::download_paths(&folder_download, vec![local_download.clone()], Some(&profile), window, cx)),
        ));
        let local_reveal = local.clone();
        menu = menu.item(item("Reveal in Explorer", Box::new(move |window, cx| oncode_ui::execute("explorer.revealInExplorer", serde_json::json!([local_reveal.clone()]), window, cx))));
        let (relative, profile, weak) = (row.path.clone(), row.profile.clone(), this.clone());
        menu.separator().item(item("Delete on Server…", Box::new(move |window, cx| delete(&weak, profile.clone(), relative.clone(), window, cx))))
    }

    /// The menu of a profile's row.
    fn profile_menu(this: &WeakEntity<Self>, profile: &str, active: bool, menu: PopupMenu) -> PopupMenu {
        let (activate, ssh, refresh) = (this.clone(), this.clone(), this.clone());
        let (name_activate, name_ssh) = (profile.to_string(), profile.to_string());
        menu.item(PopupMenuItem::new("Set as Active Profile").disabled(active).on_click(move |_, _, cx| {
            if let Some(explorer) = activate.upgrade() {
                let folder = explorer.read(cx).folder.clone();
                folder.update(cx, |folder, cx| folder.set_profile(&name_activate, cx));
            }
        }))
        .item(PopupMenuItem::new("Open SSH in Terminal").on_click(move |_, window, cx| {
            if let Some(explorer) = ssh.upgrade() {
                let folder = explorer.read(cx).folder.clone();
                actions::open_ssh_terminal(&folder, Some(&name_ssh), window, cx);
            }
        }))
        .separator()
        .item(PopupMenuItem::new("Refresh").on_click(move |_, _, cx| {
            let _ = refresh.update(cx, |explorer, cx| explorer.refresh(cx));
        }))
    }

    fn render_profile_row(&self, row: &Row, destination: &str, active: bool, open: bool, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let profile = row.profile.clone();
        let weak = cx.weak_entity();
        let menu_profile = row.profile.clone();
        h_flex()
            .id(SharedString::from(format!("sftp-remote-profile-{}", row.profile)))
            .test_support()
            .w_full()
            .h(px(24.))
            .pl(px(8.))
            .pr_2()
            .gap_1()
            .text_sm()
            .cursor_pointer()
            .hover(|style| style.bg(theme.list_hover))
            .child(div().w(px(14.)).flex_none().child(Icon::new(if open { Lucide::ChevronDown } else { Lucide::ChevronRight }).xsmall().text_color(theme.muted_foreground)))
            .child(Icon::new(Lucide::Server).xsmall().text_color(if active { theme.primary } else { theme.muted_foreground }))
            .child(div().flex_none().when(active, |el| el.font_weight(gpui_kit::FontWeight::SEMIBOLD)).child(SharedString::from(row.profile.clone())))
            .child(div().flex_1().min_w_0().truncate().text_xs().text_color(theme.muted_foreground).child(SharedString::from(destination.to_string())))
            .when(active, |el| {
                el.child(
                    div()
                        .id(SharedString::from(format!("sftp-remote-active-{}", row.profile)))
                        .test_support()
                        .flex_none()
                        .px_1()
                        .rounded(theme.radius)
                        .text_xs()
                        .text_color(theme.primary)
                        .border_1()
                        .border_color(theme.primary.opacity(0.5))
                        .child("active"),
                )
            })
            .on_click(cx.listener(move |this, _, _, cx| this.toggle_profile(&profile, cx)))
            .context_menu(move |menu, _, _| Self::profile_menu(&weak, &menu_profile, active, menu))
            .into_any_element()
    }

    fn render_note(&self, row: &Row, text: &str, error: bool, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        div()
            .id(SharedString::from(format!("sftp-remote-note-{}", row.profile)))
            .test_support()
            .w_full()
            .pl(px(8. + 12. * row.depth as f32 + 18.))
            .pr_2()
            .py_0p5()
            .text_xs()
            .text_color(if error { theme.danger } else { theme.muted_foreground })
            .child(SharedString::from(text.to_string()))
            .into_any_element()
    }

    fn render_row(&self, index: usize, row: &Row, cx: &mut Context<Self>) -> AnyElement {
        let entry = match &row.kind {
            RowKind::Profile { destination, active, open } => return self.render_profile_row(row, destination, *active, *open, cx),
            RowKind::Note { text, error } => return self.render_note(row, text, *error, cx),
            RowKind::Entry(entry) => entry,
        };
        let theme = cx.theme();
        let path = row.path.clone();
        let profile = row.profile.clone();
        let is_dir = entry.is_dir;
        let expanded = self.trees.get(&row.profile).is_some_and(|tree| tree.expanded.contains(&row.path));
        let selected = self.selected.as_ref().is_some_and(|(p, path)| *p == row.profile && *path == row.path);
        let local = self.local_path(&row.profile, &row.path, cx);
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
            .child(div().flex_1().min_w_0().truncate().child(SharedString::from(entry.name.clone())))
            .child(
                Button::new(SharedString::from(format!("sftp-remote-download-{index}")))
                    .ghost()
                    .xsmall()
                    .icon(Lucide::Download)
                    .tooltip(if is_dir { "Download Folder" } else { "Download" })
                    .on_click({
                        let (folder, local, profile) = (folder.clone(), local.clone(), profile.clone());
                        move |_, window, cx| {
                            cx.stop_propagation();
                            if let Some(local) = local.clone() {
                                actions::download_paths(&folder, vec![local], Some(&profile), window, cx);
                            }
                        }
                    }),
            )
            .on_click(cx.listener(move |this, _, window, cx| {
                this.selected = Some((profile.clone(), path.clone()));
                if is_dir {
                    this.toggle(&profile, path.clone(), cx);
                } else if let Some(local) = local.clone() {
                    actions::open_remote_file(&folder, local, Some(&profile), window, cx);
                }
            }))
            .context_menu(move |menu, _, cx| Self::menu(&weak, &menu_row, menu, cx))
            .into_any_element()
    }
}

/// Removes a file or folder on `profile`'s server, after asking.
fn delete(explorer: &WeakEntity<RemoteExplorer>, profile: String, relative: String, window: &mut Window, cx: &mut App) {
    let Some(entity) = explorer.upgrade() else { return };
    let folder = entity.read(cx).folder.clone();
    let several = folder.read(cx).has_several_profiles();
    let what = if several { format!("{relative} is removed from the server of the profile \"{profile}\". Your local copy stays.") } else { format!("{relative} is removed from the server. Your local copy stays.") };
    let answer = overlay::confirm(Confirm::new("Delete on the server?", what, "Delete").danger(), window, cx);
    let explorer = explorer.clone();
    window
        .spawn(cx, async move |cx| {
            if !answer.await {
                return;
            }
            if !actions::ensure_destination(&folder, Some(&profile), cx).await {
                return;
            }
            let Ok(task) = cx.update(|_, cx| {
                let folder = folder.read(cx);
                let (core, root, profile) = (folder.env.core.clone(), folder.root.clone(), Some(profile.clone()));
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
        let several = self.several(cx);
        let folder = self.folder.read(cx);
        let profile = folder.profile_name();
        let title = if several { format!("{} profiles", folder.profiles().len()) } else { folder.active_profile().map(|(_, p)| p.host).unwrap_or_default() };
        let header = h_flex()
            .w_full()
            .h(px(28.))
            .flex_none()
            .pl_3()
            .pr_1()
            .gap_0p5()
            .border_b_1()
            .border_color(theme.border)
            .child(div().min_w_0().truncate().text_xs().font_weight(gpui_kit::FontWeight::SEMIBOLD).child(SharedString::from(title)))
            .child(div().flex_1())
            // The switcher: the active profile, which upload on save and the commands use.
            .when_some(profile.clone(), |el, profile| {
                el.child(
                    Button::new("sftp-remote-profile")
                        .ghost()
                        .xsmall()
                        .label(profile)
                        .when(several, |button| button.icon(Lucide::ChevronDown))
                        .tooltip("Active profile: used by upload on save and the SFTP commands. Click to switch.")
                        .on_click(|_, window, cx| oncode_ui::execute("sftp.setProfile", serde_json::Value::Null, window, cx)),
                )
            })
            .child(Button::new("sftp-remote-ssh").ghost().xsmall().icon(Lucide::SquareTerminal).tooltip("Open SSH in Terminal").on_click({
                let folder = self.folder.clone();
                move |_, window, cx| actions::open_ssh_terminal(&folder, None, window, cx)
            }))
            .child(Button::new("sftp-remote-refresh").ghost().xsmall().icon(Lucide::RefreshCw).tooltip("Refresh").on_click(cx.listener(|this, _, _, cx| this.refresh(cx))));
        let message = |text: String, cx: &App| div().id("sftp-remote-message").test_support().px_3().py_3().text_sm().text_color(cx.theme().muted_foreground).child(SharedString::from(text)).into_any_element();
        let active_top = profile.as_ref().and_then(|name| self.trees.get(name)).and_then(|tree| tree.listings.get(""));
        let body = match (&folder.config, active_top) {
            (None, _) => message("This folder has no .oncode/sftp.json.".into(), cx),
            (Some(Err(problem)), _) => message(problem.clone(), cx),
            // With several profiles each one shows how its listing went under its own row.
            (Some(Ok(_)), None) if !several => message("Connecting…".into(), cx),
            (Some(Ok(_)), Some(Err(problem))) if !several => message(problem.clone(), cx),
            (Some(Ok(_)), Some(Ok(entries))) if !several && entries.is_empty() => message("The folder on the server is empty.".into(), cx),
            (Some(Ok(_)), _) => {
                let rows = self.rows(cx);
                // The empty space's menu: Open SSH in Terminal (the active profile).
                let folder_entity = self.folder.clone();
                v_flex()
                    .id("sftp-remote-rows")
                    .size_full()
                    .overflow_y_scroll()
                    .children(rows.iter().enumerate().map(|(index, row)| self.render_row(index, row, cx)))
                    .child(div().id("sftp-remote-blank").flex_1().min_h(px(40.)).context_menu(move |menu: PopupMenu, _, _| {
                        let folder = folder_entity.clone();
                        menu.item(PopupMenuItem::new("Open SSH in Terminal").on_click(move |_, window, cx| actions::open_ssh_terminal(&folder, None, window, cx)))
                    }))
                    .into_any_element()
            }
        };
        v_flex().id("sftp-remote-explorer").size_full().child(header).child(div().flex_1().min_h_0().child(body))
    }
}
