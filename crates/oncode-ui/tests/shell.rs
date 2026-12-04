//! View tests for the window framework: command palette, quick open, keyboard shortcuts, session.

use gpui_kit::test::{TestQueryExt as _, TestWindowExt as _};
use gpui_kit::TestAppContext;
use oncode_ui::editor::{active_file, open_file, OpenFile};
use oncode_ui::testing::TestApp;

fn tab_titles(workbench: &gpui_kit::Entity<oncode_ui::Workbench>, cx: &mut TestAppContext) -> Vec<String> {
    cx.update(|cx| workbench.read(cx).model().all_tabs().map(|t| t.title.clone()).collect())
}

#[gpui_kit::test]
async fn quick_open_finds_and_opens_a_file(cx: &mut TestAppContext) {
    let app = TestApp::new(cx);
    let project = app.project(&[("src/main.rs", "fn main() {}\n"), ("src/lib.rs", "pub fn f() {}\n"), ("README.md", "# Demo\n")]);
    let window = app.open(Some(&project), cx).await;
    let workbench = window.workbench(cx);

    assert!(window.run_command(cx, "workbench.quickOpen"));
    cx.run_until_parked();
    // Enter right after typing, before the backend search finishes (the list still holds
    // the results of the empty query): the pick waits for the results for "lib", instead of being ignored.
    window.update(cx, |window, cx| {
        window.render_frame(cx);
        window.input("lib", cx);
    });
    cx.run_until_parked();
    window.update(cx, |window, cx| window.press("enter", cx));
    let workbench_for_wait = workbench.clone();
    window.wait_until(cx, "lib.rs open", move |_, cx| workbench_for_wait.read(cx).model().all_tabs().any(|tab| tab.title == "lib.rs")).await;
    assert_eq!(tab_titles(&workbench, cx), ["lib.rs"]);
}

