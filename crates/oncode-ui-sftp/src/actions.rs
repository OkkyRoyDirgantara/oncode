//! What the SFTP commands do: transfers, the destination question, diffs, Upload Changed Files and the
//! terminal. Backend work runs through `oncode_core::api::sftp` on the core's runtime.

use std::path::Path;

use gpui_kit::component::notification::NotificationType;
use gpui_kit::{App, AsyncWindowContext, Entity, Window};
use oncode_core::api::sftp::{self as sftp_api, TransferSummary, UploadOutcome};
use oncode_core::AppError;
use oncode_git::{ChangeKind, DiffSource};
use oncode_ui::editor::{open_file, OpenFile};
use oncode_ui::overlay::{self, Choice, Confirm, NoticeAction};
use oncode_ui::{repos, spawn_core, Workbench};

use crate::state::{LastResult, SftpFolder};

fn file_name(path: &str) -> String {
    Path::new(path).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| path.to_string())
}

/// The path of the active file tab, if any.
pub fn active_path(window: &Window, cx: &App) -> Option<String> {
    let workbench = Workbench::for_window(window, cx)?;
    oncode_ui::editor::active_file(workbench.read(cx), cx).map(|(_, buffer, _)| buffer.read(cx).path().to_string())
}

/// Whether files of this folder may go to the destination of `profile` (the active one when `None`); asks once
/// per destination. A folder from someone else could name a server of theirs in its `sftp.json`, so trusting the
/// folder is not enough.
pub async fn ensure_destination(folder: &Entity<SftpFolder>, profile: Option<&str>, cx: &mut AsyncWindowContext) -> bool {
    let Ok((core, root, profile)) = cx.update(|_, cx| context(folder, profile, cx)) else {
        return false;
    };
    let (destination, allowed) = match sftp_api::sftp_destination(&core, &root, profile.as_deref()) {
        Ok(found) => found,
        Err(error) => {
            let _ = cx.update(|window, cx| overlay::show_error(&error, window, cx));
            return false;
        }
    };
    if allowed {
        return true;
    }
    let Ok(answer) = cx.update(|window, cx| {
        overlay::confirm(
            Confirm::new("Allow uploads to this server?", format!("Upload files of this folder to {destination}?\n\nOnCode asks once for each destination: the folder's sftp.json decides where files go, and a folder from someone else could name a server of theirs."), "Allow"),
            window,
            cx,
        )
    }) else {
        return false;
    };
    if answer.await {
        sftp_api::sftp_allow_destination(&core, &root, &destination);
        true
    } else {
        false
    }
}

/// The core, the folder, and the profile to use: `profile` (a Remote Explorer row's), or the active one.
fn context(folder: &Entity<SftpFolder>, profile: Option<&str>, cx: &App) -> (oncode_core::Shared, String, Option<String>) {
    let folder = folder.read(cx);
    (folder.env.core.clone(), folder.root.clone(), profile.map(String::from).or_else(|| folder.profile.clone()))
}

/// Uploads one file. `on_save` is the automatic upload after a save: ignored files are passed over quietly.
pub fn upload_file(folder: &Entity<SftpFolder>, path: String, on_save: bool, window: &mut Window, cx: &mut App) {
    let folder = folder.clone();
    window
        .spawn(cx, async move |cx| {
            if !ensure_destination(&folder, None, cx).await {
                return;
            }
            upload_with_check(&folder, path, false, on_save, cx).await;
        })
        .detach();
}

