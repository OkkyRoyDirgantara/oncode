//! The file tab view: a code editor on top of a [`Buffer`], or the picture of an image file.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::component::button::Button;
use gpui_kit::component::highlighter::HighlightTheme;
use gpui_kit::component::input::{Editor, EditorState, InputEvent, Position, RopeExt as _, TabSize};
use gpui_kit::component::spinner::Spinner;
use gpui_kit::component::{h_flex, v_flex, ActiveTheme as _, Sizable as _};
use gpui_kit::{
    anchored, canvas, deferred, div, fill, font, point, px, relative, size, AnyElement, App, AppContext as _, Bounds, ContentMask, Context, Anchor, DragMoveEvent, Entity,
    EntityInputHandler as _, FocusHandle, Focusable, FontWeight, Global, HighlightStyle, Hsla, InteractiveElement as _, IntoElement, KeyDownEvent, MouseButton, MouseDownEvent,
    ParentElement as _, Pixels, Point, Render, ScrollEvent, SharedString,
    TestSupportExt as _,
    StatefulInteractiveElement as _, Styled as _, StyledText, Subscription, Task, TextAlign, TextRun, Window,
};
use gpui_kit::prelude::FluentBuilder as _;
use oncode_core::settings::EditorSettings;

use super::buffer::{AnnotationColumn, Buffer, BufferEvent, BufferStatus, Buffers, BuffersEvent, LineChange, Reveal};
use super::image::ImageView;
use super::language::language_for_path;
use super::minimap::{self, Geometry, ScrollTarget, SliderDrag};
use crate::overlay::{self, Choice};
use crate::workbench::{Env, TabContent, WorkbenchEvent};

/// The font name that is actually installed for an `editor.fontFamily` value (a CSS-style list).
#[derive(Default)]
struct FontCache(std::collections::HashMap<String, Option<SharedString>>);

impl Global for FontCache {}

fn resolve_font(setting: &str, cx: &mut App) -> Option<SharedString> {
    if let Some(found) = cx.default_global::<FontCache>().0.get(setting) {
        return found.clone();
    }
    let installed = cx.text_system().all_font_names();
    let found = setting
        .split(',')
        .map(|name| name.trim().trim_matches(['"', '\'']).to_string())
        .filter(|name| !name.is_empty() && !matches!(name.as_str(), "monospace" | "sans-serif" | "serif"))
        .find(|name| installed.iter().any(|font| font.eq_ignore_ascii_case(name)))
        .map(SharedString::from);
    cx.default_global::<FontCache>().0.insert(setting.to_string(), found.clone());
    found
}

pub(crate) fn format_size(bytes: u32) -> String {
    if bytes >= 1024 * 1024 {
        format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
    } else if bytes >= 1024 {
        format!("{:.1} KB", bytes as f64 / 1024.0)
    } else {
        format!("{bytes} B")
    }
}

pub struct FileView {
    env: Env,
    buffers: Entity<Buffers>,
    buffer: Entity<Buffer>,
    state: Entity<EditorState>,
    /// Shown instead of the editor when the tab shows the file as a picture.
    image: Option<Entity<ImageView>>,
    settings: EditorSettings,
    /// The end-of-line hint painted in the last frame, with its position (for tests).
    painted_hint: Rc<RefCell<Option<(SharedString, Bounds<Pixels>)>>>,
    /// The current run of Add Selection to Next Find Match (Ctrl+D) presses.
    pub(crate) occurrences: Option<super::occurrences::Tracker>,
    /// The lines painted in the annotation column in the last frame, with their top (for clicks).
    annotation_rows: Rc<RefCell<Vec<(u32, Pixels)>>>,
    /// Reading the file's symbols again (for the breadcrumbs and the Outline view), a little after an edit.
    _symbols: Task<()>,
    /// The language the editor highlights the file as (`text` without a grammar); the minimap uses it too.
    highlighter: &'static str,
    /// The minimap's lines once laid out, with the highlight theme that colored them.
    minimap_lines: Option<(minimap::Lines, Arc<HighlightTheme>)>,
    /// The minimap as painted in the last frame, for the mouse.
    minimap_painted: Rc<Cell<Option<(Bounds<Pixels>, Geometry)>>>,
    /// Where the minimap's slider was grabbed, from its top.
    minimap_grab: f32,
    minimap_hovered: bool,
    /// Laying the minimap's lines out again, a little after an edit.
    _minimap: Task<()>,
    _subscriptions: Vec<Subscription>,
}

/// How long after an edit the symbols are read again: not while every key is typed.
const SYMBOLS_DELAY: std::time::Duration = std::time::Duration::from_millis(300);

/// Width of the annotation column (e.g. blame) to the left of the editor.
const ANNOTATION_WIDTH: f32 = 260.;

/// Where the editor stands, for a minimap `height` tall, from its layout of this frame.
fn minimap_geometry(state: &EditorState, height: f32) -> Option<Geometry> {
    let line_height = f32::from(state.line_height()?);
    let viewport = f32::from(state.text_bounds()?.size.height);
    if line_height <= 0. {
        return None;
    }
    let map = state.display_map();
    let rows = map.display_row_count().max(1);
    let scroll = (-f32::from(state.scroll_offset().y)).max(0.);
    let top_row = ((scroll / line_height) as usize).min(rows - 1);
    let end_row = (((scroll + viewport) / line_height).ceil() as usize).clamp(top_row + 1, rows);
    let top_line = map.display_row_to_buffer_line(top_row);
    let end_line = map.display_row_to_buffer_line(end_row - 1) + 1;
    let max_scroll = (rows as f32 * line_height - viewport).max(0.);
    Some(Geometry {
        height,
        lines: state.text().lines_len().max(1),
        top_line: top_line as f32,
        visible_lines: end_line.saturating_sub(top_line).max(1) as f32,
        scroll_fraction: if max_scroll > 0. { (scroll / max_scroll).min(1.) } else { 0. },
    })
}