/// Quick open results are shown and can be told apart from the "searching" state (ids for tests).
#[gpui_kit::test]
async fn quick_open_lists_matching_files(cx: &mut TestAppContext) {
    let app = TestApp::new(cx);
    let project = app.project(&[("src/main.rs", "fn main() {}\n"), ("src/lib.rs", "pub fn f() {}\n")]);
    let window = app.open(Some(&project), cx).await;
    assert!(window.run_command(cx, "workbench.quickOpen"));
    cx.run_until_parked();
    window.update(cx, |window, cx| {
        window.render_frame(cx);
        window.input("zzz-does-not-exist", cx);
    });
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
    loop {
        let (items, empty) = window.update(cx, |window, cx| {
            window.render_frame(cx);
            (window.find_all(("quick-pick-item", 0usize)).len(), window.find_all("quick-pick-empty").len())
        });
        if empty > 0 {
            assert_eq!(items, 0, "no file matches");
            break;
        }
        assert!(std::time::Instant::now() < deadline, "the empty state is not shown");
        window.wait_until(cx, "backend", |_, _| true).await;
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

#[gpui_kit::test]
async fn command_palette_runs_the_selected_command(cx: &mut TestAppContext) {
    let app = TestApp::new(cx);
    let project = app.project(&[("a.txt", "a\n"), ("b.txt", "b\n")]);
    let window = app.open(Some(&project), cx).await;
    let workbench = window.workbench(cx);
    for name in ["a.txt", "b.txt"] {
        let path = project.join(name).to_string_lossy().into_owned();
        window.update(cx, |window, cx| workbench.update(cx, |workbench, cx| open_file(workbench, OpenFile::new(path), window, cx)));
    }
    cx.run_until_parked();
    assert_eq!(tab_titles(&workbench, cx).len(), 2);

    assert!(window.run_command(cx, "workbench.commandPalette"));
    cx.run_until_parked();
    window.update(cx, |window, cx| {
        window.render_frame(cx);
        window.input("close all editors", cx);
    });
    cx.run_until_parked();
    window.update(cx, |window, cx| window.press("enter", cx));
    cx.run_until_parked();
    assert!(tab_titles(&workbench, cx).is_empty(), "the picked command must be run");
}

/// Opening the palette again (its shortcut pressed twice, or quick open and then the palette) replaces the open
/// quick pick instead of stacking another dialog on top of it.
#[gpui_kit::test]
async fn opening_a_quick_pick_again_replaces_the_open_one(cx: &mut TestAppContext) {
    let app = TestApp::new(cx);
    let project = app.project(&[("a.txt", "a\n")]);
    let window = app.open(Some(&project), cx).await;
    let open_lists = |cx: &mut TestAppContext| {
        window.update(cx, |window, cx| {
            window.render_frame(cx);
            window.find_all(("quick-pick-item", 0usize)).len()
        })
    };

    for command in ["workbench.commandPalette", "workbench.commandPalette", "workbench.quickOpen", "workbench.commandPalette"] {
        assert!(window.run_command(cx, command));
        cx.run_until_parked();
    }
    assert_eq!(open_lists(cx), 1, "the quick picks must not stack");

    window.update(cx, |window, cx| window.press("escape", cx));
    cx.run_until_parked();
    assert_eq!(open_lists(cx), 0, "one Escape closes the only quick pick");
}

#[gpui_kit::test]
async fn keybindings_json_overrides_default_shortcuts(cx: &mut TestAppContext) {
    let app = TestApp::new(cx);
    let window = app.open(None, cx).await;
    let workbench = window.workbench(cx);
    let visible = |cx: &mut TestAppContext| cx.update(|cx| workbench.read(cx).is_sidebar_visible());
    assert!(visible(cx));

    // The default shortcut Mod+B.
    window.update(cx, |window, cx| {
        window.render_frame(cx);
        window.press("secondary-b", cx);
    });
    cx.run_until_parked();
    assert!(!visible(cx), "Mod+B hides the sidebar");

    // A user override: the default shortcut no longer applies, the new one does.
    std::fs::create_dir_all(app.core.keybindings_path().parent().unwrap()).unwrap();
    std::fs::write(app.core.keybindings_path(), "// the user's own\n{ \"workbench.toggleSidebar\": \"Mod+Alt+B\" }\n").unwrap();
    assert!(window.run_command(cx, "keybindings.reload"));
    for _ in 0..100 {
        let applied = window.update(cx, |window, cx| {
            oncode_ui::commands::get("workbench.toggleSidebar", window, cx).is_some_and(|c| oncode_ui::commands::keybindings_for(&c, cx) == ["Mod+Alt+B".to_string()])
        });
        if applied {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
        cx.run_until_parked();
    }
    window.update(cx, |window, cx| window.press("secondary-b", cx));
    cx.run_until_parked();
    assert!(!visible(cx), "the old shortcut no longer applies");
    window.update(cx, |window, cx| window.press("secondary-alt-b", cx));
    cx.run_until_parked();
    assert!(visible(cx), "the new shortcut applies");
}

#[gpui_kit::test]
async fn session_restores_pinned_file_tabs(cx: &mut TestAppContext) {
    let app = TestApp::new(cx);
    let project = app.project(&[("a.txt", "a\n"), ("b.txt", "b\n"), ("c.txt", "c\n")]);
    let window = app.open(Some(&project), cx).await;
    let workbench = window.workbench(cx);
    let path = |name: &str| project.join(name).to_string_lossy().into_owned();

    window.update(cx, |window, cx| {
        workbench.update(cx, |workbench, cx| {
            open_file(workbench, OpenFile::new(path("a.txt")), window, cx);
            open_file(workbench, OpenFile::new(path("b.txt")), window, cx);
            // A preview tab is not saved.
            open_file(workbench, OpenFile::new(path("c.txt")).preview(), window, cx);
            open_file(workbench, OpenFile::new(path("a.txt")), window, cx);
        })
    });
    cx.run_until_parked();

    // Closing the folder saves the session; opening it again restores the tabs.
    window.update(cx, |window, cx| window.shell_close_folder(cx));
    window.wait_until(cx, "folder closed", |shell, cx| shell.read(cx).workspace().is_none()).await;
    let shell = window.shell.clone();
    window.update(cx, |window, cx| shell.update(cx, |shell, cx| shell.open_folder(project.clone(), window, cx)));
    window.wait_until(cx, "folder open again", |shell, cx| shell.read(cx).workspace().is_some()).await;
    let workbench = window.workbench(cx);
    window.wait_until(cx, "tabs restored", |_, cx| workbench.read(cx).model().all_tabs().count() == 2).await;
    assert_eq!(tab_titles(&workbench, cx), ["a.txt", "b.txt"]);
    window.wait_until(cx, "active tab restored", |_, cx| active_file(workbench.read(cx), cx).is_some_and(|(_, buffer, _)| buffer.read(cx).file_name() == "a.txt")).await;
}

trait ShellWindowExt {
    fn shell_close_folder(&mut self, cx: &mut gpui_kit::App);
}

impl ShellWindowExt for gpui_kit::Window {
    fn shell_close_folder(&mut self, cx: &mut gpui_kit::App) {
        if let Some(shell) = oncode_ui::Shell::for_window(self, cx) {
            shell.update(cx, |shell, cx| shell.close_folder(self, cx));
        }
    }
}

/// An Enter pressed while an async search is still running is not lost: the first item of the latest
/// query's results is picked as soon as they arrive.
#[gpui_kit::test]
async fn enter_during_a_pending_search_picks_the_first_result_when_it_arrives(cx: &mut TestAppContext) {
    use gpui_kit::AppContext as _;
    use oncode_ui::quick_pick::{quick_pick, PickItem, QuickPickOptions};
    use std::cell::RefCell;
    use std::rc::Rc;

    let app = TestApp::new(cx);
    let project = app.project(&[("a.txt", "a
")]);
    let window = app.open(Some(&project), cx).await;
    let dialog_open = |window: &oncode_ui::testing::TestWindow, cx: &mut TestAppContext| {
        window.update(cx, |window, cx| {
            use gpui_kit::component::WindowExt as _;
            window.has_active_dialog(cx)
        })
    };
    // Every search for the query "x" (possibly more than once) waits until the test sends its results.
    let (send, receive) = tokio::sync::watch::channel::<Option<Vec<PickItem>>>(None);
    let _keep_open = receive.clone();
    let picked: Rc<RefCell<Option<Option<String>>>> = Rc::default();
    window.update(cx, |window, cx| {
        let search = move |query: String, cx: &mut gpui_kit::App| -> gpui_kit::Task<Vec<PickItem>> {
            if query != "x" {
                return gpui_kit::Task::ready(Vec::new());
            }
            let mut receive = receive.clone();
            cx.background_spawn(async move {
                let items = receive.wait_for(Option::is_some).await.ok().and_then(|items| items.clone());
                items.unwrap_or_default()
            })
        };
        let picked = picked.clone();
        quick_pick(QuickPickOptions::with_search("Search", search), move |item, _, _| *picked.borrow_mut() = Some(item.map(|i| i.value)), window, cx);
    });
    cx.run_until_parked();
    assert!(dialog_open(&window, cx), "the quick pick is open");
    window.update(cx, |window, cx| {
        window.render_frame(cx);
        window.input("x", cx);
    });
    cx.run_until_parked();
    assert!(dialog_open(&window, cx), "still open after typing");
    window.update(cx, |window, cx| window.press("enter", cx));
    cx.run_until_parked();
    assert!(picked.borrow().is_none(), "no results yet: nothing has been picked");
    assert!(dialog_open(&window, cx), "the quick pick stays open waiting for results");

    send.send(Some(vec![PickItem::new("one", "1"), PickItem::new("two", "2")])).unwrap();
    let picked_for_wait = picked.clone();
    window.wait_until(cx, "first item picked", move |_, _| picked_for_wait.borrow().is_some()).await;
    assert_eq!(picked.borrow().clone(), Some(Some("1".to_string())));
}

/// The folder each window has open, in the order of `cx.windows()`.
fn window_folders(cx: &mut TestAppContext) -> Vec<Option<String>> {
    use gpui_kit::AppContext as _;
    let windows = cx.update(|cx| cx.windows());
    windows
        .into_iter()
        .map(|handle| {
            cx.update_window(handle, |_, window, cx| oncode_ui::Shell::for_window(window, cx).and_then(|shell| shell.read(cx).workspace().map(|w| w.root.clone())))
                .ok()
                .flatten()
        })
        .collect()
}

/// `oncode <folder>` while OnCode is already running: the window that already has that folder open is reused,
/// another folder gets a new window.
#[gpui_kit::test]
async fn command_line_folder_reuses_its_window_or_opens_a_new_one(cx: &mut TestAppContext) {
    let app = TestApp::new(cx);
    let first = app.project(&[("a.txt", "a\n")]);
    let second = app.project(&[("b.txt", "b\n")]);
    app.open(Some(&first), cx).await;

    // Another path for the same folder (`<folder>/.`, like `oncode .`) is still recognized.
    cx.update(|cx| oncode_ui::open_from_command_line(Some(first.join(".")), cx));
    cx.run_until_parked();
    assert_eq!(window_folders(cx).len(), 1);

    cx.update(|cx| oncode_ui::open_from_command_line(Some(second.clone()), cx));
    let wanted = second.to_string_lossy().into_owned();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while !window_folders(cx).contains(&Some(wanted.clone())) {
        assert!(std::time::Instant::now() < deadline, "the second folder did not open: {:?}", window_folders(cx));
        cx.run_until_parked();
        cx.executor().timer(std::time::Duration::from_millis(20)).await;
    }
    assert_eq!(window_folders(cx).len(), 2);

    cx.update(|cx| oncode_ui::open_from_command_line(Some(second.clone()), cx));
    cx.run_until_parked();
    assert_eq!(window_folders(cx).len(), 2);

    // Without a folder: a new empty window.
    cx.update(|cx| oncode_ui::open_from_command_line(None, cx));
    cx.run_until_parked();
    assert_eq!(window_folders(cx).len(), 3);
}

/// The search box in the title bar is in the middle of the window, shows the folder's name, and opens Go to File.
#[gpui_kit::test]
async fn title_bar_search_box_opens_go_to_file(cx: &mut TestAppContext) {
    let app = TestApp::new(cx);
    let project = app.project(&[("src/main.rs", "fn main() {}\n")]);
    let window = app.open(Some(&project), cx).await;
    let name = project.file_name().unwrap().to_string_lossy().into_owned();
    window.update(cx, |window, cx| {
        window.render_frame(cx);
        let center = window.find_by_label(&format!("Search files in {name}")).bounds().center().x;
        let middle = window.viewport_size().width / 2.;
        assert!((center - middle).abs() < gpui_kit::px(1.), "box at {center:?}, window middle at {middle:?}");
        window.click("command-center", cx);
    });
    cx.run_until_parked();
    window.update(cx, |window, cx| {
        window.render_frame(cx);
        assert!(window.try_find_by_label(oncode_ui::quick_access::FILE_PLACEHOLDER).is_some(), "Go to File is open");
    });
}

fn theme_name(cx: &mut TestAppContext) -> String {
    cx.update(|cx| gpui_kit::component::Theme::global(cx).theme_name().to_string())
}

/// Preferences: Color Theme shows the highlighted theme at once, Escape goes back to the theme from the settings,
/// and picking one saves it.
#[gpui_kit::test]
async fn color_theme_picker_previews_and_saves_the_theme(cx: &mut TestAppContext) {
    let app = TestApp::new(cx);
    let window = app.open(None, cx).await;
    let before = theme_name(cx);
    assert_eq!(before, "Default Light");

    assert!(window.run_command(cx, "workbench.selectTheme"));
    cx.run_until_parked();
    window.update(cx, |window, cx| {
        window.render_frame(cx);
        window.input("dracula", cx);
    });
    cx.run_until_parked();
    assert_eq!(theme_name(cx), "Dracula", "previewed while highlighted");
    window.update(cx, |window, cx| window.press("escape", cx));
    cx.run_until_parked();
    assert_eq!(theme_name(cx), before, "Escape goes back");

    assert!(window.run_command(cx, "workbench.selectTheme"));
    cx.run_until_parked();
    window.update(cx, |window, cx| {
        window.render_frame(cx);
        window.input("nord", cx);
    });
    cx.run_until_parked();
    window.update(cx, |window, cx| window.press("enter", cx));
    window.wait_until(cx, "Nord saved", |_, cx| oncode_ui::core(cx).user_settings().workbench.theme == oncode_core::settings::Theme::Nord).await;
    assert_eq!(theme_name(cx), "Nord");
}

/// Without a folder there are no files to go to: the box opens the command palette.
#[gpui_kit::test]
async fn title_bar_search_box_without_a_folder_opens_the_command_palette(cx: &mut TestAppContext) {
    let app = TestApp::new(cx);
    let window = app.open(None, cx).await;
    window.update(cx, |window, cx| {
        window.render_frame(cx);
        window.click("command-center", cx);
    });
    cx.run_until_parked();
    window.update(cx, |window, cx| {
        window.render_frame(cx);
        assert!(window.try_find_by_label("Type a command").is_some(), "the command palette is open");
    });
}

fn has_element(window: &oncode_ui::testing::TestWindow, id: &'static str, cx: &mut TestAppContext) -> bool {
    window.update(cx, |window, cx| {
        window.render_frame(cx);
        !window.find_all(id).is_empty()
    })
}

/// Waits for an element of a dialog; dialogs are not part of the shell's state that `wait_until` looks at.
fn wait_for_element(window: &oncode_ui::testing::TestWindow, id: &'static str, cx: &mut TestAppContext) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while !has_element(window, id, cx) {
        assert!(std::time::Instant::now() < deadline, "waited too long for {id}");
        std::thread::sleep(std::time::Duration::from_millis(20));
        cx.run_until_parked();
    }
}

fn click_element(window: &oncode_ui::testing::TestWindow, id: &'static str, cx: &mut TestAppContext) {
    window.update(cx, |window, cx| {
        window.render_frame(cx);
        window.click(id, cx);
    });
    cx.run_until_parked();
}

/// Trusting a folder rebuilds the workbench, editors included: unsaved changes are asked about first instead
/// of being dropped.
#[gpui_kit::test]
async fn trusting_a_folder_asks_about_unsaved_changes(cx: &mut TestAppContext) {
    let app = TestApp::new(cx);
    let project = app.project(&[("a.txt", "a\n")]);
    app.trust_revoke(&project);
    let window = app.open(Some(&project), cx).await;
    let workbench = window.workbench(cx);
    let file = project.join("a.txt");
    window.update(cx, |window, cx| workbench.update(cx, |workbench, cx| open_file(workbench, OpenFile::new(file.to_string_lossy()), window, cx)));
    window.wait_until(cx, "file loaded", |_, cx| active_file(workbench.read(cx), cx).is_some_and(|(_, buffer, _)| buffer.read(cx).is_ready())).await;
    let (_, buffer, _) = cx.update(|cx| active_file(workbench.read(cx), cx).unwrap());
    window.update(cx, |window, cx| {
        window.render_frame(cx);
        window.input("edited ", cx);
    });
    cx.run_until_parked();
    assert!(cx.update(|cx| buffer.read(cx).is_dirty()));
    let trusted = |cx: &mut TestAppContext| cx.update(|cx| window.shell.read(cx).workspace().is_some_and(|w| w.trusted));
    let shell = window.shell.clone();

    // Cancel: nothing changes, the edit stays.
    window.update(cx, |window, cx| shell.update(cx, |shell, cx| shell.set_trusted(true, window, cx)));
    wait_for_element(&window, "choice-cancel", cx);
    click_element(&window, "choice-cancel", cx);
    assert!(!trusted(cx));
    assert_eq!(window.workbench(cx), workbench);
    assert!(cx.update(|cx| buffer.read(cx).is_dirty()));

    // Save: the edit is written, then the folder is trusted and the tab comes back.
    window.update(cx, |window, cx| shell.update(cx, |shell, cx| shell.set_trusted(true, window, cx)));
    wait_for_element(&window, "choice-save", cx);
    click_element(&window, "choice-save", cx);
    window.wait_until(cx, "trusted", |shell, cx| shell.read(cx).workspace().is_some_and(|w| w.trusted)).await;
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "edited a\n");
    let workbench = window.workbench(cx);
    window.wait_until(cx, "tab restored", |_, cx| workbench.read(cx).model().all_tabs().count() == 1).await;
    assert_eq!(tab_titles(&workbench, cx), ["a.txt"]);
}

/// `settings.json` saved from the editor takes effect, so a later change from the Settings page does not
/// write the old values back over it.
#[gpui_kit::test]
async fn saving_settings_json_in_the_editor_applies_it(cx: &mut TestAppContext) {
    let app = TestApp::new(cx);
    let project = app.project(&[("a.txt", "a\n")]);
    app.core.set_user_settings(app.core.user_settings()).unwrap();
    let window = app.open(Some(&project), cx).await;
    let workbench = window.workbench(cx);
    let path = app.core.settings_path().to_string_lossy().into_owned();
    window.update(cx, |window, cx| workbench.update(cx, |workbench, cx| open_file(workbench, OpenFile::new(&path), window, cx)));
    window.wait_until(cx, "file loaded", |_, cx| active_file(workbench.read(cx), cx).is_some_and(|(_, buffer, _)| buffer.read(cx).is_ready())).await;
    let (_, _, state) = cx.update(|cx| active_file(workbench.read(cx), cx).unwrap());

    let mut edited: serde_json::Value = serde_json::to_value(app.core.user_settings()).unwrap();
    edited["editor"]["fontSize"] = 21.into();
    let text = serde_json::to_string_pretty(&edited).unwrap();
    window.update(cx, |window, cx| state.update(cx, |state, cx| state.set_value(text, window, cx)));
    assert!(window.run_command(cx, "file.save"));
    window.wait_until(cx, "settings reloaded", |_, _| app.core.user_settings().editor.font_size == 21).await;
    window.wait_until(cx, "window follows", |_, cx| workbench.read(cx).settings().editor.font_size == 21).await;
}

/// Types `text` into the open quick pick and presses Enter; the pick waits for a search still running.
fn type_and_enter(window: &oncode_ui::testing::TestWindow, cx: &mut TestAppContext, keys: &[&str], text: &str) {
    cx.run_until_parked();
    window.update(cx, |window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("quick-pick-input").is_some(), "Quick Open is open");
        for key in keys {
            window.press(key, cx);
        }
        if !text.is_empty() {
            window.input(text, cx);
        }
    });
    cx.run_until_parked();
    window.update(cx, |window, cx| {
        window.render_frame(cx);
        window.press("enter", cx);
    });
    cx.run_until_parked();
}

/// Quick Open as in VS Code: what is typed first picks the mode (files, `>` commands, `:` a line, `?` help), and
/// the shortcuts open it with their prefix typed.
#[gpui_kit::test]
async fn quick_open_switches_mode_by_what_is_typed_first(cx: &mut TestAppContext) {
    let app = TestApp::new(cx);
    let lines: String = (1..=20).map(|n| format!("line {n}\n")).collect();
    let project = app.project(&[("a.txt", lines.as_str()), ("b.txt", "b\n")]);
    let window = app.open(Some(&project), cx).await;
    let workbench = window.workbench(cx);
    let cursor_line = |cx: &mut TestAppContext| cx.update(|cx| active_file(workbench.read(cx), cx).map(|(view, _, _)| view.read(cx).cursor_info(cx).0));
    let open_at = |name: &'static str, line: Option<u32>| {
        let workbench = workbench.clone();
        move |_: &gpui_kit::Entity<oncode_ui::shell::Shell>, cx: &gpui_kit::App| {
            active_file(workbench.read(cx), cx).is_some_and(|(view, buffer, _)| buffer.read(cx).path().ends_with(name) && buffer.read(cx).is_ready() && line.is_none_or(|line| view.read(cx).cursor_info(cx).0 == line))
        }
    };

    // A file name with `:line` opens it at that line.
    assert!(window.run_command(cx, "workbench.quickOpen"));
    type_and_enter(&window, cx, &[], "a.txt:7");
    window.wait_until(cx, "a.txt open at line 7", open_at("a.txt", Some(7))).await;

    // `:` in the same box goes to a line of the active file; Mod+G opens it with `:` typed.
    assert!(window.run_command(cx, "workbench.quickOpen"));
    type_and_enter(&window, cx, &[], ":12");
    assert_eq!(cursor_line(cx), Some(12));
    assert!(window.run_command(cx, "editor.gotoLine"));
    type_and_enter(&window, cx, &[], "3");
    assert_eq!(cursor_line(cx), Some(3));
    // Escape returns to where the cursor was, whatever was shown meanwhile.
    assert!(window.run_command(cx, "editor.gotoLine"));
    cx.run_until_parked();
    window.update(cx, |window, cx| {
        window.render_frame(cx);
        window.input("18", cx);
    });
    cx.run_until_parked();
    window.update(cx, |window, cx| window.press("escape", cx));
    cx.run_until_parked();
    assert_eq!(cursor_line(cx), Some(3));

    // The command palette is the same box with `>` typed: deleting it goes back to the files.
    assert!(window.run_command(cx, "workbench.commandPalette"));
    type_and_enter(&window, cx, &["backspace"], "b.txt");
    window.wait_until(cx, "b.txt open", open_at("b.txt", None)).await;

    // `?` lists the modes (Go to File first, then `>`); picking one types its prefix and keeps the box open.
    assert!(window.run_command(cx, "workbench.quickOpen"));
    cx.run_until_parked();
    window.update(cx, |window, cx| {
        window.render_frame(cx);
        window.input("?", cx);
    });
    cx.run_until_parked();
    window.update(cx, |window, cx| {
        window.render_frame(cx);
        window.press("down", cx);
        window.press("enter", cx);
    });
    type_and_enter(&window, cx, &[], "close all editors");
    assert!(tab_titles(&workbench, cx).is_empty(), "the command picked after `>` ran");
}
