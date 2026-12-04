//! Quick Open with modes, as in VS Code: one box for files, commands, lines and symbols, chosen by what is typed
//! first. Deleting the prefix goes back to the files; typing another one switches.
//!
//! | Typed first | Mode | Opened with |
//! |---|---|---|
//! | (nothing) | Go to File; `name:12` opens it at line 12 | `Mod+P`, the title bar's search box |
//! | `>` | Show and Run Commands | `Mod+Shift+P`, `F1` |
//! | `@` | Go to Symbol in Editor | `Mod+Shift+O` |
//! | `:` | Go to Line in the active file | `Mod+G` |
//! | `#` | Go to Symbol in Workspace | `Mod+T` |
//! | `?` | The list of these | |
//!
//! Features add modes with [`register`]; each one builds its list for the window the first time it is used.

use std::rc::Rc;

use gpui_kit::{App, Global, Task, Window};
use serde_json::Value;

use crate::editor::{open_file, OpenFile};
use crate::quick_pick::{quick_pick_with_modes, OnPick, PickItem, PickMode, QuickPickOptions};
use crate::model::OpenOptions;
use crate::workbench::Workbench;
use crate::{commands, keys, spawn_core};

/// What the box says before anything is typed (Go to File).
pub const FILE_PLACEHOLDER: &str = "Search files by name (add :line to go to a line, or type > for commands, ? for help)";

/// The prefix of the help mode.
pub const HELP_PREFIX: &str = "?";

/// One mode of Quick Open.
#[derive(Clone)]
pub struct QuickAccessMode {
    /// What the typed text starts with; `""` for Go to File.
    pub prefix: &'static str,
    /// What it does, for the `?` list (e.g. "Show and Run Commands").
    pub description: &'static str,
    /// Builds the mode for a window: its list (for the text after the prefix) and what picking does.
    pub build: Rc<dyn Fn(&mut Window, &mut App) -> (QuickPickOptions, OnPick)>,
}

impl QuickAccessMode {
    pub fn new(prefix: &'static str, description: &'static str, build: impl Fn(&mut Window, &mut App) -> (QuickPickOptions, OnPick) + 'static) -> Self {
        Self { prefix, description, build: Rc::new(build) }
    }
}

#[derive(Default)]
struct Modes(Vec<QuickAccessMode>);

impl Global for Modes {}

/// Adds a mode (or replaces the one with the same prefix). The `?` list shows them in the order they were added.
pub fn register(mode: QuickAccessMode, cx: &mut App) {
    let modes = &mut cx.default_global::<Modes>().0;
    match modes.iter_mut().find(|existing| existing.prefix == mode.prefix) {
        Some(existing) => *existing = mode,
        None => modes.push(mode),
    }
}

/// Opens Quick Open with `text` already typed: `""` for files, `">"` for commands, and so on.
pub fn open(text: &str, window: &mut Window, cx: &mut App) {
    let registered = cx.try_global::<Modes>().map(|modes| modes.0.clone()).unwrap_or_default();
    // The mode without a prefix comes first: it is the one used when no prefix matches.
    let mut modes: Vec<PickMode> = registered.iter().filter(|mode| mode.prefix.is_empty()).chain(registered.iter().filter(|mode| !mode.prefix.is_empty())).map(|mode| PickMode { prefix: mode.prefix, build: mode.build.clone() }).collect();
    let list: Vec<(&'static str, &'static str)> = registered.iter().map(|mode| (mode.prefix, mode.description)).collect();
    modes.push(PickMode::new(HELP_PREFIX, move |_, _| help(&list)));
    quick_pick_with_modes(modes, text, window, cx);
}

/// Nothing happens when this is picked (or nothing is).
fn ignore() -> OnPick {
    Rc::new(|_, _, _| {})
}

/// A mode that only shows `message`, e.g. when it needs an open file.
pub fn message_mode(message: impl Into<gpui_kit::SharedString>) -> (QuickPickOptions, OnPick) {
    (QuickPickOptions::new("", vec![PickItem::message(message)]), ignore())
}

/// `?`: the modes; picking one types its prefix.
fn help(modes: &[(&'static str, &'static str)]) -> (QuickPickOptions, OnPick) {
    let items = modes
        .iter()
        .chain(std::iter::once(&(HELP_PREFIX, "Help")))
        .map(|(prefix, description)| PickItem::new(if prefix.is_empty() { "…" } else { prefix }, *prefix).description(*description).query(*prefix))
        .collect();
    (QuickPickOptions::new("Type ? for help", items), ignore())
}

/// Registers the modes of the application itself: files, commands. The editor adds `:`, `@` and `#`.
pub(crate) fn install(cx: &mut App) {
    register(QuickAccessMode::new("", "Go to File", file_mode), cx);
    register(QuickAccessMode::new(">", "Show and Run Commands", command_mode), cx);
}