/// The visible lines (from 1) and the top of each in window coordinates, from the editor layout of this
/// frame (folded lines have no position and are left out).
fn visible_lines(state: &mut EditorState, window: &mut Window, cx: &mut Context<EditorState>) -> Option<(Vec<(u32, Pixels)>, Pixels)> {
    let rows = state.visible_row_range()?;
    let line_height = state.line_height()?;
    let text_bounds = state.text_bounds()?;
    let text = state.text().clone();
    let count = text.lines_len();
    let mut lines = Vec::new();
    for row in rows {
        if row >= count {
            break;
        }
        let start = text.offset_to_offset_utf16(text.line_start_offset(row));
        if let Some(bounds) = state.bounds_for_range(start..start, text_bounds, window, cx) {
            lines.push((row as u32 + 1, bounds.origin.y));
        }
    }
    Some((lines, line_height))
}

/// Where the end of a line is on screen, from the editor layout of this frame.
struct LineEnd {
    origin: Point<Pixels>,
    line_height: Pixels,
    /// The visible text area of the editor; the hint is clipped here.
    clip: Bounds<Pixels>,
}

/// The end of line `row` (starting at 0) in window coordinates, or `None` if that line is not
/// visible. Called after the editor's prepaint, so it follows the scroll position of the same frame.
fn line_end(state: &mut EditorState, row: usize, window: &mut Window, cx: &mut Context<EditorState>) -> Option<LineEnd> {
    if !state.visible_row_range()?.contains(&row) {
        return None;
    }
    let line_height = state.line_height()?;
    let text_bounds = state.text_bounds()?;
    let input = state.input_bounds();
    let text = state.text();
    let start = text.line_start_offset(row);
    let mut end = text.line_end_offset(row);
    if end > start && text.char_at(end - 1) == Some('\r') {
        end -= 1;
    }
    let end = text.offset_to_offset_utf16(end);
    let start = text.offset_to_offset_utf16(start);
    let line_start = state.bounds_for_range(start..start, text_bounds, window, cx)?;
    let line_end = state.bounds_for_range(end..end, text_bounds, window, cx)?;
    // The start of the text area (after the gutter) does not scroll horizontally.
    let gutter = line_start.origin.x - text_bounds.origin.x;
    let left = input.origin.x + gutter;
    if line_end.origin.x < left {
        return None;
    }
    let clip = Bounds::from_corners(point(left, input.origin.y), input.bottom_right());
    Some(LineEnd { origin: line_end.origin, line_height, clip })
}

