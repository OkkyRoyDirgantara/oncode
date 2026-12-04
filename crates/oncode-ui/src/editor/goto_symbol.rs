//! Go to Symbol in Editor (Ctrl+Shift+O) and Go to Symbol in Workspace (Ctrl+T).
//!
//! Symbols come from registered providers (the language server, registered by `oncode-ui-lsp`) first.
//! When no provider answers, a text-pattern search takes over (`oncode_workspace::outline`): the file's
//! own text for the editor list, and the project search for the workspace list. Those results are
//! labeled as text matches, since they are approximate.

use std::rc::Rc;

use gpui_kit::component::input::EditorState;
use gpui_kit::{App, Entity, Global, Task, WeakEntity, Window};
use oncode_core::api::symbols as symbols_api;

use super::buffer::Buffer;
use super::language::language_for_path;
use super::{open_file, FileView, OpenFile, Reveal};
use crate::quick_pick::{filter_items, quick_pick, OnPick, PickItem, QuickPickOptions};
use crate::workbench::Workbench;
use crate::{overlay, spawn_core};

/// One symbol in a Go to Symbol list.
#[derive(Debug, Clone, PartialEq)]
pub struct SymbolItem {
    pub name: String,
    /// What it is (`function`, `class`, `method`, …), shown next to the name.
    pub kind: String,
    /// The symbol it belongs to (a class for a method), if known.
    pub container: Option<String>,
    pub path: String,
    /// Starts from 1.
    pub line: u32,
    /// Characters, starts from 0.
    pub column: u32,
    /// Nesting depth in the file's outline; 0 at the top.
    pub depth: usize,
    /// The whole symbol (its body too), for finding the symbols that contain the cursor.
    pub extent: SymbolExtent,
}

/// Where a symbol starts and ends in its file, its body included: lines from 1, columns in characters
/// from 0. A symbol found by text patterns only knows its lines (see [`SymbolExtent::lines`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SymbolExtent {
    pub start_line: u32,
    pub start_column: u32,
    pub end_line: u32,
    pub end_column: u32,
}

impl SymbolExtent {
    pub fn new(start: (u32, u32), end: (u32, u32)) -> Self {
        Self { start_line: start.0, start_column: start.1, end_line: end.0, end_column: end.1 }
    }

    /// Only a position is known.
    pub fn at(line: u32, column: u32) -> Self {
        Self::new((line, column), (line, column))
    }

    /// Whole lines `start..=end`.
    pub fn lines(start: u32, end: u32) -> Self {
        Self::new((start, 0), (end, u32::MAX))
    }

    pub fn contains(&self, line: u32, column: u32) -> bool {
        (self.start_line, self.start_column) <= (line, column) && (line, column) <= (self.end_line, self.end_column)
    }
}

/// The symbols that contain a position (line from 1, column in characters), outermost first.
pub fn symbols_at(items: &[SymbolItem], line: u32, column: u32) -> Vec<&SymbolItem> {
    let mut found: Vec<&SymbolItem> = items.iter().filter(|item| item.extent.contains(line, column)).collect();
    // Outer symbols start earlier, or at the same place and end later.
    found.sort_by(|a, b| {
        (a.extent.start_line, a.extent.start_column).cmp(&(b.extent.start_line, b.extent.start_column)).then((b.extent.end_line, b.extent.end_column).cmp(&(a.extent.end_line, a.extent.end_column))).then(a.depth.cmp(&b.depth))
    });
    found
}

/// Text-pattern symbols know where they start; each ends on the line before the next symbol at the same
/// or a lower depth (or at the end of the file). Exact for indentation-based languages, close elsewhere.
pub fn fill_text_extents(items: &mut [SymbolItem], last_line: u32) {
    for index in 0..items.len() {
        let depth = items[index].depth;
        let next = items[index + 1..].iter().find(|item| item.depth <= depth).map(|item| item.line);
        let end = next.map_or(last_line, |line| line.saturating_sub(1)).max(items[index].line);
        items[index].extent = SymbolExtent::lines(items[index].line, end);
    }
}

