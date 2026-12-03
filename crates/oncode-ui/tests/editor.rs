//! Editor view tests: opening folders and files, editing, saving, and reloading.

use gpui_kit::test::TestWindowExt as _;
use gpui_kit::TestAppContext;
use oncode_ui::editor::{active_file, buffers, open_file, OpenFile};
use oncode_ui::testing::{TestApp, TestWindow};

#[gpui_kit::test]
async fn opens_edits_and_saves_a_file(cx: &mut TestAppContext) {
    let app = TestApp::new(cx);
    let project = app.project(&[("src/main.rs", "fn main() {}\n"), ("README.md", "# Demo\n")]);
    let window = app.open(Some(&project), cx).await;
    let workbench = window.workbench(cx);
    let path = project.join("src/main.rs").to_string_lossy().into_owned();

    window.update(cx, |window, cx| workbench.update(cx, |workbench, cx| open_file(workbench, OpenFile::new(&path), window, cx)));
    window.wait_until(cx, "file loaded", |_, cx| active_file(workbench.read(cx), cx).is_some_and(|(_, buffer, _)| buffer.read(cx).is_ready())).await;

    let (_, buffer, state) = cx.update(|cx| active_file(workbench.read(cx), cx).unwrap());
    assert_eq!(cx.update(|cx| state.read(cx).value().to_string()), "fn main() {}\n");
    assert!(!cx.update(|cx| buffer.read(cx).is_dirty()));

    // Typing through the real input path: the editor is already focused after the tab is opened.
    window.update(cx, |window, cx| {
        window.render_frame(cx);
        window.input("// note\n", cx);
    });
    cx.run_until_parked();
    assert_eq!(cx.update(|cx| state.read(cx).value().to_string()), "// note\nfn main() {}\n");
    assert!(cx.update(|cx| buffer.read(cx).is_dirty()), "the buffer must be marked unsaved");
    assert!(cx.update(|cx| workbench.read(cx).has_dirty_tabs(cx)));

    // Ctrl+S (file.save) through the command registry.
    assert!(window.run_command(cx, "file.save"));
    window.wait_until(cx, "saved", |_, cx| !buffer.read(cx).is_dirty()).await;
    assert_eq!(std::fs::read_to_string(project.join("src/main.rs")).unwrap(), "// note\nfn main() {}\n");
}

/// SCM/diff/graph build the path from the Git root (`C:/x/a.txt` on Windows), the explorer from the folder
/// (`C:\x\a.txt`). Both must open the same tab and buffer.
#[gpui_kit::test]
async fn the_same_file_opened_with_either_separator_shares_one_tab(cx: &mut TestAppContext) {
    let app = TestApp::new(cx);
    let project = app.project(&[("src/a.txt", "a\n")]);
    let window = app.open(Some(&project), cx).await;
    let workbench = window.workbench(cx);
    let native = project.join("src").join("a.txt").to_string_lossy().into_owned();
    let slashed = native.replace('\\', "/");
    for path in [native.clone(), slashed] {
        window.update(cx, |window, cx| workbench.update(cx, |w, cx| open_file(w, OpenFile::new(path), window, cx)));
        cx.run_until_parked();
    }
    assert_eq!(cx.update(|cx| workbench.read(cx).model().all_tabs().count()), 1, "one tab per file");
    let (_, buffer, _) = cx.update(|cx| active_file(workbench.read(cx), cx).unwrap());
    assert_eq!(cx.update(|cx| buffer.read(cx).path().to_string()), native);
}

#[gpui_kit::test]
async fn same_file_in_two_groups_stays_in_sync(cx: &mut TestAppContext) {
    let app = TestApp::new(cx);
    let project = app.project(&[("a.txt", "one\n")]);
    let window = app.open(Some(&project), cx).await;
    let workbench = window.workbench(cx);
    let path = project.join("a.txt").to_string_lossy().into_owned();

    window.update(cx, |window, cx| workbench.update(cx, |workbench, cx| open_file(workbench, OpenFile::new(&path), window, cx)));
    window.wait_until(cx, "file loaded", |_, cx| active_file(workbench.read(cx), cx).is_some_and(|(_, buffer, _)| buffer.read(cx).is_ready())).await;
    let (_, _, first) = cx.update(|cx| active_file(workbench.read(cx), cx).unwrap());

    assert!(window.run_command(cx, "workbench.split"));
    cx.run_until_parked();
    let (_, buffer, second) = cx.update(|cx| active_file(workbench.read(cx), cx).unwrap());
    assert_ne!(first, second, "each group has its own editor state");
    assert_eq!(cx.update(|cx| workbench.read(cx).model().groups.len()), 2);
    assert_eq!(cx.update(|cx| second.read(cx).value().to_string()), "one\n");

    window.update(cx, |window, cx| {
        window.render_frame(cx);
        window.input("two ", cx);
    });
    cx.run_until_parked();
    assert_eq!(cx.update(|cx| second.read(cx).value().to_string()), "two one\n");
    assert_eq!(cx.update(|cx| first.read(cx).value().to_string()), "two one\n", "the edit is forwarded to the other group");
    assert!(cx.update(|cx| buffer.read(cx).is_dirty()));
}

#[gpui_kit::test]
async fn clean_buffer_reloads_when_the_file_changes_on_disk(cx: &mut TestAppContext) {
    let app = TestApp::new(cx);
    let project = app.project(&[("a.txt", "old\n")]);
    let window = app.open(Some(&project), cx).await;
    let workbench = window.workbench(cx);
    let file = project.join("a.txt");
    let path = file.to_string_lossy().into_owned();

    window.update(cx, |window, cx| workbench.update(cx, |workbench, cx| open_file(workbench, OpenFile::new(&path), window, cx)));
    window.wait_until(cx, "file loaded", |_, cx| active_file(workbench.read(cx), cx).is_some_and(|(_, buffer, _)| buffer.read(cx).is_ready())).await;
    let (_, _, state) = cx.update(|cx| active_file(workbench.read(cx), cx).unwrap());

    // The size changes, so the change is detected even if the mtime is coarse-grained.
    std::fs::write(&file, "new from outside\n").unwrap();
    window.wait_until(cx, "reloaded", |_, cx| state.read(cx).value().as_ref() == "new from outside\n").await;
    assert!(cx.update(|cx| buffers(workbench.read(cx)).unwrap().read(cx).dirty(cx).is_empty()));
}