impl FileView {
    /// `as_image`: show the file as a picture (see [`super::image::file_mode`]).
    pub fn new(path: &str, env: Env, buffers: Entity<Buffers>, as_image: bool, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let buffer = buffers.update(cx, |buffers, cx| buffers.open(path, window, cx));
        let image = as_image.then(|| cx.new(|cx| ImageView::new(path, env.clone(), buffer.clone(), window, cx)));
        let settings = EditorSettings::default();
        // The effective settings are read from the core: `Workbench` is borrowed while tabs are built.
        let extra_languages = env.core.effective_settings(&env.window).extensions.extra_languages;
        let highlighter = language_for_path(path).highlighter_with(extra_languages);
        let state = cx.new(|cx| {
            EditorState::new(window, cx)
                .language(highlighter)
                .line_number(settings.line_numbers)
                .indent_guides(true)
                .folding(true)
                .soft_wrap(settings.word_wrap)
                .tab_size(TabSize { tab_size: settings.tab_size as usize, hard_tabs: !settings.insert_spaces })
        });
        buffer.update(cx, |buffer, cx| buffer.attach(&state, window, cx));
        // A picture has no visible editor: no language server, definitions, or change markers for it.
        if image.is_none() {
            // Ctrl+click/F12 without a language server; the LSP hub overrides it on `editor_created` if there is a server.
            super::symbols::attach(&state, &env, path, cx);
            buffers.update(cx, |buffers, cx| buffers.editor_created(buffer.clone(), state.clone(), cx));
        }

        let symbol_cache = super::document_symbols::symbol_cache(cx);
        let mut subscriptions = vec![
            cx.observe(&buffer, |_, _, cx| cx.notify()),
            cx.subscribe_in(&buffer, window, |this, _, event: &BufferEvent, window, cx| match event {
                BufferEvent::Loaded => {
                    this.apply_reveal(window, cx);
                    this.refresh_symbols(false, window, cx);
                    this.refresh_minimap(false, window, cx);
                }
                BufferEvent::Saved => this.refresh_symbols(false, window, cx),
                BufferEvent::Edited => {
                    this.refresh_symbols(true, window, cx);
                    this.refresh_minimap(true, window, cx);
                }
                BufferEvent::ConfigChanged => this.apply_indentation(cx),
            }),
            cx.subscribe_in(&symbol_cache, window, |this, _, event: &super::document_symbols::SymbolCacheEvent, window, cx| match event {
                super::document_symbols::SymbolCacheEvent::Changed(id) if *id == this.buffer.entity_id() => cx.notify(),
                super::document_symbols::SymbolCacheEvent::Stale => this.refresh_symbols(false, window, cx),
                _ => {}
            }),
            cx.subscribe_in(&buffers, window, |this, _, event: &BuffersEvent, window, cx| match event {
                BuffersEvent::Reveal(path) if path == this.buffer.read(cx).path() => this.apply_reveal(window, cx),
                BuffersEvent::LineHintsChanged | BuffersEvent::SignatureChanged => cx.notify(),
                BuffersEvent::LineMarksChanged(path) if this.settings.minimap && path == this.buffer.read(cx).path() => cx.notify(),
                _ => {}
            }),
            // The end-of-line hint follows the cursor line.
            cx.observe(&state, |_, _, cx| cx.notify()),
            // The minimap's colors follow the theme.
            cx.observe_global_in::<gpui_kit::component::Theme>(window, |this, window, cx| {
                let current = &cx.theme().highlight_theme;
                if this.minimap_lines.as_ref().is_some_and(|(_, theme)| !Arc::ptr_eq(theme, current)) {
                    this.refresh_minimap(false, window, cx);
                }
            }),
            // Starting to edit turns a preview tab into a permanent tab.
            cx.subscribe_in(&state, window, |this, _, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::Change) {
                    let id = format!("file:{}", this.buffer.read(cx).path());
                    if let Some(workbench) = this.env.workbench.upgrade() {
                        window.defer(cx, move |_, cx| workbench.update(cx, |workbench, cx| workbench.pin_tab(&id, cx)));
                    }
                }
                cx.notify();
            }),
        ];
        if let Some(workbench) = env.workbench.upgrade() {
            subscriptions.push(cx.subscribe_in(&workbench, window, |this, workbench, event: &WorkbenchEvent, window, cx| {
                if matches!(event, WorkbenchEvent::SettingsChanged) {
                    let settings = workbench.read(cx).settings().editor.clone();
                    this.apply_settings(settings, window, cx);
                }
            }));
        }

        let mut this = Self {
            env,
            buffers,
            buffer,
            state,
            image,
            settings,
            painted_hint: Rc::default(),
            occurrences: None,
            annotation_rows: Rc::default(),
            _symbols: Task::ready(()),
            highlighter,
            minimap_lines: None,
            minimap_painted: Rc::default(),
            minimap_grab: 0.,
            minimap_hovered: false,
            _minimap: Task::ready(()),
            _subscriptions: subscriptions,
        };
        // `Workbench` is borrowed while tabs are built; the settings are read afterwards.
        cx.defer_in(window, |this, window, cx| {
            if let Some(workbench) = this.env.workbench.upgrade() {
                let settings = workbench.read(cx).settings().editor.clone();
                this.apply_settings(settings, window, cx);
            }
            this.apply_reveal(window, cx);
            // A second view of a file that is already loaded gets no `Loaded` event.
            if this.buffer.read(cx).is_ready() {
                this.refresh_symbols(false, window, cx);
            }
        });
        this.apply_reveal(window, cx);
        this
    }

    /// Reads the file's symbols again, after [`SYMBOLS_DELAY`] when `later` (an edit).
    fn refresh_symbols(&mut self, later: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.image.is_some() {
            return;
        }
        self._symbols = cx.spawn_in(window, async move |this, cx| {
            if later {
                cx.background_executor().timer(SYMBOLS_DELAY).await;
            }
            let Ok(task) = this.update_in(cx, |this, window, cx| super::document_symbols::refresh(&this.buffer, window, cx)) else { return };
            task.await;
        });
    }

    /// The cursor's line (from 1) and column (characters, from 0).
    pub(crate) fn cursor_position(&self, cx: &App) -> (u32, u32) {
        let state = self.state.read(cx);
        let text = state.text();
        let offset = state.cursor().min(text.len());
        let row = text.offset_to_point(offset).row;
        let column = text.offset_to_char_index(offset) - text.offset_to_char_index(text.line_start_offset(row));
        (row as u32 + 1, column as u32)
    }

    /// The symbols that contain the cursor, outermost first: (name, line, column).
    pub fn breadcrumb_symbols(&self, cx: &App) -> Vec<(String, u32, u32)> {
        let Some(symbols) = super::document_symbols::symbols_of(&self.buffer, cx) else { return Vec::new() };
        let (line, column) = self.cursor_position(cx);
        super::goto_symbol::symbols_at(&symbols.items, line, column).into_iter().map(|item| (item.name.clone(), item.line, item.column)).collect()
    }

    /// The row above the editor: the file's path (each part reveals itself in the Explorer) and the symbols
    /// that contain the cursor (each opens Go to Symbol with itself highlighted).
    fn breadcrumbs(&self, cx: &mut Context<Self>) -> Option<gpui_kit::AnyElement> {
        if !self.settings.breadcrumbs {
            return None;
        }
        let theme = cx.theme();
        let path = self.buffer.read(cx).path().to_string();
        let root = self.env.root_string();
        let relative = super::relative_to(root.as_deref(), &path);
        let base = if relative == path { None } else { root.clone() };
        let mut parts: Vec<gpui_kit::AnyElement> = Vec::new();
        let separator = |cx: &App| div().px_1().text_color(cx.theme().muted_foreground.opacity(0.6)).child("›").into_any_element();
        let segments: Vec<&str> = relative.split('/').filter(|s| !s.is_empty()).collect();
        let mut prefix = base.clone().unwrap_or_default();
        for (index, segment) in segments.iter().enumerate() {
            if index > 0 {
                parts.push(separator(cx));
            }
            prefix = if prefix.is_empty() { (*segment).to_string() } else { format!("{prefix}/{segment}") };
            let target = if base.is_some() { prefix.clone() } else { String::new() };
            let last = index + 1 == segments.len();
            parts.push(
                div()
                    .id(SharedString::from(format!("breadcrumb-path-{index}")))
                    .test_support()
                    .text_color(if last { theme.foreground } else { theme.muted_foreground })
                    .when(!target.is_empty(), |el| {
                        el.cursor_pointer().hover(|style| style.text_color(theme.foreground)).on_click(move |_, window, cx| crate::execute("explorer.revealInExplorer", serde_json::json!([target.clone()]), window, cx))
                    })
                    .child(SharedString::from(segment.to_string()))
                    .into_any_element(),
            );
        }
        let view = cx.entity();
        for (index, (name, line, column)) in self.breadcrumb_symbols(cx).into_iter().enumerate() {
            parts.push(separator(cx));
            let (view, buffer, state) = (view.clone(), self.buffer.clone(), self.state.clone());
            parts.push(
                div()
                    .id(SharedString::from(format!("breadcrumb-symbol-{index}")))
                    .test_support()
                    .text_color(theme.foreground)
                    .cursor_pointer()
                    .hover(|style| style.underline())
                    .on_click(move |_, window, cx| super::goto_symbol::goto_symbol_in_editor_selecting(view.clone(), buffer.clone(), state.clone(), Some((line, column)), window, cx))
                    .child(SharedString::from(name))
                    .into_any_element(),
            );
        }
        Some(h_flex().id("breadcrumbs").test_support().w_full().flex_none().h(px(22.)).px_3().text_xs().overflow_hidden().whitespace_nowrap().border_b_1().border_color(theme.border.opacity(0.5)).children(parts).into_any_element())
    }

    pub fn buffer(&self) -> &Entity<Buffer> {
        &self.buffer
    }

    pub fn state(&self) -> &Entity<EditorState> {
        &self.state
    }

    /// The picture, when this tab shows the file as an image rather than as text.
    pub fn image(&self) -> Option<&Entity<ImageView>> {
        self.image.as_ref()
    }

    fn apply_settings(&mut self, settings: EditorSettings, window: &mut Window, cx: &mut Context<Self>) {
        if settings == self.settings {
            return;
        }
        let minimap_changed = settings.minimap != self.settings.minimap || settings.tab_size != self.settings.tab_size;
        let (tab_size, spaces) = self.buffer.read(cx).indentation(&settings);
        self.state.update(cx, |state, cx| {
            state.set_line_number(settings.line_numbers, window, cx);
            state.set_soft_wrap(settings.word_wrap, window, cx);
            state.set_tab_size(TabSize { tab_size: tab_size as usize, hard_tabs: !spaces }, cx);
        });
        self.settings = settings;
        if minimap_changed {
            if self.settings.minimap {
                self.refresh_minimap(false, window, cx);
            } else {
                self.minimap_lines = None;
                self._minimap = Task::ready(());
            }
        }
        cx.notify();
    }

    /// Lays the minimap's lines out again on a background thread (`later`: a little after an edit, not
    /// at every key).
    fn refresh_minimap(&mut self, later: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.image.is_some() || !self.settings.minimap || !matches!(self.buffer.read(cx).status(), BufferStatus::Ready) {
            return;
        }
        let theme = cx.theme().highlight_theme.clone();
        let default = cx.theme().foreground;
        let language = self.highlighter;
        self._minimap = cx.spawn_in(window, async move |this, cx| {
            if later {
                cx.background_executor().timer(SYMBOLS_DELAY).await;
            }
            let Ok((text, tab_size, highlight)) = this.update(cx, |this, cx| {
                let buffer = this.buffer.read(cx);
                let (tab_size, _) = buffer.indentation(&this.settings);
                (this.state.read(cx).text().clone(), tab_size as usize, !buffer.is_large())
            }) else {
                return;
            };
            let colors = theme.clone();
            let lines = cx.background_spawn(async move { minimap::compute(text, language, colors, default, tab_size, highlight) }).await;
            let _ = this.update(cx, |this, cx| {
                this.minimap_lines = Some((Arc::new(lines), theme));
                cx.notify();
            });
        });
    }

    /// The minimap's lines, once laid out (for tests).
    pub fn minimap_lines(&self) -> Option<minimap::Lines> {
        self.minimap_lines.as_ref().map(|(lines, _)| lines.clone())
    }

    /// Scrolls the editor for the minimap.
    fn minimap_scroll_to(&mut self, target: ScrollTarget, cx: &mut Context<Self>) {
        self.state.update(cx, |state, cx| {
            let (Some(line_height), Some(bounds)) = (state.line_height(), state.text_bounds()) else { return };
            let line_height = f32::from(line_height);
            let map = state.display_map();
            let max_scroll = (map.display_row_count().max(1) as f32 * line_height - f32::from(bounds.size.height)).max(0.);
            let scroll = match target {
                ScrollTarget::Line(line) => map.buffer_line_to_display_row(line.max(0.) as usize) as f32 * line_height,
                ScrollTarget::Fraction(fraction) => fraction * max_scroll,
            };
            let x = state.scroll_offset().x;
            state.set_scroll_offset(point(x, px(-scroll.clamp(0., max_scroll))), cx);
        });
    }

    /// A press on the minimap: on the slider it starts dragging it; elsewhere that line is scrolled to
    /// the middle of the editor (and dragging goes on from there).
    fn minimap_mouse_down(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        let Some((bounds, geometry)) = self.minimap_painted.get() else { return };
        let y = f32::from(position.y - bounds.origin.y);
        if geometry.on_slider(y) {
            self.minimap_grab = y - geometry.slider_top();
        } else {
            self.minimap_grab = geometry.slider_height() / 2.;
            self.minimap_scroll_to(geometry.target_for_click(y), cx);
        }
    }

    fn minimap_drag_to(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        let Some((bounds, geometry)) = self.minimap_painted.get() else { return };
        let top = f32::from(position.y - bounds.origin.y) - self.minimap_grab;
        self.minimap_scroll_to(geometry.target_for_slider_top(top), cx);
    }

    /// The minimap column at the right of the editor: the lines, what differs from Git along its left
    /// edge (as VS Code shows it), the cursor line, and the slider over the lines the editor shows.
    fn minimap(&self, cx: &mut Context<Self>) -> AnyElement {
        let state = self.state.clone();
        let painted = self.minimap_painted.clone();
        let lines = self.minimap_lines();
        let marks = self.buffers.read(cx).line_marks(self.buffer.read(cx).path());
        let theme = cx.theme();
        let (added, modified, deleted) = (theme.green, theme.blue, theme.red);
        let dragging = cx.has_active_drag();
        let slider = theme.foreground.opacity(if dragging { 0.3 } else if self.minimap_hovered { 0.22 } else { 0.13 });
        let cursor_color = theme.foreground.opacity(0.18);
        let id = cx.entity_id();
        let layer = canvas(
            move |bounds, _, cx| {
                let state = state.read(cx);
                (minimap_geometry(state, f32::from(bounds.size.height)), state.cursor_position().line as usize)
            },
            move |bounds, (geometry, cursor_line), window, _| {
                let Some(geometry) = geometry else {
                    painted.set(None);
                    return;
                };
                painted.set(Some((bounds, geometry)));
                let scroll = geometry.content_scroll();
                let line_top = |line: usize| bounds.origin.y + px(line as f32 * minimap::LINE_HEIGHT - scroll);
                window.with_content_mask(Some(ContentMask { bounds }), |window| {
                    if let Some(lines) = &lines {
                        let first = (scroll / minimap::LINE_HEIGHT) as usize;
                        let count = (geometry.height / minimap::LINE_HEIGHT).ceil() as usize + 1;
                        for (index, runs) in lines.iter().enumerate().skip(first).take(count) {
                            let y = line_top(index);
                            for run in runs {
                                let x = bounds.origin.x + px(minimap::PADDING + run.column as f32 * minimap::COLUMN_WIDTH);
                                let width = px(run.len as f32 * minimap::COLUMN_WIDTH);
                                window.paint_quad(fill(Bounds::new(point(x, y), size(width, px(minimap::LINE_HEIGHT))), run.color.opacity(0.7)));
                            }
                        }
                    }
                    if let Some(marks) = &marks {
                        let (first, last) = (scroll / minimap::LINE_HEIGHT, (scroll + geometry.height) / minimap::LINE_HEIGHT);
                        for mark in marks.iter().filter(|mark| mark.lines.end as f32 >= first && mark.lines.start as f32 <= last) {
                            let (color, height) = match mark.change {
                                LineChange::Added => (added, (mark.lines.end - mark.lines.start) as f32 * minimap::LINE_HEIGHT),
                                LineChange::Modified => (modified, (mark.lines.end - mark.lines.start) as f32 * minimap::LINE_HEIGHT),
                                // Deleted lines take no room: a short mark where they were.
                                LineChange::Deleted => (deleted, minimap::LINE_HEIGHT),
                            };
                            let top = line_top(mark.lines.start as usize) - if mark.change == LineChange::Deleted { px(minimap::LINE_HEIGHT / 2.) } else { px(0.) };
                            window.paint_quad(fill(Bounds::new(point(bounds.origin.x, top), size(px(minimap::CHANGE_WIDTH), px(height.max(minimap::LINE_HEIGHT)))), color));
                        }
                    }
                    window.paint_quad(fill(Bounds::new(point(bounds.origin.x, line_top(cursor_line)), size(bounds.size.width, px(minimap::LINE_HEIGHT))), cursor_color));
                    let slider_bounds = Bounds::new(point(bounds.origin.x, bounds.origin.y + px(geometry.slider_top())), size(bounds.size.width, px(geometry.slider_height())));
                    window.paint_quad(fill(slider_bounds, slider));
                });
            },
        )
        .size_full();
        div()
            .id("editor-minimap")
            .test_support()
            .w(px(minimap::WIDTH))
            .flex_none()
            .h_full()
            .child(layer)
            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                this.minimap_hovered = *hovered;
                cx.notify();
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.minimap_mouse_down(event.position, cx);
                }),
            )
            .on_drag(SliderDrag(id), |drag, _, _, cx| cx.new(|_| drag.clone()))
            .on_drag_move::<SliderDrag>(cx.listener(move |this, event: &DragMoveEvent<SliderDrag>, _, cx| {
                if event.drag(cx).0 == id {
                    this.minimap_drag_to(event.event.position, cx);
                }
            }))
            .on_scroll(cx.listener(|this, event: &ScrollEvent, _, cx| {
                this.state.update(cx, |state, cx| {
                    let Some(line_height) = state.line_height() else { return };
                    let delta = event.delta.pixel_delta(line_height);
                    let offset = state.scroll_offset();
                    state.set_scroll_offset(point(offset.x, offset.y + delta.y), cx);
                });
            }))
            .into_any_element()
    }

    /// The file's `.editorconfig` changed what its indentation should be.
    fn apply_indentation(&mut self, cx: &mut Context<Self>) {
        let (tab_size, spaces) = self.buffer.read(cx).indentation(&self.settings);
        self.state.update(cx, |state, cx| state.set_tab_size(TabSize { tab_size: tab_size as usize, hard_tabs: !spaces }, cx));
    }

    /// Jumps to the pending position for this file, if there is one and its content has been loaded.
    fn apply_reveal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // A position belongs to a view showing the text.
        if self.image.is_some() || !self.buffer.read(cx).is_ready() {
            return;
        }
        let path = self.buffer.read(cx).path().to_string();
        let Some(reveal) = self.buffers.update(cx, |buffers, _| buffers.take_reveal(&path)) else { return };
        self.reveal(&reveal, window, cx);
    }

    pub fn reveal(&mut self, reveal: &Reveal, window: &mut Window, cx: &mut Context<Self>) {
        self.state.update(cx, |state, cx| {
            let line = reveal.line.saturating_sub(1);
            let text = state.text().clone();
            let line_start = text.line_start_offset(line as usize);
            let line_text = text.slice_line(line as usize).to_string();
            // The column is counted in characters; the editor uses byte offsets.
            let byte_at = |chars: u32| line_text.char_indices().nth(chars as usize).map_or(line_text.len(), |(index, _)| index);
            let start = line_start + byte_at(reveal.column);
            state.set_cursor_position(text.offset_to_position(start), window, cx);
            if let Some(length) = reveal.length.filter(|length| *length > 0) {
                let end = line_start + byte_at(reveal.column + length);
                state.set_selected_range(start..end, cx);
            }
            state.focus(window, cx);
        });
    }

    /// Moves the cursor to a position and scrolls it into view without taking focus: a preview while
    /// moving through a list (Go to Symbol), which keeps the keyboard.
    pub fn preview_reveal(&mut self, reveal: &Reveal, _: &mut Window, cx: &mut Context<Self>) {
        self.state.update(cx, |state, cx| {
            let line = reveal.line.saturating_sub(1);
            let text = state.text().clone();
            let line_start = text.line_start_offset(line as usize);
            let line_text = text.slice_line(line as usize).to_string();
            let at = line_start + line_text.char_indices().nth(reveal.column as usize).map_or(line_text.len(), |(index, _)| index);
            // Not `set_cursor_position`: that also focuses the editor, which would take the keys from the list.
            state.set_selected_range(at..at, cx);
        });
    }

    /// Puts back a selection saved earlier (after a cancelled preview) and focuses the editor.
    pub fn restore_selection(&mut self, range: std::ops::Range<usize>, window: &mut Window, cx: &mut Context<Self>) {
        self.state.update(cx, |state, cx| {
            state.set_selected_range(range, cx);
            state.focus(window, cx);
        });
    }

    /// The end-of-line hint painted in the last frame and its bounds in the window.
    pub fn painted_line_hint(&self) -> Option<(SharedString, Bounds<Pixels>)> {
        self.painted_hint.borrow().clone()
    }

    /// The hint for the cursor line from the installed provider (e.g. inline blame).
    fn cursor_line_hint(&self, cx: &App) -> Option<(usize, SharedString)> {
        let buffer = self.buffer.read(cx);
        if buffer.is_large() {
            return None;
        }
        let row = self.state.read(cx).cursor_position().line;
        let hint = self.buffers.read(cx).line_hint(buffer.path(), row, cx)?;
        Some((row as usize, hint))
    }

    /// A layer on top of the editor that paints the hint at the end of the cursor line, slightly spaced from the text.
    fn line_hint_layer(&self, row: usize, text: SharedString, family: SharedString, font_size: Pixels, color: Hsla) -> impl IntoElement {
        let state = self.state.clone();
        let painted = self.painted_hint.clone();
        canvas(
            move |_, window, cx| state.update(cx, |state, cx| line_end(state, row, window, cx)),
            move |_, end, window, cx| {
                let Some(LineEnd { origin, line_height, clip }) = end else { return };
                let run = TextRun { len: text.len(), font: font(family), color, background_color: None, underline: None, strikethrough: None };
                let line = window.text_system().shape_line(text.clone(), font_size, &[run], None);
                let origin = point(origin.x + font_size * 2.5, origin.y);
                window.with_content_mask(Some(ContentMask { bounds: clip }), |window| {
                    let _ = line.paint(origin, line_height, TextAlign::Left, None, window, cx);
                });
                *painted.borrow_mut() = Some((text, Bounds::new(origin, size(line.width, line_height))));
            },
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full()
    }

    /// The annotation column (e.g. blame) beside the editor: each run of lines shows its text at its first
    /// visible line, with a thin line between runs; clicking a run calls the column's handler.
    fn annotation_column(&self, column: AnnotationColumn, family: SharedString, font_size: Pixels, cx: &App) -> AnyElement {
        let state = self.state.clone();
        let painted = self.annotation_rows.clone();
        let (text_color, rule_color, background) = (cx.theme().muted_foreground, cx.theme().border, cx.theme().background);
        let annotations = column.annotations.clone();
        let text_size = font_size * 0.85;
        let layer = canvas(
            move |_, window, cx| state.update(cx, |state, cx| visible_lines(state, window, cx)),
            move |bounds, lines, window, cx| {
                let Some((lines, line_height)) = lines else { return };
                *painted.borrow_mut() = lines.clone();
                window.with_content_mask(Some(ContentMask { bounds }), |window| {
                    let mut previous: Option<usize> = None;
                    for (line, top) in &lines {
                        let index = annotations.partition_point(|a| a.start_line + a.line_count <= *line);
                        let Some(annotation) = annotations.get(index).filter(|a| *line >= a.start_line) else {
                            previous = None;
                            continue;
                        };
                        if previous == Some(index) {
                            continue;
                        }
                        // A new run: a rule above it (unless it starts above the view) and its text.
                        if annotation.start_line == *line && previous.is_some() {
                            window.paint_quad(gpui_kit::fill(Bounds::new(point(bounds.origin.x, *top), size(bounds.size.width, px(1.))), rule_color));
                        }
                        let run = TextRun { len: annotation.text.len(), font: font(family.clone()), color: text_color, background_color: None, underline: None, strikethrough: None };
                        let shaped = window.text_system().shape_line(annotation.text.clone(), text_size, &[run], None);
                        let _ = shaped.paint(point(bounds.origin.x + px(8.), *top), line_height, TextAlign::Left, None, window, cx);
                        previous = Some(index);
                    }
                });
            },
        )
        .size_full();
        let rows = self.annotation_rows.clone();
        let (annotations, on_click) = (column.annotations.clone(), column.on_click.clone());
        div()
            .id("annotation-column")
            .test_support()
            .flex_none()
            .w(px(ANNOTATION_WIDTH))
            .h_full()
            .bg(background)
            .border_r_1()
            .border_color(rule_color)
            .cursor_pointer()
            .child(layer)
            .on_mouse_down(MouseButton::Left, move |event, window, cx| {
                // The painted line whose top is the last one above the click.
                let line = rows.borrow().iter().rev().find(|(_, top)| *top <= event.position.y).map(|(line, _)| *line);
                let Some(line) = line else { return };
                let annotation = annotations.iter().find(|a| line >= a.start_line && line < a.start_line + a.line_count).cloned();
                if let Some(annotation) = annotation {
                    on_click(&annotation.id, window, cx);
                }
            })
            .into_any_element()
    }

    /// Signature help above the cursor, if the language server gave some for this editor. Placed from the
    /// cursor of the last frame; the editor redraws when the cursor moves.
    fn signature_popup(&self, family: SharedString, font_size: Pixels, cx: &App) -> Option<AnyElement> {
        let popup = self.buffers.read(cx).signature(self.state.entity_id())?.clone();
        let (cursor, _) = self.state.read(cx).cursor_layout()?;
        let theme = cx.theme();
        let active = popup.active.clone().filter(|range| range.start < range.end && popup.label.get(range.clone()).is_some());
        let highlights: Vec<(std::ops::Range<usize>, HighlightStyle)> =
            active.map(|range| (range, HighlightStyle { font_weight: Some(FontWeight::BOLD), color: Some(theme.primary), ..Default::default() })).into_iter().collect();
        let content = v_flex()
            .id("signature-help")
            .max_w(px(640.))
            .px_2()
            .py_1()
            .gap_1()
            .bg(theme.popover)
            .border_1()
            .border_color(theme.border)
            .rounded(theme.radius)
            .shadow_md()
            .child(
                h_flex()
                    .gap_2()
                    .children(popup.overload.map(|(index, count)| div().text_xs().text_color(theme.muted_foreground).child(format!("{}/{count}", index + 1))))
                    .child(div().font_family(family).text_size(font_size * 0.9).child(StyledText::new(popup.label).with_highlights(highlights))),
            )
            .children(popup.documentation.filter(|text| !text.trim().is_empty()).map(|text| div().text_xs().text_color(theme.muted_foreground).child(text)));
        Some(deferred(anchored().position(point(cursor.origin.x, cursor.origin.y - px(2.))).anchor(Anchor::BottomLeft).snap_to_window().child(content)).with_priority(1).into_any_element())
    }

    /// The cursor position (line and column starting at 1) and the number of selected characters.
    pub fn cursor_info(&self, cx: &App) -> (u32, u32, usize) {
        let state = self.state.read(cx);
        let Position { line, character } = state.cursor_position();
        let range = state.selected_range();
        let selected = if range.is_empty() { 0 } else { state.text().slice(range).chars().count() };
        (line + 1, character + 1, selected)
    }

    fn render_message(&self, message: impl Into<SharedString>, action: Option<Button>, cx: &mut Context<Self>) -> gpui_kit::AnyElement {
        v_flex()
            .size_full()
            .items_center()
            .justify_center()
            .gap_3()
            .text_color(cx.theme().muted_foreground)
            .child(div().child(message.into()))
            .children(action)
            .into_any_element()
    }
}

