//! The Outline: the active file's symbols as a tree, in a section under the Explorer as in VS Code. Each
//! symbol has an icon for its kind. The symbol at the cursor is highlighted and kept in view; a click
//! moves the cursor there. The symbols come from the cache shared with the breadcrumbs
//! ([`super::document_symbols`]).

use std::collections::HashSet;
use std::ops::Range;

use gpui_kit::component::{h_flex, v_flex, ActiveTheme as _, Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    div, px, rgb, uniform_list, AnyElement, Context, Entity, EntityId, Hsla, InteractiveElement as _, IntoElement, ParentElement as _, Render, ScrollStrategy, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, TestSupportExt as _, UniformListScrollHandle, WeakEntity, Window,
};

use super::buffer::{Buffer, Reveal};
use super::document_symbols::{symbol_cache, symbols_of, SymbolCacheEvent};
use super::goto_symbol::{symbols_at, SymbolItem};
use super::{active_file, FileView};
use crate::workbench::{Workbench, WorkbenchEvent};
use crate::Lucide;

/// The Outline's section id; it sits under the Explorer's sidebar view.
pub const OUTLINE_SECTION_ID: &str = "outline";
/// The Explorer's sidebar view (registered by `oncode-ui-explorer`).
pub const EXPLORER_SIDEBAR_ID: &str = "explorer";

/// The color of a symbol icon, after VS Code's symbol icon colors.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SymbolTint {
    /// Classes, enums, events.
    Orange,
    /// Functions, methods, constructors.
    Purple,
    /// Variables, fields, interfaces, enum members.
    Blue,
    /// Everything else: the text color.
    Plain,
}

/// The icon and color for a symbol kind (the names in [`SymbolItem::kind`], from the language server
/// or the text patterns).
pub fn symbol_icon(kind: &str) -> (Lucide, SymbolTint) {
    use SymbolTint::*;
    match kind {
        "class" => (Lucide::Network, Orange),
        "enum" => (Lucide::ListOrdered, Orange),
        "event" => (Lucide::Zap, Orange),
        "method" | "function" | "constructor" => (Lucide::Box, Purple),
        "variable" => (Lucide::Variable, Blue),
        "field" => (Lucide::Tag, Blue),
        "enum member" => (Lucide::ListMinus, Blue),
        "interface" | "trait" => (Lucide::Component, Blue),
        "struct" => (Lucide::Boxes, Plain),
        "property" => (Lucide::Wrench, Plain),
        "constant" => (Lucide::Pi, Plain),
        "module" | "namespace" | "object" | "impl" => (Lucide::Braces, Plain),
        "package" => (Lucide::Package, Plain),
        "file" => (Lucide::File, Plain),
        "type" | "type parameter" => (Lucide::Type, Plain),
        "string" => (Lucide::CaseSensitive, Plain),
        "number" => (Lucide::Binary, Plain),
        "boolean" => (Lucide::ToggleLeft, Plain),
        "array" => (Lucide::Brackets, Plain),
        "key" => (Lucide::Key, Plain),
        "operator" => (Lucide::Plus, Plain),
        "heading" => (Lucide::Heading, Plain),
        _ => (Lucide::Circle, Plain),
    }
}

fn tint_color(tint: SymbolTint, dark: bool, text: Hsla) -> Hsla {
    let hex = match (tint, dark) {
        (SymbolTint::Orange, true) => 0xee9d28,
        (SymbolTint::Purple, true) => 0xb180d7,
        (SymbolTint::Blue, true) => 0x75beff,
        (SymbolTint::Orange, false) => 0xd67e00,
        (SymbolTint::Purple, false) => 0x652d90,
        (SymbolTint::Blue, false) => 0x007acc,
        (SymbolTint::Plain, _) => return text,
    };
    rgb(hex).into()
}

/// One shown row: the index of its symbol in the file's list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Row {
    pub index: usize,
    pub has_children: bool,
    pub collapsed: bool,
}

/// The rows shown for `items` (flattened in document order with a depth): the children of a collapsed
/// symbol are left out. `collapsed` holds the indexes of collapsed symbols.
pub fn visible_rows(items: &[SymbolItem], collapsed: &HashSet<usize>) -> Vec<Row> {
    let mut rows = Vec::new();
    let mut hidden_below: Option<usize> = None;
    for (index, item) in items.iter().enumerate() {
        if let Some(depth) = hidden_below {
            if item.depth > depth {
                continue;
            }
            hidden_below = None;
        }
        let has_children = items.get(index + 1).is_some_and(|next| next.depth > item.depth);
        let is_collapsed = has_children && collapsed.contains(&index);
        if is_collapsed {
            hidden_below = Some(item.depth);
        }
        rows.push(Row { index, has_children, collapsed: is_collapsed });
    }
    rows
}