#[gpui_kit::test]
async fn ctrl_or_alt_arrows_move_lines_and_undo_restores_them(cx: &mut TestAppContext) {
    let app = TestApp::new(cx);
    let project = app.project(&[("list.txt", "one\ntwo\nthree\n")]);
    let window = app.open(Some(&project), cx).await;
    let workbench = window.workbench(cx);
    let path = project.join("list.txt").to_string_lossy().into_owned();
    window.update(cx, |window, cx| workbench.update(cx, |workbench, cx| open_file(workbench, OpenFile::new(&path), window, cx)));
    window.wait_until(cx, "file loaded", |_, cx| active_file(workbench.read(cx), cx).is_some_and(|(_, buffer, _)| buffer.read(cx).is_ready())).await;
    let (_, buffer, state) = cx.update(|cx| active_file(workbench.read(cx), cx).unwrap());
    let text = |cx: &mut TestAppContext| cx.update(|cx| state.read(cx).value().to_string());

    let press = |cx: &mut TestAppContext, key: &str| {
        window.update(cx, |window, cx| {
            window.render_frame(cx);
            window.press(key, cx);
        });
        cx.run_until_parked();
    };
    // The cursor is on the first line after the file is opened.
    press(cx, "ctrl-down");
    assert_eq!(text(cx), "two\none\nthree\n");
    press(cx, "ctrl-down");
    assert_eq!(text(cx), "two\nthree\none\n");
    press(cx, "alt-up");
    assert_eq!(text(cx), "two\none\nthree\n");
    assert!(cx.update(|cx| buffer.read(cx).is_dirty()));

    press(cx, "secondary-z");
    assert_eq!(text(cx), "two\nthree\none\n", "undo reverts a single move");
}

#[gpui_kit::test]
async fn ctrl_n_opens_an_untitled_file_that_save_as_moves_into_the_project(cx: &mut TestAppContext) {
    let app = TestApp::new(cx);
    let project = app.project(&[("a.txt", "a\n")]);
    let window = app.open(Some(&project), cx).await;
    let workbench = window.workbench(cx);

    window.update(cx, |window, cx| {
        window.render_frame(cx);
        window.press("secondary-n", cx);
    });
    cx.run_until_parked();
    let (_, buffer, state) = cx.update(|cx| active_file(workbench.read(cx), cx).expect("the new file tab is active"));
    assert!(cx.update(|cx| buffer.read(cx).is_untitled() && buffer.read(cx).is_ready()));
    assert_eq!(cx.update(|cx| buffer.read(cx).file_name().to_string()), "Untitled-1");
    let title = cx.update(|cx| workbench.read(cx).model().active().map(|(_, tab)| tab.title.clone()));
    assert_eq!(title.as_deref(), Some("Untitled-1"));

    window.update(cx, |window, cx| {
        window.render_frame(cx);
        window.input("# Notes", cx);
    });
    cx.run_until_parked();
    assert_eq!(cx.update(|cx| state.read(cx).value().to_string()), "# Notes");
    assert!(cx.update(|cx| buffer.read(cx).is_dirty()));

    // Ctrl+N again: the next number.
    assert!(window.run_command(cx, "file.newUntitled"));
    cx.run_until_parked();
    let second = cx.update(|cx| active_file(workbench.read(cx), cx).map(|(_, buffer, _)| buffer.read(cx).file_name().to_string()));
    assert_eq!(second.as_deref(), Some("Untitled-2"));
    // Back to the first file, then save: the Save As dialog, the file is written, the tab moves to its new path.
    assert!(window.run_command(cx, "workbench.previousTab"));
    cx.run_until_parked();
    let target = project.join("notes.md");
    let chosen = target.clone();
    assert!(window.run_command(cx, "file.save"));
    cx.run_until_parked();
    assert!(cx.did_prompt_for_new_path(), "Save As is prompted");
    cx.simulate_new_path_selection(move |_| Some(chosen));
    let target_text = target.to_string_lossy().into_owned();
    window
        .wait_until(cx, "tab moves to the saved file", |_, cx| {
            active_file(workbench.read(cx), cx).is_some_and(|(_, buffer, _)| buffer.read(cx).path() == target_text && !buffer.read(cx).is_dirty())
        })
        .await;
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "# Notes");
    let title = cx.update(|cx| workbench.read(cx).model().active().map(|(_, tab)| tab.title.clone()));
    assert_eq!(title.as_deref(), Some("notes.md"));
    let (_, _, state) = cx.update(|cx| active_file(workbench.read(cx), cx).unwrap());
    assert_eq!(cx.update(|cx| state.read(cx).value().to_string()), "# Notes", "the content moves along to its new tab");
}