async fn upload_with_check(folder: &Entity<SftpFolder>, path: String, overwrite: bool, on_save: bool, cx: &mut AsyncWindowContext) {
    let name = file_name(&path);
    let Ok(task) = cx.update(|_, cx| {
        folder.update(cx, |folder, cx| folder.set_last(Some(LastResult::Running(name.clone())), cx));
        let (core, root, profile) = context(folder, None, cx);
        let path = path.clone();
        spawn_core(cx, async move { sftp_api::sftp_upload_file(&core, root, profile, path, overwrite).await })
    }) else {
        return;
    };
    let result = task.await;
    let folder_entity = folder.clone();
    let _ = cx.update(|window, cx| match result {
        Ok(UploadOutcome::Uploaded(_)) => folder.update(cx, |folder, cx| folder.set_last(Some(LastResult::Done(name.clone())), cx)),
        Ok(UploadOutcome::Skipped) => {
            folder.update(cx, |folder, cx| folder.set_last(None, cx));
            if !on_save {
                overlay::toast_info(format!("{name} is not uploaded: it is ignored by sftp.json or .gitignore, or outside the mapped folder."), window, cx);
            }
        }
        Ok(UploadOutcome::RemoteChanged { .. }) => {
            folder.update(cx, |folder, cx| folder.set_last(None, cx));
            ask_about_changed_file(&folder_entity, path.clone(), on_save, window, cx);
        }
        Err(error) => {
            folder.update(cx, |folder, cx| folder.set_last(Some(LastResult::Failed(name.clone())), cx));
            show_failure(&folder_entity, path.clone(), on_save, &error, window, cx);
        }
    });
}

/// The file on the server changed since the last transfer: overwrite it, compare first, or leave it.
fn ask_about_changed_file(folder: &Entity<SftpFolder>, path: String, on_save: bool, window: &mut Window, cx: &mut App) {
    let name = file_name(&path);
    let choice = overlay::choose(
        "The file changed on the server",
        format!("{name} on the server is not what the last transfer left there: someone else may have changed it. Overwrite it with your version?"),
        vec![Choice::new("cancel", "Cancel"), Choice::new("compare", "Compare"), Choice::new("overwrite", "Overwrite").danger()],
        window,
        cx,
    );
    let folder = folder.clone();
    window
        .spawn(cx, async move |cx| match choice.await {
            Some("overwrite") => upload_with_check(&folder, path, true, on_save, cx).await,
            Some("compare") => {
                let _ = cx.update(|window, cx| diff_with_remote(&folder, path, None, window, cx));
            }
            _ => {}
        })
        .detach();
}

fn show_failure(folder: &Entity<SftpFolder>, path: String, on_save: bool, error: &AppError, window: &mut Window, cx: &mut App) {
    let name = file_name(&path);
    let folder = folder.clone();
    let mut message = error.message.clone();
    if let Some(detail) = error.detail.as_deref().filter(|d| !d.trim().is_empty() && !error.message.contains(d.trim())) {
        message = format!("{message}\n{}", detail.trim());
    }
    overlay::notify(
        NotificationType::Error,
        "sftp-upload-failed",
        format!("{name} was not uploaded"),
        message,
        vec![
            NoticeAction::new("sftp-show-output", "Show Output", |window, cx| {
                oncode_ui::execute("sftp.showOutput", serde_json::Value::Null, window, cx);
            }),
            NoticeAction::new("sftp-retry", "Retry", move |window, cx| upload_file(&folder, path.clone(), on_save, window, cx)).primary(),
        ],
        window,
        cx,
    );
}

/// A summary of a transfer of several files, as a toast.
fn report(action: &str, summary: &TransferSummary, window: &mut Window, cx: &mut App) {
    let mut parts = vec![format!("{action} {} file{}", summary.done, if summary.done == 1 { "" } else { "s" })];
    if summary.skipped > 0 {
        parts.push(format!("skipped {}", summary.skipped));
    }
    if summary.cancelled {
        parts.push("cancelled".into());
    }
    let text = parts.join(", ");
    if summary.failed.is_empty() {
        overlay::toast_success(format!("{text}."), window, cx);
    } else {
        let first = &summary.failed[0];
        overlay::toast_error(format!("{text}. {} failed, e.g. {}: {}", summary.failed.len(), first.0, first.1), window, cx);
    }
}

fn new_operation(folder: &Entity<SftpFolder>, cx: &mut App) -> String {
    let id = format!("sftp-{}", folder.read(cx).env.core.next_id());
    folder.update(cx, |folder, _| folder.operation = Some(id.clone()));
    id
}