pub struct OutlineView {
    workbench: WeakEntity<Workbench>,
    /// The active file's view, buffer and editor.
    active: Option<(Entity<FileView>, Entity<Buffer>)>,
    collapsed: HashSet<usize>,
    /// The symbol the list last scrolled to, so it scrolls only when the cursor moves to another symbol.
    shown_current: Option<usize>,
    scroll: UniformListScrollHandle,
    _active: Option<Subscription>,
    _subscriptions: Vec<Subscription>,
}

impl OutlineView {
    pub fn new(workbench: WeakEntity<Workbench>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let cache = symbol_cache(cx);
        let mut subscriptions = vec![cx.subscribe(&cache, |this: &mut Self, _, event: &SymbolCacheEvent, cx| {
            if matches!(event, SymbolCacheEvent::Changed(id) if Some(*id) == this.buffer_id()) {
                cx.notify();
            }
        })];
        if let Some(entity) = workbench.upgrade() {
            subscriptions.push(cx.subscribe_in(&entity, window, |this, _, event: &WorkbenchEvent, _, cx| {
                if matches!(event, WorkbenchEvent::ActiveTabChanged | WorkbenchEvent::TabsChanged) {
                    this.follow_active(cx);
                }
            }));
        }
        // The view is built while the workbench draws itself, so the active file is read afterwards.
        cx.defer_in(window, |this, _, cx| this.follow_active(cx));
        Self { workbench, active: None, collapsed: HashSet::new(), shown_current: None, scroll: UniformListScrollHandle::new(), _active: None, _subscriptions: subscriptions }
    }

    fn buffer_id(&self) -> Option<EntityId> {
        self.active.as_ref().map(|(_, buffer)| buffer.entity_id())
    }

    /// Follows the active file (a picture or a non-file tab keeps the last file).
    fn follow_active(&mut self, cx: &mut Context<Self>) {
        let Some(workbench) = self.workbench.upgrade() else { return };
        let Some((view, buffer, state)) = active_file(workbench.read(cx), cx) else { return };
        if view.read(cx).image().is_some() || self.buffer_id() == Some(buffer.entity_id()) {
            return;
        }
        self.collapsed.clear();
        self.shown_current = None;
        // The highlighted symbol follows the cursor.
        self._active = Some(cx.observe(&state, |_, _, cx| cx.notify()));
        self.active = Some((view, buffer));
        cx.notify();
    }

    /// The symbols shown, and the index of the innermost one at the cursor.
    pub fn symbols(&self, cx: &gpui_kit::App) -> Option<(std::rc::Rc<Vec<SymbolItem>>, Option<usize>)> {
        let (view, buffer) = self.active.as_ref()?;
        let symbols = symbols_of(buffer, cx)?;
        let (line, column) = view.read(cx).cursor_position(cx);
        let current = symbols_at(&symbols.items, line, column).last().and_then(|item| symbols.items.iter().position(|candidate| std::ptr::eq(candidate, *item)));
        Some((symbols.items, current))
    }

    /// The rows shown, for tests: (name, depth).
    pub fn shown(&self, cx: &gpui_kit::App) -> Vec<(String, usize)> {
        let Some((items, _)) = self.symbols(cx) else { return Vec::new() };
        visible_rows(&items, &self.collapsed).iter().map(|row| (items[row.index].name.clone(), items[row.index].depth)).collect()
    }

    fn toggle(&mut self, index: usize, cx: &mut Context<Self>) {
        if !self.collapsed.remove(&index) {
            self.collapsed.insert(index);
        }
        cx.notify();
    }

    fn go_to(&mut self, item: &SymbolItem, window: &mut Window, cx: &mut Context<Self>) {
        let Some((view, _)) = self.active.clone() else { return };
        let reveal = Reveal { line: item.line, column: item.column, length: None };
        view.update(cx, |view, cx| view.reveal(&reveal, window, cx));
    }