/// Format Document (Shift+Alt+F) and Format on Save with a real formatter (rustfmt), if installed.
#[gpui_kit::test]
async fn shift_alt_f_and_format_on_save_use_the_languages_formatter(cx: &mut TestAppContext) {
    if rustfmt_on_path().is_none() {
        return;
    }
    let app = TestApp::new(cx);
    let project = app.project(&[("main.rs", "fn  main( ){let x=1;}\n"), ("lib.rs", "pub fn  a(){}\n")]);
    // The formatter only runs in a trusted folder.
    app.trust(&project);
    let window = app.open(Some(&project), cx).await;
    let workbench = window.workbench(cx);
    let open = |name: &str, cx: &mut TestAppContext| {
        let path = project.join(name).to_string_lossy().into_owned();
        window.update(cx, |window, cx| workbench.update(cx, |workbench, cx| open_file(workbench, OpenFile::new(&path), window, cx)));
    };

    open("main.rs", cx);
    window.wait_until(cx, "main.rs loaded", |_, cx| active_file(workbench.read(cx), cx).is_some_and(|(_, buffer, _)| buffer.read(cx).is_ready())).await;
    let (_, buffer, state) = cx.update(|cx| active_file(workbench.read(cx), cx).unwrap());
    window.update(cx, |window, cx| {
        window.render_frame(cx);
        window.press("shift-alt-f", cx);
    });
    window.wait_until(cx, "formatted by rustfmt", |_, cx| state.read(cx).value().as_ref() == "fn main() {\n    let x = 1;\n}\n").await;
    assert!(cx.update(|cx| buffer.read(cx).is_dirty()), "the format result is an unsaved edit");

    // Format on Save: the file on disk is saved in a tidy state.
    let mut settings = app.core.user_settings();
    settings.editor.format_on_save = true;
    let core = app.core.clone();
    app.runtime.block_on(async move { oncode_core::api::app::settings_set(&core, settings).await }).unwrap();
    window.wait_until(cx, "new settings read", |_, cx| workbench.read(cx).settings().editor.format_on_save).await;
    open("lib.rs", cx);
    window.wait_until(cx, "lib.rs loaded", |_, cx| active_file(workbench.read(cx), cx).is_some_and(|(_, buffer, _)| buffer.read(cx).path().ends_with("lib.rs") && buffer.read(cx).is_ready())).await;
    cx.run_until_parked();
    assert!(window.run_command(cx, "file.save"));
    let lib = project.join("lib.rs");
    window.wait_until(cx, "saved tidily", move |_, _| std::fs::read_to_string(&lib).is_ok_and(|text| text == "pub fn a() {}\n")).await;
}

/// Save All goes through the same "before save" step as Save, so Format on Save formats every file it
/// writes (it used to skip it), and Replace in Files' programmatic save (`save_as_is`) does not.
#[gpui_kit::test]
async fn save_all_runs_format_on_save_but_save_as_is_does_not(cx: &mut TestAppContext) {
    let app = TestApp::new(cx);
    cx.update(|cx| {
        oncode_ui::editor::register_format_provider(
            1000,
            |buffer, _, _, cx| {
                let text = buffer.read(cx).text(cx)?.to_string();
                Some(gpui_kit::Task::ready(oncode_ui::editor::FormatOutcome::Formatted(text.to_uppercase())))
            },
            cx,
        )
    });
    let project = app.project(&[("a.txt", "a\n"), ("b.txt", "b\n")]);
    let window = app.open(Some(&project), cx).await;
    let workbench = window.workbench(cx);
    let mut settings = app.core.user_settings();
    settings.editor.format_on_save = true;
    let core = app.core.clone();
    app.runtime.block_on(async move { oncode_core::api::app::settings_set(&core, settings).await }).unwrap();
    window.wait_until(cx, "new settings read", |_, cx| workbench.read(cx).settings().editor.format_on_save).await;

    let mut buffers_by_name = Vec::new();
    for name in ["a.txt", "b.txt"] {
        let path = project.join(name).to_string_lossy().into_owned();
        window.update(cx, |window, cx| workbench.update(cx, |workbench, cx| open_file(workbench, OpenFile::new(&path), window, cx)));
        window.wait_until(cx, "loaded", |_, cx| active_file(workbench.read(cx), cx).is_some_and(|(_, buffer, _)| buffer.read(cx).path().ends_with(name) && buffer.read(cx).is_ready())).await;
        window.update(cx, |window, cx| {
            window.render_frame(cx);
            window.input("x", cx);
        });
        cx.run_until_parked();
        buffers_by_name.push(cx.update(|cx| active_file(workbench.read(cx), cx).unwrap().1));
    }

    // b.txt is written as it is, the way Replace in Files saves a file.
    let b = buffers_by_name[1].clone();
    let saved = window.update(cx, |window, cx| b.update(cx, |buffer, cx| buffer.save_as_is(window, cx)));
    window.wait_until(cx, "b.txt saved", |_, cx| !b.read(cx).is_dirty()).await;
    drop(saved);
    assert_eq!(std::fs::read_to_string(project.join("b.txt")).unwrap(), "xb\n");

    assert!(window.run_command(cx, "file.saveAll"));
    let a = project.join("a.txt");
    window.wait_until(cx, "a.txt formatted and saved", move |_, _| std::fs::read_to_string(&a).is_ok_and(|text| text == "XA\n")).await;
}

fn rustfmt_on_path() -> Option<std::path::PathBuf> {
    std::env::split_paths(&std::env::var_os("PATH")?).find_map(|dir| ["rustfmt", "rustfmt.exe"].iter().map(|name| dir.join(name)).find(|path| path.is_file()))
}

/// F12 (and Ctrl+click, through the same provider) without a language server: the definition is searched in the project.
#[gpui_kit::test]
async fn f12_without_a_language_server_jumps_to_the_definition_in_another_file(cx: &mut TestAppContext) {
    let app = TestApp::new(cx);
    let project = app.project(&[("util.py", "import os\n\ndef normalize(text):\n    return text.strip()\n"), ("main.py", "from util import normalize\nvalue = normalize(' a ')\n")]);
    let window = app.open(Some(&project), cx).await;
    let workbench = window.workbench(cx);
    let main = project.join("main.py").to_string_lossy().into_owned();
    // The cursor is on "normalize" on line 2.
    window.update(cx, |window, cx| workbench.update(cx, |workbench, cx| open_file(workbench, OpenFile::new(&main).at(2, 10, None), window, cx)));
    window.wait_until(cx, "main.py loaded", |_, cx| active_file(workbench.read(cx), cx).is_some_and(|(_, buffer, _)| buffer.read(cx).is_ready())).await;
    cx.run_until_parked();

    window.update(cx, |window, cx| {
        window.render_frame(cx);
        window.press("f12", cx);
    });
    window
        .wait_until(cx, "util.py open at the definition", |_, cx| {
            active_file(workbench.read(cx), cx).is_some_and(|(view, buffer, _)| buffer.read(cx).path().ends_with("util.py") && view.read(cx).cursor_info(cx).0 == 3)
        })
        .await;
    let (view, _, _) = cx.update(|cx| active_file(workbench.read(cx), cx).unwrap());
    assert_eq!(cx.update(|cx| view.read(cx).cursor_info(cx)).1, 5, "the cursor is at the start of the function name (column 5)");
}

