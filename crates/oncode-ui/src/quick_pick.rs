//! Quick pick: a search box with a list of choices, used by the command palette, quick open,
//! the branch picker, and the like.

use std::collections::HashMap;
use std::rc::Rc;

use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{h_flex, v_flex, ActiveTheme as _, WindowExt as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::TestSupportExt as _;
use gpui_kit::{
    div, px, App, AppContext as _, Context, Entity, Global, InteractiveElement as _, IntoElement, KeyDownEvent, ParentElement as _, Render, ScrollHandle, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, Task, WeakEntity, Window, WindowId,
};

#[derive(Clone, Debug, PartialEq)]
pub struct PickItem {
    pub label: SharedString,
    /// Dimmed text next to the label (e.g. the file's folder).
    pub description: Option<SharedString>,
    /// Text on the right side (e.g. a keyboard shortcut).
    pub hint: Option<SharedString>,
    /// The value returned when picked.
    pub value: String,
    /// A colored image in front of the label (an asset path, e.g. the file's language logo).
    pub image: Option<SharedString>,
    /// Picking it puts this text in the box instead of closing (Quick Open's `?` help: `>` for commands, …).
    pub query: Option<String>,
}

impl PickItem {
    pub fn new(label: impl Into<SharedString>, value: impl Into<String>) -> Self {
        Self { label: label.into(), description: None, hint: None, value: value.into(), image: None, query: None }
    }

    /// A line of information in the list that cannot be picked (e.g. "Type a line number…").
    pub fn message(label: impl Into<SharedString>) -> Self {
        Self::new(label, "")
    }

    /// Picking it puts `text` in the box instead of closing the quick pick.
    pub fn query(mut self, text: impl Into<String>) -> Self {
        self.query = Some(text.into());
        self
    }

    /// Whether picking it does something: an item with an empty value is a message.
    fn pickable(&self) -> bool {
        self.query.is_some() || !self.value.is_empty()
    }

    pub fn description(mut self, description: impl Into<SharedString>) -> Self {
        self.description = Some(description.into());
        self
    }

    pub fn hint(mut self, hint: impl Into<SharedString>) -> Self {
        self.hint = Some(hint.into());
        self
    }

    pub fn image(mut self, image: impl Into<SharedString>) -> Self {
        self.image = Some(image.into());
        self
    }
}

/// The source of choices: a fixed list filtered in place, or an asynchronous search (one that needs the window,
/// e.g. to ask the language server for the file's symbols, or not).
#[derive(Clone)]
pub enum PickSource {
    Static(Rc<Vec<PickItem>>),
    Async(Rc<dyn Fn(String, &mut App) -> Task<Vec<PickItem>>>),
    AsyncInWindow(Rc<dyn Fn(String, &mut Window, &mut App) -> Task<Vec<PickItem>>>),
}

/// What receives a quick pick's choice: the item, or `None` when it was closed without one.
pub type OnPick = Rc<dyn Fn(Option<PickItem>, &mut Window, &mut App)>;

/// One mode of a quick pick with modes (Quick Open), chosen by what the typed text starts with, as in VS Code:
/// `>` commands, `@` symbols in the file, and so on. The mode gets the text after its prefix.
#[derive(Clone)]
pub struct PickMode {
    /// What the typed text starts with; `""` for the mode used when no other prefix matches.
    pub prefix: &'static str,
    /// Builds the mode the first time it is entered: its choices and what picking one does.
    pub build: Rc<dyn Fn(&mut Window, &mut App) -> (QuickPickOptions, OnPick)>,
}

impl PickMode {
    pub fn new(prefix: &'static str, build: impl Fn(&mut Window, &mut App) -> (QuickPickOptions, OnPick) + 'static) -> Self {
        Self { prefix, build: Rc::new(build) }
    }
}

/// The mode for `text`: the one with the longest prefix it starts with, else the one without a prefix.
pub fn mode_for(modes: &[PickMode], text: &str) -> usize {
    modes
        .iter()
        .enumerate()
        .filter(|(_, mode)| text.starts_with(mode.prefix))
        .max_by_key(|(_, mode)| mode.prefix.len())
        .map_or(0, |(index, _)| index)
}

pub struct QuickPickOptions {
    pub placeholder: SharedString,
    pub empty_text: SharedString,
    pub source: PickSource,
    /// Allow picking the typed text as is (e.g. a new branch name); its label comes from this function.
    pub allow_custom: Option<Rc<dyn Fn(&str) -> Option<PickItem>>>,
    /// The value of the item highlighted when the quick pick opens (e.g. the current theme).
    pub selected: Option<String>,
    /// Called whenever another item is highlighted, e.g. to preview it.
    pub on_highlight: Option<Rc<dyn Fn(&PickItem, &mut Window, &mut App)>>,
}

impl QuickPickOptions {
    pub fn new(placeholder: impl Into<SharedString>, items: Vec<PickItem>) -> Self {
        Self::from_source(placeholder, PickSource::Static(Rc::new(items)))
    }

    pub fn with_search(placeholder: impl Into<SharedString>, search: impl Fn(String, &mut App) -> Task<Vec<PickItem>> + 'static) -> Self {
        Self::from_source(placeholder, PickSource::Async(Rc::new(search)))
    }

    pub fn with_window_search(placeholder: impl Into<SharedString>, search: impl Fn(String, &mut Window, &mut App) -> Task<Vec<PickItem>> + 'static) -> Self {
        Self::from_source(placeholder, PickSource::AsyncInWindow(Rc::new(search)))
    }

    fn from_source(placeholder: impl Into<SharedString>, source: PickSource) -> Self {
        Self { placeholder: placeholder.into(), empty_text: "No matches".into(), source, allow_custom: None, selected: None, on_highlight: None }
    }

    pub fn selected(mut self, value: impl Into<String>) -> Self {
        self.selected = Some(value.into());
        self
    }

    pub fn on_highlight(mut self, on_highlight: impl Fn(&PickItem, &mut Window, &mut App) + 'static) -> Self {
        self.on_highlight = Some(Rc::new(on_highlight));
        self
    }

    pub fn empty_text(mut self, text: impl Into<SharedString>) -> Self {
        self.empty_text = text.into();
        self
    }

    pub fn allow_custom(mut self, make: impl Fn(&str) -> Option<PickItem> + 'static) -> Self {
        self.allow_custom = Some(Rc::new(make));
        self
    }
}

/// A case-insensitive subsequence match score; `None` if there is no match.
/// Matches at the start of a word and consecutive matches score higher.
pub fn fuzzy_score(query: &str, text: &str) -> Option<i32> {
    if query.is_empty() {
        return Some(0);
    }
    let text_chars: Vec<char> = text.chars().collect();
    let lower: Vec<char> = text.to_lowercase().chars().collect();
    let mut score = 0;
    let mut position = 0usize;
    let mut previous: Option<usize> = None;
    for q in query.to_lowercase().chars() {
        if q.is_whitespace() {
            continue;
        }
        let found = (position..lower.len()).find(|&i| lower[i] == q)?;
        score += 1;
        if previous.is_some_and(|p| p + 1 == found) {
            score += 4;
        }
        let word_start = found == 0 || !text_chars[found - 1].is_alphanumeric() || (text_chars[found].is_uppercase() && text_chars[found - 1].is_lowercase());
        if word_start {
            score += 3;
        }
        previous = Some(found);
        position = found + 1;
    }
    Some(score * 16 - text_chars.len().min(255) as i32 / 8)
}

/// Filters and sorts the choices for a query.
pub fn filter_items(items: &[PickItem], query: &str, limit: usize) -> Vec<PickItem> {
    let query = query.trim();
    if query.is_empty() {
        return items.iter().take(limit).cloned().collect();
    }
    let mut scored: Vec<(i32, usize)> = items
        .iter()
        .enumerate()
        .filter_map(|(index, item)| {
            let label = fuzzy_score(query, &item.label);
            let description = item.description.as_ref().and_then(|d| fuzzy_score(query, d)).map(|s| s - 8);
            label.max(description).map(|score| (score, index))
        })
        .collect();
    scored.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    scored.into_iter().take(limit).map(|(_, index)| items[index].clone()).collect()
}

const LIMIT: usize = 80;

/// The quick pick that is open in each window. Opening another one replaces it: shortcuts such as the command
/// palette's stay active while a quick pick has focus, and without this every press stacked another dialog.
#[derive(Default)]
struct OpenPicks(HashMap<WindowId, WeakEntity<QuickPick>>);

impl Global for OpenPicks {}

pub struct QuickPick {
    input: Entity<InputState>,
    options: QuickPickOptions,
    items: Vec<PickItem>,
    selected: usize,
    loading: bool,
    /// Enter was pressed while a search is running: pick as soon as the result of the latest query arrives.
    confirm_pending: bool,
    scroll: ScrollHandle,
    on_pick: OnPick,
    /// The value last passed to `on_highlight`, so it is only called when the highlight moves.
    highlighted: Option<String>,
    /// The item to highlight once the choices are listed (the `selected` option).
    want_selected: Option<String>,
    /// With modes: all of them and the one in use. A mode left keeps its built state here until it is used again.
    modes: Vec<PickMode>,
    mode: usize,
    parked: Vec<Option<(QuickPickOptions, OnPick)>>,
    /// The modes used since the quick pick opened, in order: when one picks or the quick pick closes, the others
    /// are told nothing was picked (so a preview they showed is undone).
    entered: Vec<usize>,
    /// Set once `new` has moved to the `selected` option; until then refreshes do not highlight.
    ready: bool,
    done: bool,
    revision: usize,
    _search: Task<()>,
    _subscriptions: Vec<Subscription>,
}

impl QuickPick {
    fn new(options: QuickPickOptions, on_pick: OnPick, window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self::with_modes(options, on_pick, Vec::new(), "", window, cx)
    }

    /// A quick pick with `modes` (none for a plain one, which uses `options`) that opens with `text` typed.
    fn with_modes(options: QuickPickOptions, on_pick: OnPick, modes: Vec<PickMode>, text: &str, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (mode, (options, on_pick)) = if modes.is_empty() {
            (0, (options, on_pick))
        } else {
            let mode = mode_for(&modes, text);
            (mode, (modes[mode].build)(window, cx))
        };
        let want_selected = options.selected.clone();
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(options.placeholder.clone()));
        if !text.is_empty() {
            // The caret goes after the text, so typing continues the query (e.g. after `>`).
            input.update(cx, |input, cx| input.set_value(text.to_string(), window, cx));
        }
        let subscription = cx.subscribe_in(&input, window, |this: &mut Self, _, event: &InputEvent, window, cx| match event {
            InputEvent::Change => this.refresh(window, cx),
            InputEvent::PressEnter { .. } => this.confirm(window, cx),
            _ => {}
        });
        let mut this = Self {
            input,
            options,
            items: Vec::new(),
            selected: 0,
            loading: false,
            confirm_pending: false,
            scroll: ScrollHandle::new(),
            want_selected,
            parked: modes.iter().map(|_| None).collect(),
            entered: if modes.is_empty() { Vec::new() } else { vec![mode] },
            modes,
            mode,
            on_pick,
            highlighted: None,
            ready: false,
            done: false,
            revision: 0,
            _search: Task::ready(()),
            _subscriptions: vec![subscription],
        };
        this.refresh(window, cx);
        this.ready = true;
        this.highlight(window, cx);
        this
    }

    /// Tells `on_highlight` about the highlighted item, if it changed.
    fn highlight(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.ready {
            return;
        }
        let Some(on_highlight) = self.options.on_highlight.clone() else { return };
        let Some(item) = self.items.get(self.selected).cloned() else { return };
        if self.highlighted.as_ref() == Some(&item.value) {
            return;
        }
        self.highlighted = Some(item.value.clone());
        on_highlight(&item, window, cx);
    }

    fn with_custom(&self, mut items: Vec<PickItem>, query: &str) -> Vec<PickItem> {
        if let Some(make) = &self.options.allow_custom {
            let query = query.trim();
            if !query.is_empty() && !items.iter().any(|i| i.value == query) {
                if let Some(custom) = make(query) {
                    items.push(custom);
                }
            }
        }
        items
    }

    /// Lists the choices again: `items` in place of the old ones, the `selected` option highlighted if it is there.
    fn show_items(&mut self, items: Vec<PickItem>) {
        self.items = items;
        self.selected = self.want_selected.take().and_then(|value| self.items.iter().position(|item| item.value == value)).unwrap_or(0);
        if self.selected > 0 {
            self.scroll.scroll_to_item(self.selected);
        }
    }

    /// Uses mode `mode` from now on, building it the first time.
    fn switch_mode(&mut self, mode: usize, window: &mut Window, cx: &mut Context<Self>) {
        let (options, on_pick) = match self.parked[mode].take() {
            Some(built) => built,
            None => (self.modes[mode].build.clone())(window, cx),
        };
        let left = (std::mem::replace(&mut self.options, options), std::mem::replace(&mut self.on_pick, on_pick));
        self.parked[self.mode] = Some(left);
        self.mode = mode;
        if !self.entered.contains(&mode) {
            self.entered.push(mode);
        }
        self.want_selected = self.options.selected.clone();
        self.highlighted = None;
        self.confirm_pending = false;
        let placeholder = self.options.placeholder.clone();
        self.input.update(cx, |input, cx| input.set_placeholder(placeholder, window, cx));
    }

    fn refresh(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut query = self.input.read(cx).value().to_string();
        if !self.modes.is_empty() {
            let mode = mode_for(&self.modes, &query);
            if mode != self.mode {
                self.switch_mode(mode, window, cx);
            }
            query = query[self.modes[self.mode].prefix.len()..].trim_start().to_string();
        }
        self.revision += 1;
        let revision = self.revision;
        let search = match self.options.source.clone() {
            PickSource::Static(all) => {
                let items = self.with_custom(filter_items(&all, &query, LIMIT), &query);
                self.show_items(items);
                self.loading = false;
                self.highlight(window, cx);
                None
            }
            PickSource::Async(search) => Some(search(query.clone(), cx)),
            PickSource::AsyncInWindow(search) => Some(search(query.clone(), window, cx)),
        };
        match search {
            None => {}
            Some(task) => {
                self.loading = true;
                let window_handle = window.window_handle();
                self._search = cx.spawn(async move |this, cx| {
                    let items = task.await;
                    let confirm = this.update(cx, |this, cx| {
                        if this.revision != revision {
                            return false;
                        }
                        let items = this.with_custom(items, &query);
                        this.show_items(items);
                        this.loading = false;
                        cx.notify();
                        std::mem::take(&mut this.confirm_pending)
                    });
                    let _ = cx.update_window(window_handle, |_, window, cx| {
                        let _ = this.update(cx, |this, cx| {
                            this.highlight(window, cx);
                            if confirm.unwrap_or(false) {
                                this.confirm(window, cx);
                            }
                        });
                    });
                });
            }
        }
        cx.notify();
    }

    fn move_selection(&mut self, delta: isize, window: &mut Window, cx: &mut Context<Self>) {
        if self.items.is_empty() {
            return;
        }
        let len = self.items.len() as isize;
        self.selected = (self.selected as isize + delta).rem_euclid(len) as usize;
        self.scroll.scroll_to_item(self.selected);
        self.highlight(window, cx);
        cx.notify();
    }

    fn finish(&mut self, item: Option<PickItem>, window: &mut Window, cx: &mut Context<Self>) {
        self.finish_with(item, true, window, cx);
    }

    /// `close_dialog` is false when the dialog is already closing by itself (Escape, a click outside it).
    fn finish_with(&mut self, item: Option<PickItem>, close_dialog: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.done {
            return;
        }
        self.done = true;
        // Forget this quick pick, unless a newer one has already replaced it.
        let (window_id, this) = (window.window_handle().window_id(), cx.entity_id());
        let open = &mut cx.default_global::<OpenPicks>().0;
        if open.get(&window_id).is_some_and(|open| open.entity_id() == this) {
            open.remove(&window_id);
        }
        if close_dialog {
            window.close_dialog(cx);
        }
        // The other modes used meanwhile hear first that nothing was picked in them (e.g. a symbol previewed in `@`
        // is undone before the line picked in `:` is shown).
        let mut handlers: Vec<OnPick> = self.entered.iter().filter(|mode| **mode != self.mode).filter_map(|mode| self.parked[*mode].as_ref().map(|(_, on_pick)| on_pick.clone())).collect();
        handlers.push(self.on_pick.clone());
        let last = handlers.len() - 1;
        // Runs after the dialog has closed, so the handler may open another dialog.
        window.defer(cx, move |window, cx| {
            for (index, on_pick) in handlers.into_iter().enumerate() {
                on_pick(if index == last { item.clone() } else { None }, window, cx);
            }
        });
    }

    /// Picks `item`: it closes the quick pick, puts its text in the box (Quick Open's help), or, for a message,
    /// does nothing.
    fn pick(&mut self, item: PickItem, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = item.query {
            self.input.update(cx, |input, cx| {
                input.set_value(text, window, cx);
                input.focus(window, cx);
            });
            self.refresh(window, cx);
        } else if item.pickable() {
            self.finish(Some(item), window, cx);
        }
    }

    fn confirm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // The results shown are still for the previous query: pick after the results of this query arrive,
        // so an Enter pressed right after typing is not lost.
        if self.loading {
            self.confirm_pending = true;
            return;
        }
        if let Some(item) = self.items.get(self.selected).cloned() {
            self.pick(item, window, cx);
        }
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event.keystroke.key.as_str() {
            "down" => self.move_selection(1, window, cx),
            "up" => self.move_selection(-1, window, cx),
            "pagedown" => self.move_selection(8, window, cx),
            "pageup" => self.move_selection(-8, window, cx),
            "escape" => self.finish(None, window, cx),
            _ => return,
        }
        cx.stop_propagation();
    }
}