impl Focusable for FileView {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        match &self.image {
            Some(image) => image.focus_handle(cx),
            None => self.state.focus_handle(cx),
        }
    }
}

impl Render for FileView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let buffer = self.buffer.read(cx);
        let status = buffer.status().clone();
        let conflict = buffer.has_conflict();
        let read_only = buffer.is_read_only();
        let name = buffer.file_name().to_string();
        let font = resolve_font(&self.settings.font_family, cx).unwrap_or_else(|| cx.theme().mono_font_family.clone());
        let font_size = px(self.settings.font_size.clamp(8, 40) as f32);

        // An image file is shown by its picture view, which reads the file itself (it is usually not text).
        let picture = self.image.clone().filter(|_| matches!(status, BufferStatus::Ready | BufferStatus::Binary { .. }));
        let body = match picture {
            Some(picture) => picture.into_any_element(),
            None => match status {
                BufferStatus::Loading => v_flex().size_full().items_center().justify_center().child(Spinner::new()).into_any_element(),
                BufferStatus::Binary { size } => self.render_message(format!("{name} is a binary file ({}) and cannot be shown in the editor.", format_size(size)), None, cx),
                BufferStatus::TooLarge { size } => self.render_message(format!("{name} is too large to open ({}).", format_size(size)), None, cx),
                BufferStatus::Error(message) => {
                    let retry = Button::new("file-retry").label("Try Again").outline().on_click(cx.listener(|this, _, window, cx| {
                        this.buffer.update(cx, |buffer, cx| buffer.reload(window, cx));
                    }));
                    self.render_message(format!("Could not open {name}: {message}"), Some(retry), cx)
                }
                BufferStatus::Ready => {
                    *self.painted_hint.borrow_mut() = None;
                    let color = cx.theme().muted_foreground.opacity(0.6);
                    let hint = self.cursor_line_hint(cx).map(|(row, text)| self.line_hint_layer(row, text, font.clone(), font_size, color));
                    let signature = self.signature_popup(font.clone(), font_size, cx);
                    let annotations = self.buffers.read(cx).annotation_column(self.buffer.read(cx).path(), cx).map(|column| self.annotation_column(column, font.clone(), font_size, cx));
                    let editor = div()
                        .relative()
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        // Escape closes signature help; the editor still gets the key (e.g. to close completions).
                        .capture_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                            if event.keystroke.key == "escape" {
                                let state = this.state.entity_id();
                                this.buffers.update(cx, |buffers, cx| buffers.set_signature(state, None, cx));
                            }
                        }))
                        .child({
                            let state = self.state.clone();
                            Editor::new(&self.state)
                                .readonly(read_only)
                                .bordered(false)
                                .p_0()
                                .h(relative(1.))
                                .font_family(font)
                                .text_size(font_size)
                                .context_menu(move |menu, window, cx| super::context_menu::build(&state, menu, window, cx))
                        })
                        .children(hint)
                        .children(signature);
                    let breadcrumbs = self.breadcrumbs(cx);
                    let minimap = self.settings.minimap.then(|| self.minimap(cx));
                    v_flex().size_full().children(breadcrumbs).child(h_flex().w_full().flex_1().min_h_0().children(annotations).child(editor).children(minimap)).into_any_element()
                }
            },
        };

        v_flex()
            .size_full()
            .bg(cx.theme().background)
            .children(conflict.then(|| {
                h_flex()
                    .w_full()
                    .flex_none()
                    .px_3()
                    .py_1()
                    .gap_2()
                    .text_sm()
                    .bg(cx.theme().warning.opacity(0.15))
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .child(div().flex_1().child("This file changed on disk while you have unsaved changes."))
                    .child(Button::new("file-conflict-reload").label("Reload from Disk").xsmall().outline().on_click(cx.listener(|this, _, window, cx| {
                        this.buffer.update(cx, |buffer, cx| buffer.reload(window, cx));
                    })))
                    .child(Button::new("file-conflict-overwrite").label("Overwrite").xsmall().outline().on_click(cx.listener(|this, _, window, cx| {
                        this.buffer.update(cx, |buffer, cx| buffer.overwrite(window, cx)).detach();
                    })))
            }))
            .child(div().flex_1().min_h_0().w_full().child(body))
    }
}