/// A definition in the same file (Ctrl+click/F12 on a function in that very file) must not
/// crash the app: the cursor moves to its definition in the same editor.
#[gpui_kit::test]
async fn going_to_a_definition_in_the_same_file_moves_the_cursor(cx: &mut TestAppContext) {
    let app = TestApp::new(cx);
    let project = app.project(&[("main.py", "def double(x):\n    return x * 2\n\nvalue = double(3)\n")]);
    let window = app.open(Some(&project), cx).await;
    let workbench = window.workbench(cx);
    let main = project.join("main.py").to_string_lossy().into_owned();
    // The cursor is on "double" on line 4.
    window.update(cx, |window, cx| workbench.update(cx, |workbench, cx| open_file(workbench, OpenFile::new(&main).at(4, 9, None), window, cx)));
    window.wait_until(cx, "main.py loaded", |_, cx| active_file(workbench.read(cx), cx).is_some_and(|(_, buffer, _)| buffer.read(cx).is_ready())).await;
    cx.run_until_parked();

    window.update(cx, |window, cx| {
        window.render_frame(cx);
        window.press("f12", cx);
    });
    window.wait_until(cx, "cursor at the definition", |_, cx| active_file(workbench.read(cx), cx).is_some_and(|(view, _, _)| view.read(cx).cursor_info(cx).0 == 1)).await;
    let (view, buffer, _) = cx.update(|cx| active_file(workbench.read(cx), cx).unwrap());
    assert!(cx.update(|cx| buffer.read(cx).path().ends_with("main.py")));
    // The function name is selected (columns 5–10), the cursor at the end of the selection.
    assert_eq!(cx.update(|cx| view.read(cx).cursor_info(cx)), (1, 11, 6), "\"double\" on line 1 is selected");
    assert_eq!(cx.update(|cx| workbench.read(cx).model().all_tabs().count()), 1, "no new tab is opened");
}

fn has_element(window: &TestWindow, id: &'static str, cx: &mut TestAppContext) -> bool {
    window.update(cx, |window, cx| {
        window.render_frame(cx);
        !window.find_all(id).is_empty()
    })
}

/// Waits for an element of a dialog; dialogs are not part of the shell's state that `wait_until` looks at.
fn wait_for_element(window: &TestWindow, id: &'static str, cx: &mut TestAppContext) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while !has_element(window, id, cx) {
        assert!(std::time::Instant::now() < deadline, "waited too long for {id}");
        // The backend (tokio) threads answer in the meantime.
        std::thread::sleep(std::time::Duration::from_millis(20));
        cx.run_until_parked();
    }
}

fn click_element(window: &TestWindow, id: &'static str, cx: &mut TestAppContext) {
    window.update(cx, |window, cx| {
        window.render_frame(cx);
        window.click(id, cx);
    });
    cx.run_until_parked();
}

/// Saving must not silently replace what another program wrote. `.env` is gitignored, so the watcher never
/// reports it: the save itself has to notice.
#[gpui_kit::test]
async fn saving_a_file_changed_on_disk_asks_before_overwriting(cx: &mut TestAppContext) {
    let app = TestApp::new(cx);
    let project = app.project(&[(".gitignore", ".env\n"), (".env", "A=1\n")]);
    let window = app.open(Some(&project), cx).await;
    let workbench = window.workbench(cx);
    let file = project.join(".env");
    let path = file.to_string_lossy().into_owned();

    window.update(cx, |window, cx| workbench.update(cx, |workbench, cx| open_file(workbench, OpenFile::new(&path), window, cx)));
    window.wait_until(cx, "file loaded", |_, cx| active_file(workbench.read(cx), cx).is_some_and(|(_, buffer, _)| buffer.read(cx).is_ready())).await;
    let (_, buffer, state) = cx.update(|cx| active_file(workbench.read(cx), cx).unwrap());
    window.update(cx, |window, cx| {
        window.render_frame(cx);
        window.input("B=2\n", cx);
    });
    cx.run_until_parked();
    assert!(cx.update(|cx| buffer.read(cx).is_dirty()));

    // Another program rewrites the file; Ctrl+S asks, and Cancel writes nothing.
    std::fs::write(&file, "A=1\nFROM_SCRIPT=1\n").unwrap();
    assert!(window.run_command(cx, "file.save"));
    wait_for_element(&window, "choice-overwrite", cx);
    click_element(&window, "choice-cancel", cx);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "A=1\nFROM_SCRIPT=1\n");
    assert!(cx.update(|cx| buffer.read(cx).is_dirty() && buffer.read(cx).has_conflict()));
    assert!(has_element(&window, "file-conflict-overwrite", cx), "the banner offers the choice again");

    // Overwrite from the banner writes this version.
    click_element(&window, "file-conflict-overwrite", cx);
    window.wait_until(cx, "overwritten", |_, cx| !buffer.read(cx).is_dirty()).await;
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "B=2\nA=1\n");
    assert!(!cx.update(|cx| buffer.read(cx).has_conflict()));

    // Saving again right away is not mistaken for a change from outside.
    window.update(cx, |window, cx| window.input("C=3\n", cx));
    cx.run_until_parked();
    assert!(window.run_command(cx, "file.save"));
    window.wait_until(cx, "saved", |_, cx| !buffer.read(cx).is_dirty()).await;
    assert!(!has_element(&window, "choice-overwrite", cx));
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "B=2\nC=3\nA=1\n");

    // Reload takes the other program's version and drops the unsaved edit.
    window.update(cx, |window, cx| window.input("D=4\n", cx));
    cx.run_until_parked();
    std::fs::write(&file, "FROM_SCRIPT=2\n").unwrap();
    assert!(window.run_command(cx, "file.save"));
    wait_for_element(&window, "choice-reload", cx);
    click_element(&window, "choice-reload", cx);
    window.wait_until(cx, "reloaded", |_, cx| state.read(cx).value().as_ref() == "FROM_SCRIPT=2\n").await;
    assert!(!cx.update(|cx| buffer.read(cx).is_dirty() || buffer.read(cx).has_conflict()));
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "FROM_SCRIPT=2\n");
}