impl Render for QuickPick {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        v_flex()
            .id("quick-pick")
            .w_full()
            .gap_2()
            .capture_key_down(cx.listener(Self::on_key_down))
            .child(Input::new(&self.input).id("quick-pick-input"))
            .child(
                v_flex()
                    .id("quick-pick-list")
                    .w_full()
                    .max_h(px(360.))
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .when(self.items.is_empty(), |el| {
                        // Different ids for "searching" and "no results", so tests can tell them apart.
                        let id = if self.loading { "quick-pick-searching" } else { "quick-pick-empty" };
                        el.child(
                            div()
                                .id(id)
                                .test_support()
                                .px_2()
                                .py_3()
                                .text_sm()
                                .text_color(theme.muted_foreground)
                                .child(if self.loading { SharedString::from("Searching…") } else { self.options.empty_text.clone() }),
                        )
                    })
                    .children(self.items.iter().enumerate().map(|(index, item)| {
                        let selected = index == self.selected;
                        let picked = item.clone();
                        h_flex()
                            .id(("quick-pick-item", index))
                            .test_support()
                            .w_full()
                            .flex_none()
                            .px_2()
                            .py_1()
                            .gap_2()
                            .rounded(theme.radius)
                            .text_sm()
                            .when(selected, |el| el.bg(theme.list_active))
                            .when(!selected, |el| el.hover(|s| s.bg(theme.list_hover)))
                            .on_click(cx.listener(move |this, _, window, cx| this.pick(picked.clone(), window, cx)))
                            .when(!item.pickable(), |el| el.text_color(theme.muted_foreground))
                            .when_some(item.image.clone(), |el, image| el.child(gpui_kit::img(image).size(gpui_kit::px(16.)).flex_none()))
                            .child(div().flex_none().child(item.label.clone()))
                            .when_some(item.description.clone(), |el, description| {
                                el.child(div().flex_1().min_w_0().truncate().text_color(theme.muted_foreground).text_xs().child(description))
                            })
                            .when(item.description.is_none(), |el| el.child(div().flex_1()))
                            .when_some(item.hint.clone(), |el, hint| el.child(div().flex_none().text_xs().text_color(theme.muted_foreground).child(hint)))
                    })),
            )
    }
}

