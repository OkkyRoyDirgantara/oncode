//! The editor's right-click menu: language, editing, and Git commands, in VS Code's order.
//!
//! Like the title-bar menus (`menubar.rs`) it is a static list of command ids. An id that is not
//! registered in this window is left out (Git items outside a trusted repository, SFTP items without a
//! configuration), and one whose `when` is false is shown disabled. Other crates add items just by
//! registering the command. Right-clicking outside the selection first moves the cursor there (the
//! editor component does that), so commands that act on the cursor act on the clicked line.

use gpui_kit::component::input::{Copy, Cut, EditorState, Paste};
use gpui_kit::component::native_menu::NativeMenu;
use gpui_kit::{Action, App, Entity, SharedString, Window};

use crate::app_menu::MenuCommand;
use crate::commands;

/// The component's own clipboard actions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Edit {
    Cut,
    Copy,
    Paste,
}

#[derive(Debug, Clone, Copy)]
pub enum Item {
    /// A command; `label` replaces the command's title where the menu uses a shorter one.
    Command { id: &'static str, label: Option<&'static str> },
    Edit(Edit),
    Separator,
    Submenu(&'static str, &'static [Item]),
}

const fn command(id: &'static str) -> Item {
    Item::Command { id, label: None }
}

const fn labeled(id: &'static str, label: &'static str) -> Item {
    Item::Command { id, label: Some(label) }
}

/// The menu, top to bottom.
pub const ITEMS: &[Item] = &[
    command("editor.goToDefinition"),
    command("editor.findReferences"),
    labeled("editor.rename", "Rename Symbol"),
    command("editor.showCodeActions"),
    Item::Separator,
    command("editor.gotoSymbol"),
    labeled("editor.format", "Format Document"),
    labeled("editor.selectHighlights", "Change All Occurrences"),
    Item::Separator,
    Item::Edit(Edit::Cut),
    Item::Edit(Edit::Copy),
    Item::Edit(Edit::Paste),
    Item::Separator,
    command("editor.toggleLineComment"),
    command("editor.toggleBlockComment"),
    Item::Separator,
    Item::Submenu(
        "Git",
        &[
            labeled("git.openChanges", "Open Changes"),
            command("git.toggleBlame"),
            labeled("git.lineHistory", "Line History"),
            labeled("git.fileHistoryActive", "File History"),
            Item::Separator,
            command("git.openFileOnRemote"),
            command("git.copyPermalink"),
        ],
    ),
    Item::Submenu("SFTP", &[labeled("sftp.upload", "Upload"), labeled("sftp.download", "Download"), labeled("sftp.diffWithRemote", "Diff with Remote")]),
    Item::Separator,
    labeled("workbench.commandPalette", "Command Palette…"),
];

/// One line of the menu as shown.
#[derive(Debug, Clone, PartialEq)]
pub enum Entry {
    Command { id: &'static str, label: SharedString, enabled: bool },
    Edit { edit: Edit, enabled: bool },
    Separator,
    Submenu { label: &'static str, entries: Vec<Entry> },
}

/// What the menu needs to know about the window and the editor.
pub struct Context<'a> {
    /// A registered command's title and whether it can run now; `None` when it is not registered.
    pub command: &'a dyn Fn(&str) -> Option<(SharedString, bool)>,
    /// Text is selected (Cut and Copy).
    pub has_selection: bool,
    /// The text can be changed (Cut and Paste).
    pub editable: bool,
}

/// The entries of `items`: unregistered commands are dropped, empty submenus too, and separators never
/// lead, trail, or follow each other.
pub fn entries(items: &[Item], context: &Context) -> Vec<Entry> {
    let mut out: Vec<Entry> = Vec::new();
    for item in items {
        let entry = match *item {
            Item::Command { id, label } => match (context.command)(id) {
                Some((title, enabled)) => Entry::Command { id, label: label.map_or(title, SharedString::from), enabled },
                None => continue,
            },
            Item::Edit(edit) => {
                let enabled = match edit {
                    Edit::Cut => context.editable && context.has_selection,
                    Edit::Copy => context.has_selection,
                    Edit::Paste => context.editable,
                };
                Entry::Edit { edit, enabled }
            }
            Item::Separator => {
                if !out.is_empty() && out.last() != Some(&Entry::Separator) {
                    out.push(Entry::Separator);
                }
                continue;
            }
            Item::Submenu(label, items) => {
                let entries = entries(items, context);
                if entries.is_empty() {
                    continue;
                }
                Entry::Submenu { label, entries }
            }
        };
        out.push(entry);
    }
    if out.last() == Some(&Entry::Separator) {
        out.pop();
    }
    out
}

fn edit_label(edit: Edit) -> &'static str {
    match edit {
        Edit::Cut => "Cut",
        Edit::Copy => "Copy",
        Edit::Paste => "Paste",
    }
}

