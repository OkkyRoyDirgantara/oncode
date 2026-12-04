//! SFTP in a real window against a private sshd (skipped where sshd is not installed): configure, upload
//! on save with the destination question, a file changed on the server, sync with a preview, the Remote
//! Explorer, Upload Changed Files, and Open SSH in Terminal.

use std::path::{Path, PathBuf};

use gpui_kit::test::TestWindowExt as _;
use gpui_kit::TestAppContext;
use oncode_sftp::testing::TestSshd;
use oncode_ui::editor::{active_file, open_file, OpenFile};
use oncode_ui::testing::{git, TestApp, TestWindow};

fn setup(app: &TestApp, cx: &mut TestAppContext, sshd: &TestSshd) {
    cx.update(oncode_ui_sftp::init);
    let mut settings = app.core.user_settings();
    settings.sftp.ssh_path = Some(sshd.ssh_program().to_string_lossy().into_owned());
    app.core.set_user_settings(settings).unwrap();
}

fn write_config(project: &Path, remote: &Path, upload_on_save: bool) {
    std::fs::create_dir_all(project.join(".oncode")).unwrap();
    let config = format!(r#"{{"profiles":{{"test":{{"host":"{}","remotePath":"{}","uploadOnSave":{upload_on_save}}}}},"ignore":[".git",".oncode"],"useGitignore":false}}"#, TestSshd::HOST, remote.display());
    std::fs::write(project.join(".oncode/sftp.json"), config).unwrap();
}

fn remote_dir(sshd: &TestSshd) -> PathBuf {
    let remote = sshd.remote_root.join("www");
    std::fs::create_dir_all(&remote).unwrap();
    remote
}

fn find(window: &TestWindow, cx: &mut TestAppContext, id: &str) -> bool {
    let id = id.to_string();
    window.update(cx, |window, cx| {
        window.render_frame(cx);
        window.try_find(gpui_kit::SharedString::from(id)).is_some()
    })
}

async fn click_when_ready(window: &TestWindow, cx: &mut TestAppContext, id: &str) {
    for _ in 0..500 {
        if find(window, cx, id) {
            let id = id.to_string();
            window.update(cx, |window, cx| window.click(gpui_kit::SharedString::from(id), cx));
            cx.run_until_parked();
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
        cx.run_until_parked();
    }
    panic!("{id} did not appear");
}

/// Waits for a confirmation dialog and presses Enter (its main button).
async fn confirm_dialog(window: &TestWindow, cx: &mut TestAppContext) {
    for _ in 0..500 {
        let open = window.update(cx, |window, cx| {
            use gpui_kit::component::WindowExt as _;
            window.render_frame(cx);
            window.has_active_dialog(cx)
        });
        if open {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
        cx.run_until_parked();
    }
    window.update(cx, |window, cx| {
        window.render_frame(cx);
        window.press("enter", cx);
    });
    cx.run_until_parked();
}

async fn wait_for_file(window: &TestWindow, cx: &mut TestAppContext, path: &Path, content: &str) {
    let (path, content) = (path.to_path_buf(), content.to_string());
    window.wait_until(cx, "file on the server", move |_, _| std::fs::read_to_string(&path).ok().as_deref() == Some(content.as_str())).await;
}

/// Types into the active editor (focused first: a closed dialog leaves the focus elsewhere).
fn type_in_editor(window: &TestWindow, cx: &mut TestAppContext, text: &str) {
    let workbench = window.workbench(cx);
    let state = cx.update(|cx| active_file(workbench.read(cx), cx).unwrap().2);
    window.update(cx, |window, cx| {
        state.update(cx, |state, cx| state.focus(window, cx));
        window.render_frame(cx);
        window.input(text, cx);
    });
    cx.run_until_parked();
}

async fn open_and_type(window: &TestWindow, cx: &mut TestAppContext, path: &Path, text: &str) {
    let workbench = window.workbench(cx);
    let path_text = path.to_string_lossy().into_owned();
    window.update(cx, |window, cx| workbench.update(cx, |w, cx| open_file(w, OpenFile::new(&path_text), window, cx)));
    window.wait_until(cx, "file loaded", |_, cx| active_file(workbench.read(cx), cx).is_some_and(|(_, buffer, _)| buffer.read(cx).is_ready())).await;
    window.update(cx, |window, cx| {
        window.render_frame(cx);
        window.input(text, cx);
    });
    cx.run_until_parked();
}

#[gpui_kit::test]
async fn configure_registers_the_commands_and_saving_uploads_after_the_destination_is_allowed(cx: &mut TestAppContext) {
    let Some(sshd) = TestSshd::start() else { return };
    let app = TestApp::new(cx);
    setup(&app, cx, &sshd);
    let remote = remote_dir(&sshd);
    let project = app.git_project(&[("index.php", "<?php\n")]);
    let window = app.open(Some(&project), cx).await;
    let has = |cx: &mut TestAppContext, id: &str| window.update(cx, |window, cx| oncode_ui::commands::get(id, window, cx).is_some());

    // Without sftp.json only "SFTP: Configure" exists.
    assert!(has(cx, "sftp.configure"));
    assert!(!has(cx, "sftp.upload"));
    assert!(window.run_command(cx, "sftp.configure"));
    cx.run_until_parked();
    assert!(project.join(".oncode/sftp.json").exists(), "the template is written");
    for _ in 0..300 {
        if has(cx, "sftp.upload") {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
        cx.run_until_parked();
    }
    assert!(has(cx, "sftp.upload") && has(cx, "sftp.uploadChangedFiles"), "the commands appear with the configuration");

    // Point the configuration at the test server, with upload on save.
    write_config(&project, &remote, true);
    let workbench = window.workbench(cx);
    let folder = cx.update(|cx| oncode_ui_sftp::sftp_folder(workbench.read(cx)).unwrap());
    cx.update(|cx| folder.update(cx, |folder, cx| folder.reload(cx)));

    // The first save asks whether files may go there; Allow uploads it.
    open_and_type(&window, cx, &project.join("index.php"), "echo 1;\n").await;
    assert!(window.run_command(cx, "file.save"));
    confirm_dialog(&window, cx).await;
    wait_for_file(&window, cx, &remote.join("index.php"), "echo 1;\n<?php\n").await;

    // The next save does not ask again.
    type_in_editor(&window, cx, "x");
    assert!(window.run_command(cx, "file.save"));
    wait_for_file(&window, cx, &remote.join("index.php"), "echo 1;\nx<?php\n").await;

    // Someone changed the file on the server: saving asks before overwriting it.
    std::fs::write(remote.join("index.php"), "changed on the server").unwrap();
    type_in_editor(&window, cx, "y");
    assert!(window.run_command(cx, "file.save"));
    click_when_ready(&window, cx, "choice-overwrite").await;
    wait_for_file(&window, cx, &remote.join("index.php"), "echo 1;\nxy<?php\n").await;
}

#[gpui_kit::test]
async fn sync_preview_remote_explorer_changed_files_and_the_ssh_terminal(cx: &mut TestAppContext) {
    let Some(sshd) = TestSshd::start() else { return };
    let app = TestApp::new(cx);
    setup(&app, cx, &sshd);
    let remote = remote_dir(&sshd);
    std::fs::write(remote.join("server-only.txt"), "stays").unwrap();
    let project = app.git_project(&[("index.php", "<?php\n"), ("css/site.css", "body{}\n")]);
    write_config(&project, &remote, false);
    git(&project, &["add", "-A"]);
    git(&project, &["commit", "-q", "-m", "Config"]);
    let window = app.open(Some(&project), cx).await;
    let workbench = window.workbench(cx);
    let folder = cx.update(|cx| oncode_ui_sftp::sftp_folder(workbench.read(cx)).expect("sftp state"));
    let root = project.to_string_lossy().into_owned();
    let destination = cx.update(|cx| folder.read(cx).active_profile().unwrap().1.destination());
    oncode_core::api::sftp::sftp_allow_destination(&app.core, &root, &destination);

    // The Remote Explorer, opened before the sync, lists only the file on the server.
    cx.update(|cx| workbench.update(cx, |w, cx| w.show_sidebar("sftp", cx)));
    cx.run_until_parked();
    for _ in 0..300 {
        if find(&window, cx, "sftp-remote-0") {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
        cx.run_until_parked();
    }
    assert!(find(&window, cx, "sftp-remote-0") && !find(&window, cx, "sftp-remote-1"), "only server-only.txt is listed");

    // Sync Local → Remote: the preview lists the uploads and the file only on the server (unticked).
    assert!(window.run_command(cx, "sftp.syncLocalToRemote"));
    let sync = |cx: &gpui_kit::App| workbench.read(cx).active_content().and_then(|c| c.as_any().downcast_ref::<oncode_ui::ViewTab<oncode_ui_sftp::sync_tab::SyncView>>().map(|t| t.0.clone()));
    window.wait_until(cx, "sync plan", |_, cx| sync(cx).is_some_and(|s| s.read(cx).plan().is_some())).await;
    let view = cx.update(|cx| sync(cx).unwrap());
    let planned: Vec<(String, oncode_sftp::Action)> = cx.update(|cx| view.read(cx).plan().unwrap().items.iter().map(|i| (i.path.clone(), i.action)).collect());
    assert_eq!(planned, [("css/site.css".into(), oncode_sftp::Action::Upload), ("index.php".into(), oncode_sftp::Action::Upload), ("server-only.txt".into(), oncode_sftp::Action::Delete)]);
    click_when_ready(&window, cx, "sftp-sync-run").await;
    window.wait_until(cx, "sync done", |_, cx| view.read(cx).result().is_some()).await;
    assert_eq!(std::fs::read_to_string(remote.join("css/site.css")).unwrap(), "body{}\n");
    assert!(remote.join("server-only.txt").exists(), "deleting was not ticked");

    // The Remote Explorer lists what the sync uploaded, without Refresh.
    cx.update(|cx| workbench.update(cx, |w, cx| w.show_sidebar("sftp", cx)));
    cx.run_until_parked();
    for _ in 0..300 {
        if find(&window, cx, "sftp-remote-2") {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
        cx.run_until_parked();
    }
    assert!(find(&window, cx, "sftp-remote-0") && find(&window, cx, "sftp-remote-2"), "css, index.php and server-only.txt are listed");

    // Upload Changed Files: what Git reports as changed.
    std::fs::write(project.join("index.php"), "<?php echo 2;\n").unwrap();
    std::fs::write(project.join("new.txt"), "new\n").unwrap();
    let repos = cx.update(|cx| oncode_ui::repos(cx));
    window.wait_until(cx, "changes seen", |_, cx| repos.read(cx).snapshot(&root).is_some_and(|s| !s.untracked.is_empty() && !s.unstaged.is_empty())).await;
    assert!(window.run_command(cx, "sftp.uploadChangedFiles"));
    click_when_ready(&window, cx, "choice-upload").await;
    wait_for_file(&window, cx, &remote.join("new.txt"), "new\n").await;
    wait_for_file(&window, cx, &remote.join("index.php"), "<?php echo 2;\n").await;

    // Open SSH in Terminal runs the user's ssh in the remote folder (the terminal is replaced here).
    let started = std::rc::Rc::new(std::cell::RefCell::new(None::<serde_json::Value>));
    let sink = started.clone();
    cx.update(|cx| workbench.update(cx, |w, _| w.register_command(oncode_ui::Command::new("terminal.runProgram", "Run", move |args, _, _| *sink.borrow_mut() = Some(args.clone())).hidden())));
    assert!(window.run_command(cx, "sftp.openSshInTerminal"));
    cx.run_until_parked();
    let args = started.borrow().clone().expect("a terminal was started");
    assert_eq!(args["program"], serde_json::json!(sshd.ssh_program().to_string_lossy()));
    let arguments: Vec<String> = serde_json::from_value(args["args"].clone()).unwrap();
    assert_eq!(arguments[..3], ["-t".to_string(), "--".into(), TestSshd::HOST.into()]);
    assert!(arguments[3].starts_with(&format!("cd '{}'", remote.display())));
}

/// The Remote Explorer's rows as (profile, path, what): `profile` (+ ` active`, ` open`), `note`, or `entry`.
fn remote_rows(window: &TestWindow, cx: &mut TestAppContext) -> Vec<(String, String, String)> {
    use oncode_ui_sftp::remote_explorer::RowKind;
    let workbench = window.workbench(cx);
    cx.update(|cx| {
        let Some(explorer) = oncode_ui_sftp::remote_explorer(workbench.read(cx)) else { return Vec::new() };
        explorer
            .read(cx)
            .rows(cx)
            .into_iter()
            .map(|row| {
                let what = match row.kind {
                    RowKind::Profile { active, open, .. } => format!("profile{}{}", if active { " active" } else { "" }, if open { " open" } else { "" }),
                    RowKind::Note { .. } => "note".into(),
                    RowKind::Entry(_) => "entry".into(),
                };
                (row.profile, row.path, what)
            })
            .collect()
    })
}

fn row(profile: &str, path: &str, what: &str) -> (String, String, String) {
    (profile.into(), path.into(), what.into())
}

async fn wait_for_rows(window: &TestWindow, cx: &mut TestAppContext, expected: &[(String, String, String)]) {
    for _ in 0..500 {
        if remote_rows(window, cx) == expected {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
        window.update(cx, |window, cx| window.render_frame(cx));
        cx.run_until_parked();
    }
    assert_eq!(remote_rows(window, cx), expected);
}

#[gpui_kit::test]
async fn several_profiles_are_listed_side_by_side_and_the_active_one_is_switched(cx: &mut TestAppContext) {
    let Some(sshd) = TestSshd::start() else { return };
    let app = TestApp::new(cx);
    setup(&app, cx, &sshd);
    let staging = remote_dir(&sshd);
    let production = sshd.remote_root.join("prod");
    std::fs::create_dir_all(&production).unwrap();
    std::fs::write(staging.join("on-staging.txt"), "s").unwrap();
    std::fs::write(production.join("on-production.txt"), "p").unwrap();
    let project = app.git_project(&[("index.php", "<?php\n")]);
    std::fs::create_dir_all(project.join(".oncode")).unwrap();
    let profile = |remote: &Path| format!(r#"{{"host":"{}","remotePath":"{}"}}"#, TestSshd::HOST, remote.display());
    let config = format!(r#"{{"defaultProfile":"staging","profiles":{{"staging":{},"production":{}}},"useGitignore":false}}"#, profile(&staging), profile(&production));
    std::fs::write(project.join(".oncode/sftp.json"), config).unwrap();
    let root = project.to_string_lossy().into_owned();
    let window = app.open(Some(&project), cx).await;
    let workbench = window.workbench(cx);
    let folder = cx.update(|cx| oncode_ui_sftp::sftp_folder(workbench.read(cx)).expect("sftp state"));

    // Each profile is a root; the active one (the default) is open and listed.
    cx.update(|cx| workbench.update(cx, |w, cx| w.show_sidebar("sftp", cx)));
    wait_for_rows(&window, cx, &[row("production", "", "profile"), row("staging", "", "profile active open"), row("staging", "on-staging.txt", "entry")]).await;
    assert!(find(&window, cx, "sftp-remote-active-staging") && find(&window, cx, "sftp-status"));

    // Another profile opens on its own, from its own server, and the active one stays.
    window.update(cx, |window, cx| window.click("sftp-remote-profile-production", cx));
    wait_for_rows(
        &window,
        cx,
        &[row("production", "", "profile open"), row("production", "on-production.txt", "entry"), row("staging", "", "profile active open"), row("staging", "on-staging.txt", "entry")],
    )
    .await;
    // Opening a file in its tree downloads it from that server.
    window.update(cx, |window, cx| window.click("sftp-remote-1", cx));
    wait_for_file(&window, cx, &project.join("on-production.txt"), "p").await;
    assert_eq!(cx.update(|cx| folder.read(cx).profile_name()).as_deref(), Some("staging"));

    // A profile's menu makes it the active one, remembered for the folder.
    window.update(cx, |window, cx| {
        window.render_frame(cx);
        window.right_click("sftp-remote-profile-production", cx);
    });
    cx.run_until_parked();
    window.update(cx, |window, cx| {
        use gpui_kit::test::{TestEventExt as _, TestQueryExt as _};
        window.render_frame(cx);
        let item = window.find_by_label("Set as Active Profile").bounds().center();
        window.pointer_move(item, None, cx);
        window.pointer_down(item, gpui_kit::MouseButton::Left, cx);
        window.pointer_up(item, gpui_kit::MouseButton::Left, cx);
    });
    cx.run_until_parked();
    assert_eq!(cx.update(|cx| folder.read(cx).profile_name()).as_deref(), Some("production"));
    window.wait_until(cx, "remembered", |_, _| oncode_core::api::sftp::sftp_chosen_profile(&app.core, &root).as_deref() == Some("production")).await;
    assert!(find(&window, cx, "sftp-remote-active-production") && !find(&window, cx, "sftp-remote-active-staging"));

    // The switcher (status bar, header, SFTP: Set Profile) lists the profiles and switches back.
    window.update(cx, |window, cx| {
        window.render_frame(cx);
        window.click("sftp-remote-profile", cx);
    });
    cx.run_until_parked();
    window.update(cx, |window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("quick-pick-input").is_some(), "the switcher is open");
        window.input("staging", cx);
    });
    cx.run_until_parked();
    window.update(cx, |window, cx| {
        window.render_frame(cx);
        window.press("enter", cx);
    });
    cx.run_until_parked();
    assert_eq!(cx.update(|cx| folder.read(cx).profile_name()).as_deref(), Some("staging"));
}