/// `main.rs:12` and `main.rs:12:5`: what to search for, and the line (and column, from 1) to open the file at.
pub fn file_and_line(query: &str) -> (&str, Option<(u32, u32)>) {
    let number = |text: &str| text.parse::<u32>().ok().filter(|n| *n > 0);
    let Some((rest, last)) = query.rsplit_once(':') else { return (query, None) };
    if rest.is_empty() {
        return (query, None);
    }
    match number(last) {
        Some(n) => match rest.rsplit_once(':').and_then(|(name, line)| number(line).map(|line| (name, line))) {
            Some((name, line)) if !name.is_empty() => (name, Some((line, n))),
            _ => (rest, Some((n, 1))),
        },
        // Typing in progress: `main.rs:`.
        None if last.is_empty() => (rest, None),
        None => (query, None),
    }
}

/// Go to File: the project's files whose path matches what is typed.
fn file_mode(window: &mut Window, cx: &mut App) -> (QuickPickOptions, OnPick) {
    let Some(workbench) = Workbench::for_window(window, cx) else { return message_mode("No window.") };
    let env = workbench.read(cx).env().clone();
    let Some(root) = env.root.clone() else { return message_mode("Open a folder to search its files. Type > for commands, or ? for help.") };
    let (core, label) = (env.core.clone(), env.window.clone());
    let search = move |query: String, cx: &mut App| -> Task<Vec<PickItem>> {
        let (core, label) = (core.clone(), label.clone());
        spawn_core(cx, async move {
            let (name, line) = file_and_line(&query);
            let results = oncode_core::api::fs::quick_open(&core, &label, name.to_string(), 60).await.unwrap_or_default();
            results
                .into_iter()
                .map(|result| {
                    let (folder, name) = match result.path.rsplit_once('/') {
                        Some((folder, name)) => (folder.to_string(), name.to_string()),
                        None => (String::new(), result.path.clone()),
                    };
                    let image = crate::file_icons::file_icon_path(&name);
                    let value = match line {
                        Some((line, column)) => format!("{}\u{0}{line}:{column}", result.path),
                        None => result.path.clone(),
                    };
                    let item = PickItem::new(name, value).description(folder).image(image);
                    match line {
                        Some((line, _)) => item.hint(format!("line {line}")),
                        None => item,
                    }
                })
                .collect()
        })
    };
    let options = QuickPickOptions::with_search(FILE_PLACEHOLDER, search).empty_text("No matching files");
    let weak = workbench.downgrade();
    let on_pick: OnPick = Rc::new(move |item, window, cx| {
        let Some(item) = item else { return };
        let (relative, line) = match item.value.split_once('\u{0}') {
            Some((relative, position)) => (relative.to_string(), position.split_once(':').and_then(|(l, c)| Some((l.parse::<u32>().ok()?, c.parse::<u32>().ok()?)))),
            None => (item.value.clone(), None),
        };
        let path = root.join(&relative).to_string_lossy().into_owned();
        let _ = weak.update(cx, |workbench, cx| match line {
            Some((line, column)) => open_file(workbench, OpenFile::new(&path).at(line, column.saturating_sub(1), None), window, cx),
            None => {
                workbench.open_tab(crate::shell::file_tab(&path), OpenOptions::default(), window, cx);
            }
        });
    });
    (options, on_pick)
}

/// Show and Run Commands: the commands that apply now, with their shortcuts.
fn command_mode(window: &mut Window, cx: &mut App) -> (QuickPickOptions, OnPick) {
    let mut items: Vec<PickItem> = commands::all(window, cx)
        .into_iter()
        .filter(|c| !c.hidden && c.when.as_ref().is_none_or(|when| when(window, cx)))
        .map(|c| {
            let item = PickItem::new(c.label(), c.id.to_string());
            match commands::keybindings_for(&c, cx).first() {
                Some(binding) => item.hint(keys::format_keybinding(binding)),
                None => item,
            }
        })
        .collect();
    items.sort_by(|a, b| a.label.cmp(&b.label));
    let on_pick: OnPick = Rc::new(|item, window, cx| {
        if let Some(item) = item {
            commands::execute_now(&item.value, &Value::Null, window, cx);
        }
    });
    (QuickPickOptions::new("Type a command", items).empty_text("No matching commands"), on_pick)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_after_the_file_name_is_split_off() {
        assert_eq!(file_and_line("main.rs"), ("main.rs", None));
        assert_eq!(file_and_line("main.rs:12"), ("main.rs", Some((12, 1))));
        assert_eq!(file_and_line("src/main.rs:12:5"), ("src/main.rs", Some((12, 5))));
        assert_eq!(file_and_line("main.rs:"), ("main.rs", None), "still typing");
        assert_eq!(file_and_line("main.rs:x"), ("main.rs:x", None));
        assert_eq!(file_and_line(":12"), (":12", None));
        assert_eq!(file_and_line("main.rs:0"), ("main.rs:0", None));
    }
}
