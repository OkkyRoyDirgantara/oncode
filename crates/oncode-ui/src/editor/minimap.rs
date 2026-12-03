//! The minimap at the right of the editor, as in VS Code: every line drawn small, a block per word in its
//! syntax color, lines that differ from Git marked at its left edge (green added, blue modified, red
//! deleted), and a slider over the lines the editor shows. Clicking scrolls there, dragging the slider
//! scrolls along, and the mouse wheel scrolls the editor.
//!
//! The lines are laid out on a background thread with a highlighter of their own (the editor's is not
//! reachable), after the file is loaded and a little after each edit. The geometry below is pure, so the
//! mapping between the editor's scroll position and the slider is tested without a window.

use std::ops::Range;
use std::sync::Arc;

use gpui_kit::component::highlighter::{HighlightTheme, SyntaxHighlighter};
use gpui_kit::component::input::Rope;
use gpui_kit::{div, Hsla, IntoElement, Render};

/// Width of the minimap column.
pub const WIDTH: f32 = 100.;
/// Height of a line in the minimap.
pub const LINE_HEIGHT: f32 = 2.;
/// Width of a column (a character) in the minimap.
pub const COLUMN_WIDTH: f32 = 1.;
/// Space left of the drawn text; what differs from Git is marked in it.
pub const PADDING: f32 = 6.;
/// Width of the marks for lines that differ from Git, at the left edge.
pub const CHANGE_WIDTH: f32 = 3.;
/// Columns drawn; the rest of a longer line is cut, as VS Code's `minimap.maxColumn` does.
pub const MAX_COLUMNS: usize = ((WIDTH - PADDING) / COLUMN_WIDTH) as usize;
/// The slider is never shorter than this, so it can still be grabbed in a long file.
const MIN_SLIDER: f32 = 8.;

/// Visible characters next to each other on one line, in one color.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Run {
    pub column: u16,
    pub len: u16,
    pub color: Hsla,
}

/// The runs of every line of a file.
pub type Lines = Arc<Vec<Vec<Run>>>;

/// The runs of every line of `text`: characters other than whitespace, colored by `styles` (byte ranges
/// of `text` with their color, in order, gaps allowed) and `default` elsewhere. A tab moves to the next
/// multiple of `tab_size` columns.
pub fn layout(text: &str, styles: &[(Range<usize>, Hsla)], default: Hsla, tab_size: usize) -> Vec<Vec<Run>> {
    let tab_size = tab_size.max(1);
    let mut lines = Vec::new();
    let mut style = 0;
    let mut offset = 0;
    for line in text.split('\n') {
        let mut runs: Vec<Run> = Vec::new();
        let mut column = 0usize;
        for (index, ch) in line.char_indices() {
            if column >= MAX_COLUMNS {
                break;
            }
            match ch {
                '\t' => column += tab_size - column % tab_size,
                '\r' => {}
                ch if ch.is_whitespace() => column += 1,
                _ => {
                    let at = offset + index;
                    while style < styles.len() && styles[style].0.end <= at {
                        style += 1;
                    }
                    let color = styles.get(style).filter(|(range, _)| range.start <= at).map_or(default, |(_, color)| *color);
                    match runs.last_mut() {
                        Some(run) if run.column as usize + run.len as usize == column && run.color == color => run.len += 1,
                        _ => runs.push(Run { column: column as u16, len: 1, color }),
                    }
                    column += 1;
                }
            }
        }
        lines.push(runs);
        offset += line.len() + 1;
    }
    lines
}

/// Highlights `text` as `language` and lays it out (see [`layout`]); meant for a background thread. Without
/// `highlight` (very large files) every word gets `default`.
pub fn compute(text: Rope, language: &str, theme: Arc<HighlightTheme>, default: Hsla, tab_size: usize, highlight: bool) -> Vec<Vec<Run>> {
    let source = text.to_string();
    let styles: Vec<(Range<usize>, Hsla)> = if highlight && language != "text" {
        let mut highlighter = SyntaxHighlighter::new(language);
        highlighter.update(None, &text, None);
        highlighter.styles(&(0..source.len()), &*theme).into_iter().filter_map(|(range, style)| style.color.map(|color| (range, color))).collect()
    } else {
        Vec::new()
    };
    layout(&source, &styles, default, tab_size)
}