/// Opens `name` (with `content`) in a new project and returns the window, the editor state, and a key-press helper.
async fn open_single(app: &TestApp, name: &str, content: &str, cx: &mut TestAppContext) -> (TestWindow, gpui_kit::Entity<gpui_kit::component::input::EditorState>) {
    let project = app.project(&[(name, content)]);
    let window = app.open(Some(&project), cx).await;
    let workbench = window.workbench(cx);
    let path = project.join(name).to_string_lossy().into_owned();
    window.update(cx, |window, cx| workbench.update(cx, |workbench, cx| open_file(workbench, OpenFile::new(&path), window, cx)));
    window.wait_until(cx, "file loaded", |_, cx| active_file(workbench.read(cx), cx).is_some_and(|(_, buffer, _)| buffer.read(cx).is_ready())).await;
    let (_, _, state) = cx.update(|cx| active_file(workbench.read(cx), cx).unwrap());
    (window, state)
}

fn press(window: &TestWindow, cx: &mut TestAppContext, key: &str) {
    window.update(cx, |window, cx| {
        window.render_frame(cx);
        window.press(key, cx);
    });
    cx.run_until_parked();
}

fn typed(window: &TestWindow, cx: &mut TestAppContext, text: &str) {
    window.update(cx, |window, cx| {
        window.render_frame(cx);
        window.input(text, cx);
    });
    cx.run_until_parked();
}

#[gpui_kit::test]
async fn ctrl_slash_toggles_line_comments_and_undo_restores_in_one_step(cx: &mut TestAppContext) {
    let app = TestApp::new(cx);
    let (window, state) = open_single(&app, "main.rs", "fn main() {\n    run();\n}\n", cx).await;
    let text = |cx: &mut TestAppContext| cx.update(|cx| state.read(cx).value().to_string());
    // The cursor is at the start of the first line.
    press(&window, cx, "secondary-/");
    assert_eq!(text(cx), "// fn main() {\n    run();\n}\n");
    press(&window, cx, "secondary-/");
    assert_eq!(text(cx), "fn main() {\n    run();\n}\n", "toggling again removes the comment");
    press(&window, cx, "secondary-/");
    press(&window, cx, "secondary-z");
    assert_eq!(text(cx), "fn main() {\n    run();\n}\n", "one undo step per toggle");

    // Shift+Alt+A on an empty selection inserts an empty block comment with the cursor inside.
    press(&window, cx, "shift-alt-a");
    typed(&window, cx, "x");
    assert_eq!(text(cx), "/* x */fn main() {\n    run();\n}\n");
}

#[gpui_kit::test]
async fn copy_and_delete_line_commands(cx: &mut TestAppContext) {
    let app = TestApp::new(cx);
    let (window, state) = open_single(&app, "list.txt", "one\ntwo\n", cx).await;
    let text = |cx: &mut TestAppContext| cx.update(|cx| state.read(cx).value().to_string());
    assert!(window.run_command(cx, "editor.copyLinesDown"));
    cx.run_until_parked();
    assert_eq!(text(cx), "one\none\ntwo\n");
    typed(&window, cx, "x");
    assert_eq!(text(cx), "one\nxone\ntwo\n", "the cursor moved to the copy below");
    press(&window, cx, "secondary-shift-k");
    assert_eq!(text(cx), "one\ntwo\n");
}

#[gpui_kit::test]
async fn ctrl_d_adds_the_next_occurrence_and_ctrl_shift_l_selects_all(cx: &mut TestAppContext) {
    let app = TestApp::new(cx);
    let (window, state) = open_single(&app, "a.txt", "foo bar foo foobar foo\n", cx).await;
    let text = |cx: &mut TestAppContext| cx.update(|cx| state.read(cx).value().to_string());
    // First press selects the word under the cursor, the next two add the other whole-word "foo"s.
    press(&window, cx, "secondary-d");
    assert_eq!(cx.update(|cx| state.read(cx).selected_range()), 0..3);
    press(&window, cx, "secondary-d");
    press(&window, cx, "secondary-d");
    typed(&window, cx, "x");
    assert_eq!(text(cx), "x bar x foobar x\n", "three cursors typed at once; foobar is not a whole-word match");

    press(&window, cx, "secondary-z");
    // Ctrl+Shift+L from a cursor: every whole-word occurrence of the word under it.
    cx.update(|cx| state.update(cx, |state, cx| state.set_selected_range(9..9, cx)));
    press(&window, cx, "secondary-shift-l");
    typed(&window, cx, "y");
    assert_eq!(text(cx), "y bar y foobar y\n");
    // From a selection: the selected text anywhere, also inside other words (as in VS Code).
    press(&window, cx, "secondary-z");
    cx.update(|cx| state.update(cx, |state, cx| state.set_selected_range(8..11, cx)));
    press(&window, cx, "secondary-shift-l");
    typed(&window, cx, "y");
    assert_eq!(text(cx), "y bar y ybar y\n");
}

