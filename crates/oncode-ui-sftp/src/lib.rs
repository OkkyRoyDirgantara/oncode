//! SFTP sync and deploy: a trusted folder mapped to a folder on a server through `.oncode/sftp.json`, in the
//! style of VS Code's SFTP extension. There is no menu in the title bar: "SFTP: Configure" in the command
//! palette starts it, and once the folder has a configuration the commands appear in the Explorer, the
//! editor, Source Control, the Remote Explorer, the status bar and the SFTP Output panel.

pub mod actions;
pub mod remote_explorer;
pub mod state;
pub mod sync_tab;
pub mod views;

use gpui_kit::{App, AppContext as _, Context, Entity, Window};
use oncode_sftp::Direction;
use oncode_ui::commands::Command;
use oncode_ui::overlay;
use oncode_ui::quick_pick::{quick_pick, PickItem, QuickPickOptions};
use oncode_ui::{Lucide, PanelView, SidebarView, StatusAlign, StatusItem, Workbench};
use serde_json::Value;

use crate::remote_explorer::{RemoteExplorer, SIDEBAR_ID};
use crate::state::{FolderEvent, SftpFolder};

/// Id of the SFTP Output panel.
pub const OUTPUT_PANEL_ID: &str = "sftpOutput";

/// Registers this feature. Called once from `app/src/main.rs` after `oncode_ui::init`.
pub fn init(cx: &mut App) {
    oncode_ui::register_tab_kind(cx, sync_tab::TAB_KIND, sync_tab::SyncKind);
    oncode_ui::register_feature(cx, setup);
}

/// The SFTP state of a window (trusted folders only).
pub fn sftp_folder(workbench: &Workbench) -> Option<Entity<SftpFolder>> {
    workbench.extension::<Entity<SftpFolder>>()
}

/// The Remote Explorer of a window, once its view was built.
pub fn remote_explorer(workbench: &Workbench) -> Option<Entity<RemoteExplorer>> {
    workbench.extension::<Entity<RemoteExplorer>>()
}

fn setup(workbench: &mut Workbench, window: &mut Window, cx: &mut Context<Workbench>) {
    let env = workbench.env().clone();
    let (Some(root), true) = (env.root_string(), env.trusted) else { return };
    let folder = state::folder_entity(env, root, window, cx);
    workbench.set_extension(folder.clone());
    workbench.register_command(
        Command::new("sftp.configure", "SFTP: Configure", {
            let folder = folder.clone();
            move |_: &Value, window: &mut Window, cx: &mut App| actions::configure(&folder, window, cx)
        })
        .category("SFTP"),
    );
    if folder.read(cx).has_config() {
        register_configured(workbench, &folder, window, cx);
    }
    // A configuration written later (SFTP: Configure, or by hand) brings the commands and views.
    let weak = cx.weak_entity();
    cx.subscribe_in(&folder, window, move |_, folder, event: &FolderEvent, window, cx| match event {
        FolderEvent::ConfigChanged => {
            if !folder.read(cx).registered && folder.read(cx).has_config() {
                let (folder, weak) = (folder.clone(), weak.clone());
                window.defer(cx, move |window, cx| {
                    let _ = weak.update(cx, |workbench, cx| register_configured(workbench, &folder, window, cx));
                });
            }
        }
        FolderEvent::Saved(path) => upload_on_save(folder, path.clone(), window, cx),
        FolderEvent::RemoteChanged | FolderEvent::ProfileChanged => {}
    })
    .detach();
}

/// Upload on save: the profile asks for it, and the file is inside the mapped folder.
fn upload_on_save(folder: &Entity<SftpFolder>, path: String, window: &mut Window, cx: &mut App) {
    let Some((_, profile)) = folder.read(cx).active_profile() else { return };
    if !profile.upload_on_save {
        return;
    }
    let root = folder.read(cx).root.clone();
    if oncode_core::api::sftp::relative_in_mapping(&root, &profile, &path).is_none_or(|r| r.is_empty()) {
        return;
    }
    actions::upload_file(folder, path, true, window, cx);
}