/// Where the editor stands, as the minimap needs it. Lines are the file's lines (from 0); the editor's
/// rows can be more (wrapped lines) or fewer (folded ones).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Geometry {
    /// Height of the minimap column.
    pub height: f32,
    /// Lines in the file.
    pub lines: usize,
    /// The first line shown in the editor.
    pub top_line: f32,
    /// How many lines the editor shows.
    pub visible_lines: f32,
    /// How far the editor is scrolled, from 0 (top) to 1 (as far as it goes).
    pub scroll_fraction: f32,
}

/// Where to scroll the editor.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ScrollTarget {
    /// So that this line is at the top.
    Line(f32),
    /// To this fraction of the way down.
    Fraction(f32),
}

impl Geometry {
    pub fn content_height(&self) -> f32 {
        self.lines as f32 * LINE_HEIGHT
    }

    /// Whether every line fits in the minimap; otherwise the minimap scrolls along with the editor.
    fn fits(&self) -> bool {
        self.content_height() <= self.height
    }

    pub fn slider_height(&self) -> f32 {
        (self.visible_lines * LINE_HEIGHT).max(MIN_SLIDER).min(self.height)
    }

    /// The top of the slider in the minimap. When the lines do not fit, the slider moves over the whole
    /// height as the editor scrolls from top to bottom, and the drawn lines scroll under it to match.
    pub fn slider_top(&self) -> f32 {
        if self.fits() {
            self.top_line * LINE_HEIGHT
        } else {
            self.scroll_fraction.clamp(0., 1.) * (self.height - self.slider_height()).max(0.)
        }
    }

    /// How far the drawn lines are scrolled up, so the slider sits over the lines it stands for.
    pub fn content_scroll(&self) -> f32 {
        if self.fits() {
            0.
        } else {
            (self.top_line * LINE_HEIGHT - self.slider_top()).clamp(0., self.content_height() - self.height)
        }
    }

    /// The line drawn at `y` (from the top of the minimap).
    pub fn line_at(&self, y: f32) -> usize {
        let line = ((y + self.content_scroll()) / LINE_HEIGHT).floor().max(0.) as usize;
        line.min(self.lines.saturating_sub(1))
    }

    pub fn on_slider(&self, y: f32) -> bool {
        let top = self.slider_top();
        y >= top && y <= top + self.slider_height()
    }

    /// Where to scroll for a click at `y` outside the slider: that line in the middle of the editor.
    pub fn target_for_click(&self, y: f32) -> ScrollTarget {
        ScrollTarget::Line((self.line_at(y) as f32 - self.visible_lines / 2.).max(0.))
    }

    /// Where to scroll for the slider's top to be at `top` (while it is dragged).
    pub fn target_for_slider_top(&self, top: f32) -> ScrollTarget {
        if self.fits() {
            ScrollTarget::Line((top / LINE_HEIGHT).clamp(0., self.lines.saturating_sub(1) as f32))
        } else {
            let range = (self.height - self.slider_height()).max(1.);
            ScrollTarget::Fraction((top / range).clamp(0., 1.))
        }
    }
}

/// The value carried while the slider is dragged: the editor (its view) whose minimap it is.
#[derive(Clone)]
pub struct SliderDrag(pub gpui_kit::EntityId);