/// The symbols of one file. `None` (immediately, or from the task) means this provider cannot answer
/// for the file, and the next one is asked.
pub type DocumentSymbolProvider = Rc<dyn Fn(&Entity<Buffer>, &mut Window, &mut App) -> Option<Task<Option<Vec<SymbolItem>>>>>;

/// Symbols across the workspace of a window matching a query; `None` like [`DocumentSymbolProvider`].
pub type WorkspaceSymbolProvider = Rc<dyn Fn(&WeakEntity<Workbench>, String, &mut App) -> Option<Task<Option<Vec<SymbolItem>>>>>;

#[derive(Default)]
struct SymbolProviders {
    document: Vec<DocumentSymbolProvider>,
    workspace: Vec<WorkspaceSymbolProvider>,
}

impl Global for SymbolProviders {}

pub fn register_document_symbol_provider(provider: impl Fn(&Entity<Buffer>, &mut Window, &mut App) -> Option<Task<Option<Vec<SymbolItem>>>> + 'static, cx: &mut App) {
    cx.default_global::<SymbolProviders>().document.push(Rc::new(provider));
}

pub fn register_workspace_symbol_provider(provider: impl Fn(&WeakEntity<Workbench>, String, &mut App) -> Option<Task<Option<Vec<SymbolItem>>>> + 'static, cx: &mut App) {
    cx.default_global::<SymbolProviders>().workspace.push(Rc::new(provider));
}

/// The registered providers of a file's symbols, in the order they are asked.
pub(crate) fn document_symbol_providers(cx: &App) -> Vec<DocumentSymbolProvider> {
    cx.try_global::<SymbolProviders>().map(|p| p.document.clone()).unwrap_or_default()
}

/// The outline of the buffer's text from the text patterns, for when no provider answers.
pub(crate) fn text_outline(path: &str, text: &str) -> Vec<SymbolItem> {
    let language = language_for_path(path).lsp;
    let mut items: Vec<SymbolItem> = oncode_workspace::outline::outline(text, language)
        .into_iter()
        .map(|symbol| SymbolItem { name: symbol.name, kind: symbol.kind, container: None, path: path.to_string(), line: symbol.line, column: symbol.column, depth: symbol.depth, extent: SymbolExtent::at(symbol.line, symbol.column) })
        .collect();
    let last_line = text.matches('\n').count() as u32 + 1;
    fill_text_extents(&mut items, last_line);
    items
}

fn encode(line: u32, column: u32) -> String {
    format!("{line}:{column}")
}

fn decode(value: &str) -> Option<Reveal> {
    let (line, column) = value.split_once(':')?;
    Some(Reveal { line: line.parse().ok()?, column: column.parse().ok()?, length: None })
}

/// Go to Symbol in Editor with the symbol starting at `selected` (line, column) highlighted, e.g. after a
/// click on it in the breadcrumbs.
pub(crate) fn goto_symbol_in_editor_selecting(view: Entity<FileView>, buffer: Entity<Buffer>, state: Entity<EditorState>, selected: Option<(u32, u32)>, window: &mut Window, cx: &mut App) {
    let symbols = editor_symbols(buffer, state.clone(), window, cx);
    window
        .spawn(cx, async move |cx| {
            let (items, approximate) = symbols.await;
            let _ = cx.update(|window, cx| show_editor_symbols(view, state, items, approximate, selected, window, cx));
        })
        .detach();
}

/// The symbols of a file: from the first provider (language server) that has some, otherwise found by the text's
/// patterns (`true`: approximate).
fn editor_symbols(buffer: Entity<Buffer>, state: Entity<EditorState>, window: &mut Window, cx: &mut App) -> Task<(Vec<SymbolItem>, bool)> {
    let providers: Vec<DocumentSymbolProvider> = cx.try_global::<SymbolProviders>().map(|p| p.document.clone()).unwrap_or_default();
    window.spawn(cx, async move |cx| {
        let mut found = None;
        for provider in providers {
            let Ok(Some(task)) = cx.update(|window, cx| provider(&buffer, window, cx)) else { continue };
            if let Some(items) = task.await.filter(|items| !items.is_empty()) {
                found = Some(items);
                break;
            }
        }
        cx.update(|_, cx| match found {
            Some(items) => (items, false),
            None => {
                let path = buffer.read(cx).path().to_string();
                (text_outline(&path, &state.read(cx).text().to_string()), true)
            }
        })
        .unwrap_or_default()
    })
}