/// The commands, views, status item and panel of a configured folder.
fn register_configured(workbench: &mut Workbench, folder: &Entity<SftpFolder>, window: &mut Window, cx: &mut Context<Workbench>) {
    folder.update(cx, |folder, _| folder.registered = true);
    let valid = {
        let folder = folder.downgrade();
        move |_: &Window, cx: &App| folder.upgrade().is_some_and(|f| f.read(cx).valid_config().is_some())
    };
    type Run = fn(&Entity<SftpFolder>, &Value, &mut Window, &mut App);
    let command = |id: &'static str, title: &'static str, run: Run| {
        let folder = folder.clone();
        Command::new(id, title, move |args: &Value, window: &mut Window, cx: &mut App| run(&folder, args, window, cx)).category("SFTP").when(valid.clone())
    };
    // The first argument, if given: an absolute path (from the Explorer); otherwise the active file.
    fn path_arg(args: &Value, window: &Window, cx: &App) -> Option<String> {
        args.get(0).and_then(Value::as_str).map(String::from).or_else(|| actions::active_path(window, cx))
    }
    fn mapped_root(folder: &Entity<SftpFolder>, cx: &App) -> Option<String> {
        let folder = folder.read(cx);
        let (_, profile) = folder.active_profile()?;
        let prefix = profile.local_prefix();
        Some(if prefix.is_empty() { folder.root.clone() } else { std::path::Path::new(&folder.root).join(prefix).to_string_lossy().into_owned() })
    }
    let commands = [
        command("sftp.testConnection", "SFTP: Test Connection", |folder, _, window, cx| actions::test_connection(folder, window, cx)),
        command("sftp.setProfile", "SFTP: Set Profile…", |folder, _, window, cx| set_profile(folder, window, cx)),
        command("sftp.upload", "SFTP: Upload File", |folder, args, window, cx| match path_arg(args, window, cx) {
            Some(path) => actions::upload_file(folder, path, false, window, cx),
            None => overlay::toast_info("Open a file first.", window, cx),
        }),
        command("sftp.download", "SFTP: Download File", |folder, args, window, cx| match path_arg(args, window, cx) {
            Some(path) => actions::download_paths(folder, vec![path], None, window, cx),
            None => overlay::toast_info("Open a file first.", window, cx),
        }),
        command("sftp.uploadFolder", "SFTP: Upload Folder", |folder, args, window, cx| {
            if let Some(path) = args.get(0).and_then(Value::as_str).map(String::from).or_else(|| mapped_root(folder, cx)) {
                actions::upload_paths(folder, vec![path], window, cx);
            }
        }),
        command("sftp.downloadFolder", "SFTP: Download Folder", |folder, args, window, cx| {
            if let Some(path) = args.get(0).and_then(Value::as_str).map(String::from).or_else(|| mapped_root(folder, cx)) {
                actions::download_paths(folder, vec![path], None, window, cx);
            }
        }),
        command("sftp.uploadChangedFiles", "SFTP: Upload Changed Files", |folder, _, window, cx| actions::upload_changed_files(folder, window, cx)).key("Ctrl+Alt+U"),
        command("sftp.syncLocalToRemote", "SFTP: Sync Local → Remote", |folder, args, window, cx| sync_tab::open_sync(folder, Direction::LocalToRemote, args.get(0).and_then(Value::as_str).map(String::from), window, cx)),
        command("sftp.syncRemoteToLocal", "SFTP: Sync Remote → Local", |folder, args, window, cx| sync_tab::open_sync(folder, Direction::RemoteToLocal, args.get(0).and_then(Value::as_str).map(String::from), window, cx)),
        command("sftp.diffWithRemote", "SFTP: Diff with Remote", |folder, args, window, cx| match path_arg(args, window, cx) {
            Some(path) => actions::diff_with_remote(folder, path, None, window, cx),
            None => overlay::toast_info("Open a file first.", window, cx),
        }),
        command("sftp.revealInRemoteExplorer", "SFTP: Reveal in Remote Explorer", |folder, args, window, cx| {
            if let Some(path) = path_arg(args, window, cx) {
                reveal_in_remote_explorer(folder, path, window, cx);
            }
        }),
        command("sftp.openSshInTerminal", "SFTP: Open SSH in Terminal", |folder, _, window, cx| actions::open_ssh_terminal(folder, None, window, cx)),
        command("sftp.cancelTransfers", "SFTP: Cancel All Transfers", |folder, _, _, cx| {
            let folder = folder.read(cx);
            if let Some(operation) = &folder.operation {
                folder.env.core.cancel_operation(operation);
            }
        }),
        command("sftp.forgetPassword", "SFTP: Forget Saved Password", |folder, _, window, cx| {
            let folder = folder.read(cx);
            let (core, root, profile) = (folder.env.core.clone(), folder.root.clone(), folder.profile.clone());
            let task = oncode_ui::spawn_core(cx, async move { oncode_core::api::sftp::sftp_forget_password(&core, root, profile).await });
            window
                .spawn(cx, async move |cx| {
                    let result = task.await;
                    let _ = cx.update(|window, cx| match result {
                        Ok(()) => overlay::toast_info("The saved password was removed from the keychain.", window, cx),
                        Err(error) => overlay::show_error(&error, window, cx),
                    });
                })
                .detach();
        }),
        command("sftp.showOutput", "SFTP: Show Output", |folder, _, window, cx| {
            let _ = folder;
            if let Some(workbench) = Workbench::for_window(window, cx) {
                workbench.update(cx, |workbench, cx| workbench.show_panel(OUTPUT_PANEL_ID, cx));
            }
        }),
    ];
    for command in commands {
        workbench.register_command(command);
    }
    workbench.register_panel(PanelView::new(OUTPUT_PANEL_ID, "SFTP Output", 40, {
        let folder = folder.clone();
        move |_, _, cx| {
            let folder = folder.clone();
            cx.new(|cx| views::SftpOutput::new(folder, cx)).into()
        }
    }));
    workbench.register_status(
        StatusItem::new("sftp.status", StatusAlign::Left, 40, {
            let folder = folder.clone();
            move |_, _, cx| {
                let folder = folder.clone();
                cx.new(|cx| views::SftpStatus::new(folder, cx)).into()
            }
        }),
        window,
        cx,
    );
    // Last in the activity bar, after the Outline (60).
    let weak = cx.weak_entity();
    workbench.register_sidebar(SidebarView::new(SIDEBAR_ID, "SFTP", Lucide::Server, 70, {
        let folder = folder.clone();
        move |_, window, cx| {
            let folder = folder.clone();
            let explorer = cx.new(|cx| RemoteExplorer::new(folder, cx));
            let (weak, stored) = (weak.clone(), explorer.clone());
            window.defer(cx, move |_, cx| {
                let _ = weak.update(cx, |workbench, _| workbench.set_extension(stored));
            });
            explorer.into()
        }
    }));
    cx.notify();
}