/// The tab content for the `file` kind.
pub struct FileTab {
    pub view: Entity<FileView>,
    pub buffer: Entity<Buffer>,
}

impl TabContent for FileTab {
    fn view(&self) -> gpui_kit::AnyView {
        self.view.clone().into()
    }

    fn focus(&self, window: &mut Window, cx: &mut App) {
        if let Some(image) = self.view.read(cx).image.clone() {
            image.focus_handle(cx).focus(window, cx);
            return;
        }
        let state = self.view.read(cx).state.clone();
        state.update(cx, |state, cx| state.focus(window, cx));
    }

    fn is_dirty(&self, cx: &App) -> bool {
        self.buffer.read(cx).is_dirty()
    }

    fn can_close(&self, window: &mut Window, cx: &mut App) -> Task<bool> {
        if !self.buffer.read(cx).is_dirty() {
            return Task::ready(true);
        }
        let name = self.buffer.read(cx).file_name().to_string();
        let answer = overlay::choose(
            "Unsaved changes",
            format!("Save the changes you made to {name}? Your changes will be lost if you don't save them."),
            vec![Choice::new("cancel", "Cancel"), Choice::new("discard", "Don't Save").danger(), Choice::new("save", "Save").primary()],
            window,
            cx,
        );
        let buffer = self.buffer.clone();
        let state = self.view.read(cx).state.clone();
        window.spawn(cx, async move |cx| match answer.await {
            Some("save") => match buffer.update_in(cx, |buffer, window, cx| buffer.save(window, cx)) {
                Ok(task) => task.await,
                Err(_) => false,
            },
            Some("discard") => {
                // The buffer may outlive this tab (e.g. a Markdown preview holds it): it must not keep what was discarded.
                let _ = buffer.update_in(cx, |buffer, window, cx| buffer.discard_changes(&state, window, cx));
                true
            }
            _ => false,
        })
    }

    fn observe(&self, on_change: Rc<dyn Fn(&mut App)>, cx: &mut App) -> Option<Subscription> {
        Some(cx.observe(&self.buffer, move |_, cx| on_change(cx)))
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
}