/// The list items of a file's symbols, indented by depth; their value is the position.
fn symbol_picks(items: &[SymbolItem], approximate: bool) -> Vec<PickItem> {
    items
        .iter()
        .map(|item| {
            let label = format!("{}{}", "  ".repeat(item.depth.min(8)), item.name);
            let kind = if approximate { format!("{} (text match)", item.kind) } else { item.kind.clone() };
            let description = match &item.container {
                Some(container) => format!("{kind} · {container}"),
                None => kind,
            };
            PickItem::new(label, encode(item.line, item.column)).description(description).hint(format!("{}", item.line))
        })
        .collect()
}

/// Quick Open's `@`: the active file's symbols, filtered by what follows `@`. The highlighted one is shown in the
/// editor, picking goes there, and closing without a pick returns to where the cursor was.
pub(crate) fn symbol_mode(window: &mut Window, cx: &mut App) -> (QuickPickOptions, OnPick) {
    let active = Workbench::for_window(window, cx).and_then(|workbench| super::active_text_file(workbench.read(cx), cx));
    let Some((view, buffer, state)) = active else { return crate::quick_access::message_mode("To go to a symbol, first open a text file.") };
    let original = state.read(cx).selected_range();
    // Read once, on the first search; the following ones filter the same list.
    let found: Rc<std::cell::RefCell<Option<Rc<Vec<PickItem>>>>> = Rc::default();
    let search = move |query: String, window: &mut Window, cx: &mut App| -> Task<Vec<PickItem>> {
        if let Some(items) = found.borrow().clone() {
            return Task::ready(filter_items(&items, &query, SYMBOL_LIMIT));
        }
        let symbols = editor_symbols(buffer.clone(), state.clone(), window, cx);
        let found = found.clone();
        cx.spawn(async move |_| {
            let (items, approximate) = symbols.await;
            let items = Rc::new(symbol_picks(&items, approximate));
            *found.borrow_mut() = Some(items.clone());
            filter_items(&items, &query, SYMBOL_LIMIT)
        })
    };
    let preview = view.downgrade();
    let options = QuickPickOptions::with_window_search("Go to symbol in editor", search).empty_text("No symbols found in this file").on_highlight(move |item, window, cx| {
        if let Some(reveal) = decode(&item.value) {
            let _ = preview.update(cx, |view, cx| view.preview_reveal(&reveal, window, cx));
        }
    });
    let target = view.downgrade();
    let on_pick: OnPick = Rc::new(move |item, window, cx| {
        let _ = target.update(cx, |view, cx| match item.as_ref().and_then(|item| decode(&item.value)) {
            Some(reveal) => view.reveal(&reveal, window, cx),
            None => view.restore_selection(original.clone(), window, cx),
        });
    });
    (options, on_pick)
}

/// Most symbols of a file the `@` list shows.
const SYMBOL_LIMIT: usize = 2000;

fn show_editor_symbols(view: Entity<FileView>, state: Entity<EditorState>, items: Vec<SymbolItem>, approximate: bool, selected: Option<(u32, u32)>, window: &mut Window, cx: &mut App) {
    if items.is_empty() {
        overlay::toast_info("No symbols found in this file.", window, cx);
        return;
    }
    let original = state.read(cx).selected_range();
    let picks = symbol_picks(&items, approximate);
    let preview = view.downgrade();
    let mut options = QuickPickOptions::new("Go to symbol in editor", picks);
    options.selected = selected.map(|(line, column)| encode(line, column));
    let options = options.on_highlight(move |item, window, cx| {
        if let Some(reveal) = decode(&item.value) {
            let _ = preview.update(cx, |view, cx| view.preview_reveal(&reveal, window, cx));
        }
    });
    let target = view.downgrade();
    quick_pick(
        options,
        move |item, window, cx| {
            let _ = target.update(cx, |view, cx| match item.as_ref().and_then(|item| decode(&item.value)) {
                Some(reveal) => view.reveal(&reveal, window, cx),
                None => view.restore_selection(original.clone(), window, cx),
            });
        },
        window,
        cx,
    );
}