/// Uploads files and folders (absolute paths); files that changed on the server are offered for
/// overwriting afterwards, all at once.
pub fn upload_paths(folder: &Entity<SftpFolder>, paths: Vec<String>, window: &mut Window, cx: &mut App) {
    let folder = folder.clone();
    window
        .spawn(cx, async move |cx| {
            if !ensure_destination(&folder, None, cx).await {
                return;
            }
            let Ok(task) = cx.update(|_, cx| {
                let operation = new_operation(&folder, cx);
                let (core, root, profile) = context(&folder, None, cx);
                spawn_core(cx, async move { sftp_api::sftp_upload_paths(&core, root, profile, paths, false, Some(operation)).await })
            }) else {
                return;
            };
            let result = task.await;
            finish_upload(&folder, result, cx).await;
        })
        .detach();
}

async fn finish_upload(folder: &Entity<SftpFolder>, result: Result<TransferSummary, AppError>, cx: &mut AsyncWindowContext) {
    let summary = match result {
        Ok(summary) => summary,
        Err(error) => {
            let _ = cx.update(|window, cx| overlay::show_error(&error, window, cx));
            return;
        }
    };
    let _ = cx.update(|window, cx| report("Uploaded", &summary, window, cx));
    if summary.remote_changed.is_empty() {
        return;
    }
    let count = summary.remote_changed.len();
    let list = summary.remote_changed.iter().take(8).cloned().collect::<Vec<_>>().join("\n");
    let Ok(answer) = cx.update(|window, cx| {
        overlay::confirm(Confirm::new("Files changed on the server", format!("{count} file{} changed on the server since the last transfer and {} not uploaded:\n\n{list}\n\nOverwrite {}?", if count == 1 { "" } else { "s" }, if count == 1 { "was" } else { "were" }, if count == 1 { "it" } else { "them" }), "Overwrite").danger(), window, cx)
    }) else {
        return;
    };
    if !answer.await {
        return;
    }
    let Ok(task) = cx.update(|_, cx| {
        let (core, root, profile) = context(folder, None, cx);
        let base = folder.read(cx).active_profile().map(|(_, p)| p.local_prefix()).unwrap_or_default();
        let paths: Vec<String> = summary.remote_changed.iter().map(|relative| if base.is_empty() { Path::new(&root).join(relative) } else { Path::new(&root).join(&base).join(relative) }.to_string_lossy().into_owned()).collect();
        spawn_core(cx, async move { sftp_api::sftp_upload_paths(&core, root, profile, paths, true, None).await })
    }) else {
        return;
    };
    let result = task.await;
    let _ = cx.update(|window, cx| match result {
        Ok(summary) => report("Uploaded", &summary, window, cx),
        Err(error) => overlay::show_error(&error, window, cx),
    });
}

/// Downloads files and folders (absolute local paths).
pub fn download_paths(folder: &Entity<SftpFolder>, paths: Vec<String>, profile: Option<&str>, window: &mut Window, cx: &mut App) {
    let operation = new_operation(folder, cx);
    let (core, root, profile) = context(folder, profile, cx);
    let task = spawn_core(cx, async move { sftp_api::sftp_download_paths(&core, root, profile, paths, Some(operation)).await });
    window
        .spawn(cx, async move |cx| {
            let result = task.await;
            let _ = cx.update(|window, cx| match result {
                Ok(summary) => report("Downloaded", &summary, window, cx),
                Err(error) => overlay::show_error(&error, window, cx),
            });
        })
        .detach();
}