/// Opens a quick pick. `on_pick` receives the choice, or `None` if canceled with Escape.
pub fn quick_pick(options: QuickPickOptions, on_pick: impl Fn(Option<PickItem>, &mut Window, &mut App) + 'static, window: &mut Window, cx: &mut App) {
    let on_pick: OnPick = Rc::new(on_pick);
    open_picker(window, cx, move |window, cx| QuickPick::new(options, on_pick, window, cx));
}

/// Opens a quick pick with modes (Quick Open), with `text` already typed: e.g. `>` for the commands. Typing another
/// prefix switches the mode, as in VS Code.
pub fn quick_pick_with_modes(modes: Vec<PickMode>, text: &str, window: &mut Window, cx: &mut App) {
    if modes.is_empty() {
        return;
    }
    let text = text.to_string();
    let none: OnPick = Rc::new(|_, _, _| {});
    let options = QuickPickOptions::new("", Vec::new());
    open_picker(window, cx, move |window, cx| QuickPick::with_modes(options, none, modes, &text, window, cx));
}

fn open_picker(window: &mut Window, cx: &mut App, build: impl FnOnce(&mut Window, &mut Context<QuickPick>) -> QuickPick) {
    // Only one quick pick per window: close the open one first, as Escape would (its owner is told nothing was picked).
    let window_id = window.window_handle().window_id();
    if let Some(previous) = cx.default_global::<OpenPicks>().0.remove(&window_id).and_then(|open| open.upgrade()) {
        previous.update(cx, |previous, cx| previous.finish(None, window, cx));
    }
    let picker = cx.new(|cx| build(window, cx));
    cx.default_global::<OpenPicks>().0.insert(window_id, picker.downgrade());
    let focus = picker.read(cx).input.clone();
    // Enter does not close the dialog through its built-in Confirm action: the quick pick closes it itself
    // when picking. Without this, Enter while a search is running closes the dialog without picking anything.
    // The dialog itself handles Escape and a click outside it (its Cancel), so the owner hears about those here.
    let canceled = picker.downgrade();
    window.open_dialog(cx, move |dialog, _, _| {
        let canceled = canceled.clone();
        dialog
            .close_button(false)
            .on_ok(|_, _, _| false)
            .on_cancel(move |_, window, cx| {
                if let Some(picker) = canceled.upgrade() {
                    picker.update(cx, |picker, cx| picker.finish_with(None, false, window, cx));
                }
                true
            })
            .margin_top(px(80.))
            .w(px(620.))
            .child(picker.clone())
    });
    window.defer(cx, move |window, cx| focus.update(cx, |state, cx| state.focus(window, cx)));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn items(labels: &[&str]) -> Vec<PickItem> {
        labels.iter().map(|l| PickItem::new(*l, *l)).collect()
    }

    fn labels(items: &[PickItem]) -> Vec<String> {
        items.iter().map(|i| i.label.to_string()).collect()
    }

    #[test]
    fn empty_query_keeps_order_and_limit() {
        let all = items(&["b", "a", "c"]);
        assert_eq!(labels(&filter_items(&all, "", 2)), ["b", "a"]);
    }

    #[test]
    fn subsequence_must_match_in_order() {
        assert!(fuzzy_score("gco", "Git: Commit").is_some());
        assert!(fuzzy_score("xyz", "Git: Commit").is_none());
        assert!(fuzzy_score("tig", "Git").is_none());
    }

    #[test]
    fn word_starts_and_runs_rank_higher() {
        let all = items(&["Toggle Sidebar", "Git: Stage All", "View: Show Search"]);
        assert_eq!(labels(&filter_items(&all, "sta", 10))[0], "Git: Stage All");
        let all = items(&["src/commands/git.rs", "git.rs", "crates/oncode-git/src/graph.rs"]);
        assert_eq!(labels(&filter_items(&all, "git.rs", 10))[0], "git.rs");
    }

    #[test]
    fn the_longest_matching_prefix_picks_the_mode() {
        let mode = |prefix: &'static str| PickMode::new(prefix, |_, _| (QuickPickOptions::new("", Vec::new()), Rc::new(|_, _, _| {})));
        let modes = [mode(""), mode(">"), mode("@"), mode(":"), mode("#"), mode("?"), mode("@:")];
        let prefix = |text: &str| modes[mode_for(&modes, text)].prefix;
        assert_eq!(prefix("main.rs"), "");
        assert_eq!(prefix(""), "");
        assert_eq!(prefix(">git commit"), ">");
        assert_eq!(prefix("@render"), "@");
        assert_eq!(prefix("@:"), "@:");
        assert_eq!(prefix(":12"), ":");
        assert_eq!(prefix("a>b"), "", "only at the start");
    }

    #[test]
    fn messages_cannot_be_picked_and_help_items_fill_the_box() {
        assert!(!PickItem::message("Type a line number").pickable());
        assert!(PickItem::message("> Show and Run Commands").query(">").pickable());
        assert!(PickItem::new("main.rs", "src/main.rs").pickable());
    }

    #[test]
    fn description_matches_but_ranks_below_label() {
        let all = vec![PickItem::new("main.rs", "a").description("src/app"), PickItem::new("app.rs", "b").description("src")];
        assert_eq!(labels(&filter_items(&all, "app", 10)), ["app.rs", "main.rs"]);
    }
}