/// Most symbols the workspace list shows.
const WORKSPACE_LIMIT: usize = 200;

/// Quick Open's `#` (Go to Symbol in Workspace): searches symbols across the project as you type.
pub(crate) fn workspace_symbol_mode(window: &mut Window, cx: &mut App) -> (QuickPickOptions, OnPick) {
    let Some(workbench) = Workbench::for_window(window, cx).filter(|workbench| workbench.read(cx).env().root.is_some()) else {
        return crate::quick_access::message_mode("Open a folder to search its symbols.");
    };
    let providers: Vec<WorkspaceSymbolProvider> = cx.try_global::<SymbolProviders>().map(|p| p.workspace.clone()).unwrap_or_default();
    let env = workbench.read(cx).env().clone();
    let root = env.root_string();
    let weak = workbench.downgrade();
    let search_workbench = weak.clone();
    let options = QuickPickOptions::with_search("Go to symbol in workspace (type part of a name)", move |query, cx| {
        let query = query.trim().to_string();
        if query.is_empty() {
            return Task::ready(Vec::new());
        }
        let providers = providers.clone();
        let (core, label) = (env.core.clone(), env.window.to_string());
        let (root, weak) = (root.clone(), search_workbench.clone());
        let pending: Vec<Task<Option<Vec<SymbolItem>>>> = providers.iter().filter_map(|provider| provider(&weak, query.clone(), cx)).collect();
        let text_search = spawn_core(cx, async move { symbols_api::symbol_search(&core, &label, query).await });
        cx.spawn(async move |_| {
            let mut found = None;
            for task in pending {
                if let Some(items) = task.await.filter(|items| !items.is_empty()) {
                    found = Some(items);
                    break;
                }
            }
            let (items, approximate) = match found {
                Some(items) => (items, false),
                None => {
                    let located = text_search.await.unwrap_or_default();
                    let items = located
                        .into_iter()
                        .map(|s| SymbolItem { name: s.name, kind: s.kind, container: None, path: s.path, line: s.line, column: s.column, depth: 0, extent: SymbolExtent::at(s.line, s.column) })
                        .collect();
                    (items, true)
                }
            };
            items
                .into_iter()
                .take(WORKSPACE_LIMIT)
                .map(|item| {
                    let relative = super::relative_to(root.as_deref(), &item.path);
                    let kind = if approximate { format!("{} (text match)", item.kind) } else { item.kind.clone() };
                    let description = match &item.container {
                        Some(container) => format!("{container} · {relative}"),
                        None => relative,
                    };
                    PickItem::new(item.name.clone(), format!("{}\u{0}{}", item.path, encode(item.line, item.column))).description(description).hint(kind)
                })
                .collect()
        })
    })
    .empty_text("No symbols found");
    let on_pick: OnPick = Rc::new(move |item, window, cx| {
        let Some(item) = item else { return };
        let Some((path, position)) = item.value.split_once('\u{0}') else { return };
        let Some(reveal) = decode(position) else { return };
        let options = OpenFile::new(path).at(reveal.line, reveal.column, None);
        let _ = weak.update(cx, |workbench, cx| open_file(workbench, options, window, cx));
    });
    (options, on_pick)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn positions_round_trip_and_the_text_outline_uses_the_language() {
        assert_eq!(decode(&encode(12, 4)), Some(Reveal { line: 12, column: 4, length: None }));
        assert_eq!(decode("x"), None);
        let items = text_outline("/p/notes.md", "# Title\n## Part\n");
        assert_eq!(items.iter().map(|i| (i.name.as_str(), i.depth)).collect::<Vec<_>>(), [("Title", 0), ("Part", 1)]);
    }
}