/// Waits until an element exists (e.g. a quick pick's input or first item), rendering meanwhile.
async fn wait_for_pick_element(window: &TestWindow, cx: &mut TestAppContext, id: impl Into<gpui_kit::ElementId> + Clone) {
    for _ in 0..300 {
        let found = window.update(cx, |window, cx| {
            window.render_frame(cx);
            window.try_find(id.clone()).is_some()
        });
        if found {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
        cx.run_until_parked();
    }
    panic!("element never appeared");
}

/// Go to Symbol in Editor without a language server: the outline comes from the file's text; moving through
/// the list previews each symbol, Enter goes there, Escape returns to where the cursor was.
#[gpui_kit::test]
async fn go_to_symbol_in_editor_without_a_language_server(cx: &mut TestAppContext) {
    let app = TestApp::new(cx);
    let project = app.project(&[("lib.rs", "struct Point {}\n\nfn helper() {}\n\nfn main() {\n    helper();\n}\n")]);
    let window = app.open(Some(&project), cx).await;
    let workbench = window.workbench(cx);
    let path = project.join("lib.rs").to_string_lossy().into_owned();
    window.update(cx, |window, cx| workbench.update(cx, |workbench, cx| open_file(workbench, OpenFile::new(&path), window, cx)));
    window.wait_until(cx, "file loaded", |_, cx| active_file(workbench.read(cx), cx).is_some_and(|(_, buffer, _)| buffer.read(cx).is_ready())).await;
    let (view, _, _) = cx.update(|cx| active_file(workbench.read(cx), cx).unwrap());
    let line = |cx: &mut TestAppContext| cx.update(|cx| view.read(cx).cursor_info(cx).0);

    press(&window, cx, "secondary-shift-o");
    wait_for_pick_element(&window, cx, "quick-pick-input").await;
    press(&window, cx, "down");
    assert_eq!(line(cx), 3, "moving to the second symbol previews it");
    press(&window, cx, "escape");
    assert_eq!(line(cx), 1, "Escape returns to where the cursor was");

    press(&window, cx, "secondary-shift-o");
    wait_for_pick_element(&window, cx, "quick-pick-input").await;
    typed(&window, cx, "main");
    press(&window, cx, "enter");
    assert_eq!(cx.update(|cx| view.read(cx).cursor_info(cx)).0, 5);
}

/// Go to Symbol in Workspace without a language server: a project text search for definitions.
#[gpui_kit::test]
async fn go_to_symbol_in_workspace_without_a_language_server(cx: &mut TestAppContext) {
    let app = TestApp::new(cx);
    let project = app.project(&[("main.rs", "fn main() {}\n"), ("src/util.rs", "// helpers\npub fn compute_total() {}\n")]);
    let window = app.open(Some(&project), cx).await;
    let workbench = window.workbench(cx);

    assert!(window.run_command(cx, "workbench.gotoSymbol"));
    wait_for_pick_element(&window, cx, "quick-pick-input").await;
    typed(&window, cx, "total");
    wait_for_pick_element(&window, cx, ("quick-pick-item", 0usize)).await;
    press(&window, cx, "enter");
    window
        .wait_until(cx, "util.rs open at the definition", |_, cx| {
            active_file(workbench.read(cx), cx).is_some_and(|(view, buffer, _)| buffer.read(cx).path().ends_with("util.rs") && buffer.read(cx).is_ready() && view.read(cx).cursor_info(cx).0 == 2)
        })
        .await;
}

/// `.editorconfig`: indentation per file type, and trailing whitespace / final newline on save.
#[gpui_kit::test]
async fn editorconfig_sets_indentation_and_cleans_whitespace_on_save(cx: &mut TestAppContext) {
    let app = TestApp::new(cx);
    let project = app.project(&[
        (".editorconfig", "root = true\n[*]\ntrim_trailing_whitespace = true\ninsert_final_newline = true\n[*.go]\nindent_style = tab\n[*.py]\nindent_style = space\nindent_size = 2\n"),
        ("main.go", "x\n"),
        ("app.py", "y\n"),
        ("notes.txt", "a  \nb"),
    ]);
    let window = app.open(Some(&project), cx).await;
    let workbench = window.workbench(cx);
    let open = |name: &str, window: &TestWindow, cx: &mut TestAppContext| {
        let path = project.join(name).to_string_lossy().into_owned();
        window.update(cx, |window, cx| workbench.update(cx, |w, cx| open_file(w, OpenFile::new(&path), window, cx)));
    };
    for (name, expected) in [("main.go", "\tx\n"), ("app.py", "  y\n")] {
        open(name, &window, cx);
        window
            .wait_until(cx, "loaded with its .editorconfig", |_, cx| {
                active_file(workbench.read(cx), cx).is_some_and(|(_, b, _)| b.read(cx).path().ends_with(name) && b.read(cx).is_ready() && b.read(cx).editorconfig().indent_with_tabs.is_some())
            })
            .await;
        press(&window, cx, "tab");
        let state = cx.update(|cx| active_file(workbench.read(cx), cx).unwrap().2);
        assert_eq!(cx.update(|cx| state.read(cx).value().to_string()), expected, "{name}");
    }

    open("notes.txt", &window, cx);
    window
        .wait_until(cx, "notes.txt loaded", |_, cx| active_file(workbench.read(cx), cx).is_some_and(|(_, b, _)| b.read(cx).path().ends_with("notes.txt") && b.read(cx).is_ready() && b.read(cx).editorconfig().trim_trailing_whitespace.is_some()))
        .await;
    typed(&window, cx, "x");
    assert!(window.run_command(cx, "file.save"));
    let notes = project.join("notes.txt");
    window.wait_until(cx, "saved clean", move |_, _| std::fs::read_to_string(&notes).is_ok_and(|text| text == "xa\nb\n")).await;
}

/// Picks an item of the open quick pick by typing part of its label, then Enter.
async fn pick_item(window: &TestWindow, cx: &mut TestAppContext, text: &str) {
    wait_for_pick_element(window, cx, "quick-pick-input").await;
    typed(window, cx, text);
    press(window, cx, "enter");
}

/// The status bar's line ending and encoding open Change End of Line Sequence and Change File Encoding.
#[gpui_kit::test]
async fn change_end_of_line_and_encoding(cx: &mut TestAppContext) {
    let app = TestApp::new(cx);
    let project = app.project(&[("a.txt", "é\nb\n")]);
    let window = app.open(Some(&project), cx).await;
    let workbench = window.workbench(cx);
    let path = project.join("a.txt").to_string_lossy().into_owned();
    window.update(cx, |window, cx| workbench.update(cx, |w, cx| open_file(w, OpenFile::new(&path), window, cx)));
    window.wait_until(cx, "loaded", |_, cx| active_file(workbench.read(cx), cx).is_some_and(|(_, b, _)| b.read(cx).is_ready())).await;
    let buffer = cx.update(|cx| active_file(workbench.read(cx), cx).unwrap().1);
    let file = project.join("a.txt");

    wait_for_pick_element(&window, cx, "status-eol").await;
    window.update(cx, |window, cx| {
        window.render_frame(cx);
        window.click("status-eol", cx);
    });
    pick_item(&window, cx, "CRLF").await;
    assert!(cx.update(|cx| buffer.read(cx).is_dirty()), "a new line ending is an unsaved change");
    assert!(window.run_command(cx, "file.save"));
    let crlf = file.clone();
    window.wait_until(cx, "saved with CRLF", move |_, _| std::fs::read(&crlf).is_ok_and(|bytes| bytes == "é\r\nb\r\n".as_bytes())).await;

    assert!(window.run_command(cx, "editor.changeEncoding"));
    pick_item(&window, cx, "Save with").await;
    pick_item(&window, cx, "Western").await;
    let western = file.clone();
    window.wait_until(cx, "saved as windows-1252", move |_, _| std::fs::read(&western).is_ok_and(|bytes| bytes == b"\xe9\r\nb\r\n")).await;

    // Reopen as UTF-8: the windows-1252 byte is not valid UTF-8 and shows as a replacement character.
    assert!(window.run_command(cx, "editor.changeEncoding"));
    pick_item(&window, cx, "Reopen").await;
    pick_item(&window, cx, "UTF-8").await;
    window.wait_until(cx, "reopened as UTF-8", |_, cx| buffer.read(cx).encoding() == "UTF-8" && buffer.read(cx).text(cx).is_some_and(|t| t.to_string() == "\u{fffd}\nb\n")).await;
    assert!(!cx.update(|cx| buffer.read(cx).is_dirty()));
}

/// Stands in for the Explorer (another crate), whose sidebar view the Outline section sits under.
struct FakeExplorer;

impl gpui_kit::Render for FakeExplorer {
    fn render(&mut self, _: &mut gpui_kit::Window, _: &mut gpui_kit::Context<Self>) -> impl gpui_kit::IntoElement {
        gpui_kit::div()
    }
}

/// The breadcrumbs above the editor show the path and the symbols that contain the cursor; the Outline, a
/// section under the Explorer, lists the file's symbols as a tree and a click moves the cursor. Without a
/// language server both come from the text patterns.
#[gpui_kit::test]
async fn breadcrumbs_and_outline_follow_the_cursor_without_a_language_server(cx: &mut TestAppContext) {
    let app = TestApp::new(cx);
    let text = "class Shop:\n    def buy(self):\n        pass\n\n    def sell(self):\n        pass\n\ndef main():\n    pass\n";
    let project = app.project(&[("src/shop.py", text)]);
    let window = app.open(Some(&project), cx).await;
    let workbench = window.workbench(cx);
    let path = project.join("src/shop.py").to_string_lossy().into_owned();
    window.update(cx, |window, cx| workbench.update(cx, |workbench, cx| open_file(workbench, OpenFile::new(&path), window, cx)));
    window.wait_until(cx, "file loaded", |_, cx| active_file(workbench.read(cx), cx).is_some_and(|(_, buffer, _)| buffer.read(cx).is_ready())).await;
    let (view, _, state) = cx.update(|cx| active_file(workbench.read(cx), cx).unwrap());
    let chain = |cx: &gpui_kit::App| view.read(cx).breadcrumb_symbols(cx).into_iter().map(|(name, _, _)| name).collect::<Vec<_>>();
    window.wait_until(cx, "symbols read", |_, cx| chain(cx) == ["Shop"]).await;

    // The cursor inside `sell`.
    let inside_sell = text.find("    def sell").unwrap() + 8;
    cx.update(|cx| state.update(cx, |state, cx| state.set_selected_range(inside_sell..inside_sell, cx)));
    window.wait_until(cx, "breadcrumb follows the cursor", |_, cx| chain(cx) == ["Shop", "sell"]).await;
    for id in ["breadcrumbs", "breadcrumb-path-0", "breadcrumb-path-1", "breadcrumb-symbol-1"] {
        let shown = window.update(cx, |window, cx| {
            window.render_frame(cx);
            window.try_find(id).is_some()
        });
        assert!(shown, "{id} is shown");
    }

    // The Outline is a section under the Explorer, collapsed at first: only its header shows.
    cx.update(|cx| {
        workbench.update(cx, |w, cx| {
            w.register_sidebar(oncode_ui::workbench::SidebarView::new("explorer", "Explorer", oncode_ui::Lucide::Files, 10, |_, _, cx| {
                use gpui_kit::AppContext as _;
                cx.new(|_| FakeExplorer).into()
            }));
            w.show_sidebar("explorer", cx);
        })
    });
    cx.run_until_parked();
    let (header, rows) = window.update(cx, |window, cx| {
        window.render_frame(cx);
        (window.try_find("sidebar-section-outline").is_some(), window.try_find("outline-row-0").is_some())
    });
    assert!(header && !rows, "collapsed: the header without the symbols");

    // Focus on Outline View expands it: the class with its methods, then main; a click on main moves the cursor there.
    assert!(window.run_command(cx, "outline.focus"));
    cx.run_until_parked();
    for index in 0..4usize {
        let shown = window.update(cx, |window, cx| {
            window.render_frame(cx);
            window.try_find(gpui_kit::SharedString::from(format!("outline-row-{index}"))).is_some()
        });
        assert!(shown, "outline row {index} is shown");
    }
    window.update(cx, |window, cx| {
        window.render_frame(cx);
        window.click(gpui_kit::SharedString::from("outline-row-3"), cx);
    });
    cx.run_until_parked();
    assert_eq!(cx.update(|cx| view.read(cx).cursor_info(cx)).0, 8, "the cursor is on main");

    // Collapsing the class hides its methods.
    window.update(cx, |window, cx| {
        window.render_frame(cx);
        window.click(gpui_kit::SharedString::from("outline-toggle-0"), cx);
    });
    cx.run_until_parked();
    let hidden = window.update(cx, |window, cx| {
        window.render_frame(cx);
        window.try_find(gpui_kit::SharedString::from("outline-row-1")).is_none() && window.try_find(gpui_kit::SharedString::from("outline-row-3")).is_some()
    });
    assert!(hidden, "the methods are hidden, main is still shown");

    // Clicking the header collapses the section again; the choice is remembered for the next session.
    window.update(cx, |window, cx| {
        window.render_frame(cx);
        window.click("sidebar-section-outline", cx);
    });
    cx.run_until_parked();
    let rows = window.update(cx, |window, cx| {
        window.render_frame(cx);
        window.try_find("outline-row-0").is_some()
    });
    assert!(!rows, "collapsed again");
    window.wait_until(cx, "the collapsed section is stored", |_, _| app.core.store.sidebar_section_expanded("outline") == Some(false)).await;
}

/// The minimap at the right of the editor: the file's lines in their syntax colors; a click scrolls the
/// editor there, the mouse wheel and dragging the slider scroll it, and Toggle Minimap turns it off.
#[gpui_kit::test]
async fn the_minimap_shows_the_file_and_scrolls_the_editor(cx: &mut TestAppContext) {
    use gpui_kit::{point, px, ScrollDelta};
    let app = TestApp::new(cx);
    let text: String = (0..600).map(|i| format!("fn item_{i}() {{ let value = {i}; }}\n")).collect();
    let project = app.project(&[("src/long.rs", text.as_str())]);
    let window = app.open(Some(&project), cx).await;
    let workbench = window.workbench(cx);
    let path = project.join("src/long.rs").to_string_lossy().into_owned();
    window.update(cx, |window, cx| workbench.update(cx, |workbench, cx| open_file(workbench, OpenFile::new(&path), window, cx)));
    window.wait_until(cx, "file loaded", |_, cx| active_file(workbench.read(cx), cx).is_some_and(|(_, buffer, _)| buffer.read(cx).is_ready())).await;
    let (view, _, state) = cx.update(|cx| active_file(workbench.read(cx), cx).unwrap());
    window.wait_until(cx, "minimap laid out", |_, cx| view.read(cx).minimap_lines().is_some_and(|lines| lines.len() > 600)).await;

    // `fn` and `let` are drawn in another color than the names.
    let lines = cx.update(|cx| view.read(cx).minimap_lines().unwrap());
    let first = &lines[0];
    assert!(first.len() >= 3 && first.iter().any(|run| run.color != first[0].color), "{first:?}");

    let scroll = |window: &TestWindow, cx: &mut TestAppContext| {
        window.update(cx, |window, cx| window.render_frame(cx));
        cx.update(|cx| -f32::from(state.read(cx).scroll_offset().y))
    };
    assert_eq!(scroll(&window, cx), 0.);

    // A click near the bottom of the minimap scrolls far down.
    let height = window.update(cx, |window, cx| {
        window.render_frame(cx);
        window.find("editor-minimap").bounds().size.height
    });
    window.update(cx, |window, cx| window.click_at("editor-minimap", point(px(50.), height - px(5.)), cx));
    let after_click = scroll(&window, cx);
    assert!(after_click > 5000., "scrolled near the end: {after_click}");

    // The mouse wheel over the minimap scrolls the editor.
    window.update(cx, |window, cx| window.scroll("editor-minimap", ScrollDelta::Pixels(point(px(0.), px(400.))), cx));
    let after_wheel = scroll(&window, cx);
    assert!((after_click - after_wheel - 400.).abs() < 1., "400 px up: {after_click} → {after_wheel}");

    // Dragging the slider to the top scrolls back to the start.
    let minimap = window.update(cx, |window, cx| {
        window.render_frame(cx);
        window.find("editor-minimap").bounds()
    });
    window.update(cx, |window, cx| window.drag(point(minimap.origin.x + px(50.), minimap.bottom() - px(10.)), point(minimap.origin.x + px(50.), minimap.origin.y), cx));
    assert_eq!(scroll(&window, cx), 0., "back at the top");

    // Toggle Minimap turns it off (a user setting).
    assert!(window.run_command(cx, "editor.toggleMinimap"));
    window.wait_until(cx, "setting changed", |_, cx| !workbench.read(cx).settings().editor.minimap).await;
    let shown = window.update(cx, |window, cx| {
        window.render_frame(cx);
        window.try_find("editor-minimap").is_some()
    });
    assert!(!shown, "the minimap is gone");
    assert!(!app.core.user_settings().editor.minimap, "saved in the settings");
}