/// SFTP: Set Profile: the switcher (the status bar item and the Remote Explorer's header open it too). The active
/// profile is marked; the choice is remembered for the folder.
pub fn set_profile(folder: &Entity<SftpFolder>, window: &mut Window, cx: &mut App) {
    let Some(config) = folder.read(cx).valid_config().cloned() else { return };
    let current = folder.read(cx).profile_name();
    let items = config
        .profiles
        .iter()
        .map(|(name, profile)| {
            let label = if current.as_deref() == Some(name.as_str()) { format!("{name}  ✓ active") } else { name.clone() };
            PickItem::new(label, name.clone()).description(profile.destination())
        })
        .collect();
    let mut options = QuickPickOptions::new("Switch SFTP profile", items);
    options.selected = current;
    let folder = folder.clone();
    quick_pick(
        options,
        move |item, _, cx| {
            if let Some(item) = item {
                folder.update(cx, |folder, cx| folder.set_profile(&item.value, cx));
            }
        },
        window,
        cx,
    );
}

/// Shows the Remote Explorer at the server path of a local file.
fn reveal_in_remote_explorer(folder: &Entity<SftpFolder>, path: String, window: &mut Window, cx: &mut App) {
    let Some((_, profile)) = folder.read(cx).active_profile() else { return };
    let root = folder.read(cx).root.clone();
    let Some(relative) = oncode_core::api::sftp::relative_in_mapping(&root, &profile, &path).filter(|r| !r.is_empty()) else {
        overlay::toast_info("This file is outside the mapped folder.", window, cx);
        return;
    };
    let Some(workbench) = Workbench::for_window(window, cx) else { return };
    match remote_explorer(workbench.read(cx)) {
        Some(explorer) => explorer.update(cx, |explorer, cx| explorer.reveal(&relative, cx)),
        // The view is built when the sidebar first shows it; it reveals the path then.
        None => folder.update(cx, |folder, _| folder.pending_reveal = Some(relative)),
    }
    workbench.update(cx, |workbench, cx| workbench.show_sidebar(SIDEBAR_ID, cx));
}