/// Opens a diff of the server's copy (left) and the local file (right).
pub fn diff_with_remote(folder: &Entity<SftpFolder>, path: String, profile: Option<&str>, window: &mut Window, cx: &mut App) {
    let (core, root, profile) = context(folder, profile, cx);
    let label = profile.clone().or_else(|| folder.read(cx).profile_name()).unwrap_or_else(|| "server".into());
    let request_root = root.clone();
    let local = path.clone();
    let task = spawn_core(cx, async move { sftp_api::sftp_remote_copy(&core, root, profile, path).await });
    window
        .spawn(cx, async move |cx| {
            let result = task.await;
            let _ = cx.update(|window, cx| match result {
                Ok(copy) => {
                    let relative = Path::new(&local).strip_prefix(&request_root).map(|p| p.to_string_lossy().replace('\\', "/")).unwrap_or_else(|_| file_name(&local));
                    let request = oncode_ui_diff::DiffRequest {
                        root: request_root.clone(),
                        path: relative,
                        orig_path: None,
                        source: DiffSource::Files { left: copy, right: local.clone(), left_label: format!("Server ({label})"), right_label: "Local".into() },
                        preview: true,
                    };
                    if let Some(workbench) = Workbench::for_window(window, cx) {
                        workbench.update(cx, |workbench, cx| oncode_ui_diff::open_diff(workbench, request, window, cx));
                    }
                }
                Err(error) => overlay::show_error(&error, window, cx),
            });
        })
        .detach();
}

/// Upload Changed Files: what Git reports as changed (modified, added, renamed, untracked). Files deleted
/// locally are removed from the server only when the user says so.
pub fn upload_changed_files(folder: &Entity<SftpFolder>, window: &mut Window, cx: &mut App) {
    let root = folder.read(cx).root.clone();
    let repos = repos(cx);
    let repos = repos.read(cx);
    let Some(snapshot) = repos.snapshot(&root).or_else(|| repos.roots().iter().filter(|r| Path::new(&root).starts_with(r.as_str())).max_by_key(|r| r.len()).and_then(|r| repos.snapshot(r))) else {
        overlay::toast_info("This folder is not a Git repository, so there are no changed files to upload.", window, cx);
        return;
    };
    let repo_root = snapshot.root.clone();
    let mut changed: Vec<String> = Vec::new();
    let mut deleted: Vec<String> = Vec::new();
    for change in snapshot.staged.iter().chain(snapshot.unstaged.iter()) {
        let target = if change.kind == ChangeKind::Deleted { &mut deleted } else { &mut changed };
        target.push(Path::new(&repo_root).join(&change.path).to_string_lossy().into_owned());
    }
    changed.extend(snapshot.untracked.iter().map(|p| Path::new(&repo_root).join(p).to_string_lossy().into_owned()));
    changed.sort();
    changed.dedup();
    deleted.retain(|d| !changed.contains(d));
    deleted.sort();
    deleted.dedup();
    if changed.is_empty() && deleted.is_empty() {
        overlay::toast_info("There are no changed files to upload.", window, cx);
        return;
    }
    let profile = folder.read(cx).profile_name().unwrap_or_default();
    let shown = |paths: &[String]| paths.iter().take(8).map(|p| Path::new(p).strip_prefix(&repo_root).map_or(p.clone(), |r| r.to_string_lossy().into_owned())).collect::<Vec<_>>().join("\n");
    let mut message = format!("Upload {} changed file{} to {profile}?\n\n{}", changed.len(), if changed.len() == 1 { "" } else { "s" }, shown(&changed));
    if changed.len() > 8 {
        message.push_str(&format!("\n… and {} more", changed.len() - 8));
    }
    let mut choices = vec![Choice::new("cancel", "Cancel")];
    if !deleted.is_empty() {
        message.push_str(&format!("\n\n{} file{} deleted locally:\n{}", deleted.len(), if deleted.len() == 1 { " was" } else { "s were" }, shown(&deleted)));
        choices.push(Choice::new("delete", "Upload and Delete on Server").danger());
    }
    choices.push(Choice::new("upload", "Upload").primary());
    let answer = overlay::choose("Upload Changed Files", message, choices, window, cx);
    let folder = folder.clone();
    window
        .spawn(cx, async move |cx| {
            let delete = match answer.await {
                Some("upload") => false,
                Some("delete") => true,
                _ => return,
            };
            if !ensure_destination(&folder, None, cx).await {
                return;
            }
            if delete {
                for path in &deleted {
                    let Ok(task) = cx.update(|_, cx| {
                        let (core, root, profile) = context(&folder, None, cx);
                        let relative = folder.read(cx).active_profile().and_then(|(_, p)| sftp_api::relative_in_mapping(&root, &p, path));
                        spawn_core(cx, async move {
                            match relative {
                                Some(relative) if !relative.is_empty() => sftp_api::sftp_delete_remote(&core, root, profile, relative).await,
                                _ => Ok(()),
                            }
                        })
                    }) else {
                        return;
                    };
                    if let Err(error) = task.await {
                        if error.code != "notFound" {
                            let _ = cx.update(|window, cx| overlay::show_error(&error, window, cx));
                        }
                    }
                }
            }
            if changed.is_empty() {
                return;
            }
            let Ok(task) = cx.update(|_, cx| {
                let operation = new_operation(&folder, cx);
                let (core, root, profile) = context(&folder, None, cx);
                spawn_core(cx, async move { sftp_api::sftp_upload_paths(&core, root, profile, changed, false, Some(operation)).await })
            }) else {
                return;
            };
            let result = task.await;
            finish_upload(&folder, result, cx).await;
        })
        .detach();
}