    fn render_rows(&mut self, range: Range<usize>, _: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let Some((items, current)) = self.symbols(cx) else { return Vec::new() };
        let rows = visible_rows(&items, &self.collapsed);
        let theme = cx.theme().clone();
        rows[range.start.min(rows.len())..range.end.min(rows.len())]
            .iter()
            .map(|row| {
                let item = items[row.index].clone();
                let index = row.index;
                let selected = current == Some(index);
                let (icon, tint) = symbol_icon(&item.kind);
                h_flex()
                    .id(SharedString::from(format!("outline-row-{index}")))
                    .test_support()
                    .w_full()
                    .h(px(22.))
                    .pl(px(8. + 12. * item.depth.min(12) as f32))
                    .pr_2()
                    .gap_1()
                    .text_sm()
                    .cursor_pointer()
                    .when(selected, |el| el.bg(theme.list_active))
                    .hover(|style| style.bg(theme.list_hover))
                    .child(
                        div()
                            .id(SharedString::from(format!("outline-toggle-{index}")))
                            .test_support()
                            .w(px(14.))
                            .flex_none()
                            .when(row.has_children, |el| {
                                el.child(Icon::new(if row.collapsed { Lucide::ChevronRight } else { Lucide::ChevronDown }).xsmall().text_color(theme.muted_foreground)).on_click(cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.toggle(index, cx);
                                }))
                            }),
                    )
                    .child(Icon::new(icon).small().flex_none().text_color(tint_color(tint, theme.is_dark(), theme.foreground)))
                    .child(div().min_w_0().truncate().child(SharedString::from(item.name.clone())))
                    .on_click(cx.listener(move |this, _, window, cx| this.go_to(&item, window, cx)))
                    .into_any_element()
            })
            .collect()
    }
}

impl Render for OutlineView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let message = |text: &'static str, cx: &gpui_kit::App| div().id("outline-message").test_support().px_3().py_3().text_sm().text_color(cx.theme().muted_foreground).child(text).into_any_element();
        let body = match (&self.active, self.symbols(cx)) {
            (None, _) => message("Open a file to see its symbols.", cx),
            (Some(_), None) => message("Reading the symbols…", cx),
            (Some(_), Some((items, _))) if items.is_empty() => message("No symbols found in this file.", cx),
            (Some(_), Some((items, current))) => {
                let rows = visible_rows(&items, &self.collapsed);
                // Keep the symbol at the cursor in view when the cursor moves to another symbol.
                if current != self.shown_current {
                    self.shown_current = current;
                    if let Some(position) = current.and_then(|current| rows.iter().position(|row| row.index == current)) {
                        self.scroll.scroll_to_item(position, ScrollStrategy::Nearest);
                    }
                }
                uniform_list("outline-rows", rows.len(), cx.processor(|this, range: Range<usize>, window, cx| this.render_rows(range, window, cx))).track_scroll(&self.scroll).size_full().into_any_element()
            }
        };
        // The section header above it (in the workbench) carries the title.
        v_flex().id("outline-view").size_full().child(div().flex_1().min_h_0().child(body))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::goto_symbol::SymbolExtent;

    fn item(name: &str, depth: usize) -> SymbolItem {
        SymbolItem { name: name.into(), kind: "function".into(), container: None, path: "/p/a.py".into(), line: 1, column: 0, depth, extent: SymbolExtent::default() }
    }

    #[test]
    fn symbol_kinds_get_icons_and_colors_as_in_vs_code() {
        assert_eq!(symbol_icon("class"), (Lucide::Network, SymbolTint::Orange));
        assert_eq!(symbol_icon("method").1, SymbolTint::Purple);
        assert_eq!(symbol_icon("function"), symbol_icon("method"));
        assert_eq!(symbol_icon("variable").1, SymbolTint::Blue);
        // Every kind the language server and the text patterns name has its own icon.
        for kind in [
            "file", "module", "namespace", "package", "class", "method", "property", "field", "constructor", "enum", "interface", "function", "variable", "constant", "string", "number",
            "boolean", "array", "object", "key", "struct", "event", "operator", "type parameter", "enum member", "trait", "impl", "type", "heading",
        ] {
            assert_ne!(symbol_icon(kind).0, Lucide::Circle, "{kind}");
        }
        assert_eq!(symbol_icon("something new"), (Lucide::Circle, SymbolTint::Plain));
    }

    #[test]
    fn a_collapsed_symbol_hides_its_children() {
        let items = [item("A", 0), item("a1", 1), item("x", 2), item("a2", 1), item("B", 0)];
        let names = |collapsed: &[usize]| visible_rows(&items, &collapsed.iter().copied().collect()).iter().map(|r| items[r.index].name.clone()).collect::<Vec<_>>();
        assert_eq!(names(&[]), ["A", "a1", "x", "a2", "B"]);
        assert_eq!(names(&[1]), ["A", "a1", "a2", "B"]);
        assert_eq!(names(&[0]), ["A", "B"]);
        assert_eq!(names(&[4]), ["A", "a1", "x", "a2", "B"], "a symbol without children cannot collapse");
        let rows = visible_rows(&items, &HashSet::new());
        assert!(rows[0].has_children && !rows[2].has_children);
    }
}