fn to_native(entries: Vec<Entry>, mut menu: NativeMenu) -> NativeMenu {
    for entry in entries {
        menu = match entry {
            Entry::Command { id, label, enabled } => menu.menu_with_disabled(label, !enabled, Box::new(MenuCommand { id: id.into(), key: None })),
            Entry::Edit { edit, enabled } => {
                let action: Box<dyn Action> = match edit {
                    Edit::Cut => Box::new(Cut),
                    Edit::Copy => Box::new(Copy),
                    Edit::Paste => Box::new(Paste),
                };
                menu.menu_with_disabled(edit_label(edit), !enabled, action)
            }
            Entry::Separator => menu.separator(),
            Entry::Submenu { label, entries } => menu.submenu(label, to_native(entries, NativeMenu::new())),
        };
    }
    menu
}

/// Builds the menu for `state` (passed to the `Editor` element's `context_menu`).
pub fn build(state: &Entity<EditorState>, menu: NativeMenu, window: &mut Window, cx: &mut App) -> NativeMenu {
    let capabilities = state.read(cx).context_menu_capabilities();
    let window: &Window = window;
    let lookup = |id: &str| {
        commands::get(id, window, cx).map(|command| {
            let enabled = command.when.as_ref().is_none_or(|when| when(window, cx));
            (command.title.clone(), enabled)
        })
    };
    let context = Context {
        command: &lookup,
        has_selection: capabilities.is_copyable(),
        editable: !capabilities.is_disabled() && !capabilities.is_readonly(),
    };
    to_native(entries(ITEMS, &context), menu)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn labels(entries: &[Entry]) -> Vec<String> {
        entries
            .iter()
            .map(|e| match e {
                Entry::Command { label, enabled, .. } => format!("{label}{}", if *enabled { "" } else { " (disabled)" }),
                Entry::Edit { edit, enabled } => format!("{}{}", edit_label(*edit), if *enabled { "" } else { " (disabled)" }),
                Entry::Separator => "-".into(),
                Entry::Submenu { label, entries } => format!("{label} > {}", labels(entries).join(", ")),
            })
            .collect()
    }

    #[test]
    fn unregistered_commands_are_hidden_and_separators_collapse() {
        // A plain editor outside a repository, without a language server.
        let registered = |id: &str| -> Option<(SharedString, bool)> {
            match id {
                "editor.goToDefinition" => Some(("Go to Definition".into(), true)),
                "editor.findReferences" => Some(("Find References".into(), false)),
                "editor.toggleLineComment" => Some(("Toggle Line Comment".into(), true)),
                "workbench.commandPalette" => Some(("Show All Commands".into(), true)),
                _ => None,
            }
        };
        let context = Context { command: &registered, has_selection: false, editable: true };
        assert_eq!(
            labels(&entries(ITEMS, &context)),
            ["Go to Definition", "Find References (disabled)", "-", "Cut (disabled)", "Copy (disabled)", "Paste", "-", "Toggle Line Comment", "-", "Command Palette…"]
        );
    }

    #[test]
    fn git_items_form_a_submenu_and_read_only_text_cannot_be_cut() {
        let registered = |id: &str| -> Option<(SharedString, bool)> { (id.starts_with("git.") && id != "git.openFileOnRemote").then(|| (SharedString::from(id.to_string()), true)) };
        let context = Context { command: &registered, has_selection: true, editable: false };
        assert_eq!(labels(&entries(ITEMS, &context)), ["Cut (disabled)", "Copy", "Paste (disabled)", "-", "Git > Open Changes, git.toggleBlame, Line History, File History, -, git.copyPermalink"]);
    }
}