/// Open SSH in Terminal: the user's own ssh, in the mapped folder on the server.
pub fn open_ssh_terminal(folder: &Entity<SftpFolder>, profile: Option<&str>, window: &mut Window, cx: &mut App) {
    let (core, root, profile) = context(folder, profile, cx);
    match sftp_api::sftp_terminal_command(&core, &root, profile.as_deref()) {
        Ok((program, args, title)) => oncode_ui::execute("terminal.runProgram", serde_json::json!({ "title": title, "program": program, "args": args }), window, cx),
        Err(error) => overlay::show_error(&error, window, cx),
    }
}

/// SFTP: Test Connection.
pub fn test_connection(folder: &Entity<SftpFolder>, window: &mut Window, cx: &mut App) {
    let (core, root, profile) = context(folder, None, cx);
    let (destination, configured) = folder.read(cx).active_profile().map(|(_, p)| (p.destination(), p.remote_path)).unwrap_or_default();
    let task = spawn_core(cx, async move { sftp_api::sftp_test_connection(&core, root, profile).await });
    window
        .spawn(cx, async move |cx| {
            let result = task.await;
            let _ = cx.update(|window, cx| match result {
                // The folder as the server spells it, when that differs (e.g. `~` resolved).
                Ok(remote) if remote.trim_end_matches('/') != configured.trim_end_matches('/') => overlay::toast_success(format!("Connected to {destination} (folder {remote})."), window, cx),
                Ok(_) => overlay::toast_success(format!("Connected to {destination}."), window, cx),
                Err(error) => overlay::show_error(&error, window, cx),
            });
        })
        .detach();
}

/// SFTP: Configure: writes the template if needed and opens it.
pub fn configure(folder: &Entity<SftpFolder>, window: &mut Window, cx: &mut App) {
    let (core, root, _) = context(folder, None, cx);
    match sftp_api::sftp_configure(&core, &root) {
        Ok(path) => {
            folder.update(cx, |folder, cx| folder.reload(cx));
            if let Some(workbench) = Workbench::for_window(window, cx) {
                workbench.update(cx, |workbench, cx| open_file(workbench, OpenFile::new(&path), window, cx));
            }
        }
        Err(error) => overlay::show_error(&error, window, cx),
    }
}

/// Opens a file from the server: downloaded to its place in the mapped folder, then opened.
pub fn open_remote_file(folder: &Entity<SftpFolder>, local: String, profile: Option<&str>, window: &mut Window, cx: &mut App) {
    let (core, root, profile) = context(folder, profile, cx);
    let path = local.clone();
    let task = spawn_core(cx, async move { sftp_api::sftp_download_paths(&core, root, profile, vec![path], None).await });
    window
        .spawn(cx, async move |cx| {
            let result = task.await;
            let _ = cx.update(|window, cx| match result {
                Ok(summary) if summary.failed.is_empty() => {
                    if let Some(workbench) = Workbench::for_window(window, cx) {
                        workbench.update(cx, |workbench, cx| open_file(workbench, OpenFile::new(&local), window, cx));
                    }
                }
                Ok(summary) => report("Downloaded", &summary, window, cx),
                Err(error) => overlay::show_error(&error, window, cx),
            });
        })
        .detach();
}
