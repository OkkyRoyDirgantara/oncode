//! Quick Open's `:` (Go to Line): the line, and optionally the column, typed after `:` in the active file. The
//! editor shows it while typing; Enter goes there, and closing without a pick returns to where the cursor was.

use std::rc::Rc;

use gpui_kit::component::input::RopeExt as _;
use gpui_kit::{App, Task, Window};

use super::Reveal;
use crate::quick_access::message_mode;
use crate::quick_pick::{OnPick, PickItem, QuickPickOptions};
use crate::workbench::Workbench;

/// `12`, `12:5` or `12,5`: the line and the column (from 1).
pub fn parse_line(query: &str) -> Option<(u32, Option<u32>)> {
    let query = query.trim();
    let (line, column) = match query.split_once([':', ',']) {
        Some((line, column)) => (line.trim(), Some(column.trim())),
        None => (query, None),
    };
    let line = line.parse::<u32>().ok().filter(|n| *n > 0)?;
    match column {
        None | Some("") => Some((line, None)),
        Some(column) => Some((line, Some(column.parse::<u32>().ok().filter(|n| *n > 0)?))),
    }
}

/// The one item for what follows `:`, in a file of `lines` lines whose cursor is at `line`:`column`. A line past
/// the end goes to the last one.
pub fn line_item(query: &str, line: u32, column: u32, lines: u32) -> PickItem {
    match parse_line(query) {
        Some((target, target_column)) => {
            let target = target.min(lines.max(1));
            let label = match target_column {
                Some(column) => format!("Go to line {target}, character {column}"),
                None => format!("Go to line {target}"),
            };
            PickItem::new(label, format!("{target}:{}", target_column.unwrap_or(1)))
        }
        None if query.trim().is_empty() => PickItem::message(format!("Current line: {line}, Character: {column}. Type a line number between 1 and {lines} to navigate to.")),
        None => PickItem::message(format!("Type a line number between 1 and {lines}, optionally followed by :column.")),
    }
}

fn reveal_of(value: &str) -> Option<Reveal> {
    let (line, column) = value.split_once(':')?;
    Some(Reveal { line: line.parse().ok()?, column: column.parse::<u32>().ok()?.saturating_sub(1), length: None })
}

pub(crate) fn line_mode(window: &mut Window, cx: &mut App) -> (QuickPickOptions, OnPick) {
    let active = Workbench::for_window(window, cx).and_then(|workbench| super::active_text_file(workbench.read(cx), cx));
    let Some((view, _, state)) = active else { return message_mode("Open a text file first to go to a line.") };
    let original = state.read(cx).selected_range();
    let current = view.clone();
    let search = move |query: String, cx: &mut App| -> Task<Vec<PickItem>> {
        let view = current.read(cx);
        let (line, column, _) = view.cursor_info(cx);
        let lines = view.state().read(cx).text().lines_len().max(1) as u32;
        Task::ready(vec![line_item(&query, line, column, lines)])
    };
    let preview = view.downgrade();
    let options = QuickPickOptions::with_search("Go to line", search).on_highlight(move |item, window, cx| {
        if let Some(reveal) = reveal_of(&item.value) {
            let _ = preview.update(cx, |view, cx| view.preview_reveal(&reveal, window, cx));
        }
    });
    let target = view.downgrade();
    let on_pick: OnPick = Rc::new(move |item, window, cx| {
        let _ = target.update(cx, |view, cx| match item.as_ref().and_then(|item| reveal_of(&item.value)) {
            Some(reveal) => view.reveal(&reveal, window, cx),
            None => view.restore_selection(original.clone(), window, cx),
        });
    });
    (options, on_pick)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_and_column_are_read_after_the_colon() {
        assert_eq!(parse_line("12"), Some((12, None)));
        assert_eq!(parse_line(" 12:5 "), Some((12, Some(5))));
        assert_eq!(parse_line("12,5"), Some((12, Some(5))));
        assert_eq!(parse_line("12:"), Some((12, None)), "still typing");
        for bad in ["", "x", "0", "12:x", "-3"] {
            assert_eq!(parse_line(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn the_item_goes_to_the_line_or_says_what_to_type() {
        let item = line_item("40:3", 1, 1, 30);
        assert_eq!((item.label.as_ref(), item.value.as_str()), ("Go to line 30, character 3", "30:3"), "past the end: the last line");
        assert_eq!(line_item("7", 1, 1, 30).value, "7:1");
        let help = line_item("", 4, 2, 30);
        assert!(help.value.is_empty() && help.label.contains("Current line: 4, Character: 2") && help.label.contains("between 1 and 30"));
        assert!(line_item("abc", 1, 1, 30).value.is_empty());
        assert_eq!(reveal_of("7:3").map(|r| (r.line, r.column)), Some((7, 2)));
    }
}