impl Render for SliderDrag {
    fn render(&mut self, _: &mut gpui_kit::Window, _: &mut gpui_kit::Context<Self>) -> impl IntoElement {
        div()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::hsla;

    fn color(n: f32) -> Hsla {
        hsla(n, 0.5, 0.5, 1.)
    }

    #[test]
    fn words_become_runs_in_their_colors() {
        let text = "fn main() {\n\tlet x = 1;\n}";
        // `fn` and `let` are keywords; everything else has no style.
        let styles = [(0..2, color(0.1)), (13..16, color(0.1))];
        let lines = layout(text, &styles, color(0.9), 4);
        assert_eq!(lines.len(), 3);
        assert_eq!(
            lines[0],
            [Run { column: 0, len: 2, color: color(0.1) }, Run { column: 3, len: 6, color: color(0.9) }, Run { column: 10, len: 1, color: color(0.9) }],
            "fn | main() | {{"
        );
        // The tab moves to column 4.
        assert_eq!(lines[1][0], Run { column: 4, len: 3, color: color(0.1) });
        assert_eq!(lines[1].iter().map(|r| r.column).collect::<Vec<_>>(), [4, 8, 10, 12]);
        assert_eq!(lines[2], [Run { column: 0, len: 1, color: color(0.9) }]);
    }

    #[test]
    fn long_lines_are_cut_and_empty_lines_have_no_runs() {
        let long = "x".repeat(MAX_COLUMNS + 50);
        let lines = layout(&format!("{long}\n\n  \r\n"), &[], color(0.), 4);
        assert_eq!(lines[0], [Run { column: 0, len: MAX_COLUMNS as u16, color: color(0.) }]);
        assert!(lines[1].is_empty() && lines[2].is_empty() && lines[3].is_empty());
    }

    #[test]
    fn a_short_file_puts_the_slider_on_its_lines() {
        let geometry = Geometry { height: 400., lines: 50, top_line: 10., visible_lines: 20., scroll_fraction: 0.5 };
        assert_eq!(geometry.content_scroll(), 0.);
        assert_eq!(geometry.slider_top(), 20.);
        assert_eq!(geometry.slider_height(), 40.);
        assert!(geometry.on_slider(30.) && !geometry.on_slider(70.));
        assert_eq!(geometry.line_at(31.), 15);
        assert_eq!(geometry.line_at(399.), 49, "below the last line is the last line");
        assert_eq!(geometry.target_for_slider_top(40.), ScrollTarget::Line(20.));
        assert_eq!(geometry.target_for_click(60.), ScrollTarget::Line(20.), "line 30 in the middle");
    }

    #[test]
    fn a_long_file_scrolls_the_minimap_with_the_editor() {
        // 1,000 lines are 2,000 px tall in a 400 px minimap.
        let top = Geometry { height: 400., lines: 1000, top_line: 0., visible_lines: 40., scroll_fraction: 0. };
        assert_eq!((top.slider_top(), top.content_scroll()), (0., 0.));
        let bottom = Geometry { top_line: 960., scroll_fraction: 1., ..top };
        assert_eq!(bottom.slider_top(), 320.);
        assert_eq!(bottom.content_scroll(), 1600., "the last lines are drawn at the bottom");
        assert_eq!(bottom.line_at(399.), 999);
        // Halfway: the slider is halfway down its track, over the lines it stands for.
        let middle = Geometry { top_line: 480., scroll_fraction: 0.5, ..top };
        assert_eq!(middle.slider_top(), 160.);
        assert_eq!(middle.line_at(middle.slider_top()), 480);
        // Dragging the slider's top over its track scrolls from top to bottom.
        assert_eq!(middle.target_for_slider_top(0.), ScrollTarget::Fraction(0.));
        assert_eq!(middle.target_for_slider_top(160.), ScrollTarget::Fraction(0.5));
        assert_eq!(middle.target_for_slider_top(1000.), ScrollTarget::Fraction(1.));
    }

    #[test]
    fn the_slider_can_be_grabbed_in_a_very_long_file() {
        let geometry = Geometry { height: 400., lines: 100_000, top_line: 0., visible_lines: 2., scroll_fraction: 0. };
        assert_eq!(geometry.slider_height(), MIN_SLIDER);
    }
}
