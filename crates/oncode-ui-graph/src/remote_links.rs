//! "Open on Remote" and "Copy Permalink": links to the active file (with the selected lines) or to a
//! commit on GitHub or GitLab. The link uses the commit's sha, so it keeps showing the same text after
//! the branch moves on.

use gpui_kit::{App, ClipboardItem, Entity, Window};
use oncode_core::api::forge::{forge_web_link, WebLink, WebLinkTarget};
use oncode_core::api::git;
use oncode_ui::editor::active_file;
use oncode_ui::{overlay, spawn_core, Workbench};

use crate::paths::{self, locate_in_repo};
use crate::store::GraphStore;

/// What to do with a link.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkUse {
    Open,
    Copy,
}

/// The lines (from 1) covered by a selection of `text`; a selection that ends at the start of a line does
/// not include that line. An empty selection is the cursor's line.
pub fn selected_lines(text: &str, selection: std::ops::Range<usize>) -> (u32, u32) {
    let line_of = |offset: usize| text[..offset.min(text.len())].matches('\n').count() as u32 + 1;
    let start = line_of(selection.start);
    let end = selection.end.min(text.len());
    let end_offset = if end > selection.start && text[..end].ends_with('\n') { end - 1 } else { end };
    (start, line_of(end_offset).max(start))
}

/// Opens or copies `link`, and warns when its commit is not on the remote yet.
fn deliver(link: WebLink, usage: LinkUse, note: Option<&str>, window: &mut Window, cx: &mut App) {
    match usage {
        LinkUse::Open => cx.open_url(&link.url),
        LinkUse::Copy => {
            cx.write_to_clipboard(ClipboardItem::new_string(link.url.clone()));
            overlay::toast_info(note.map_or_else(|| "Link copied to clipboard.".to_string(), |note| format!("Link copied to clipboard. {note}")), window, cx);
        }
    }
    if !link.pushed {
        overlay::toast_warning(format!("This commit is not pushed to {} yet: the link will not work until it is.", link.remote), window, cx);
    }
}

fn request(store: &Entity<GraphStore>, root: String, target: WebLinkTarget, usage: LinkUse, note: Option<&'static str>, window: &mut Window, cx: &mut App) {
    let core = store.read(cx).env().core.clone();
    let task = spawn_core(cx, async move { forge_web_link(&core, root, target).await });
    window
        .spawn(cx, async move |cx| {
            let result = task.await;
            let _ = cx.update(|window, cx| match result {
                Ok(link) => deliver(link, usage, note, window, cx),
                Err(error) => overlay::show_error(&error, window, cx),
            });
        })
        .detach();
}

/// A link to commit `oid` (Graph menu).
pub fn commit_link(store: &Entity<GraphStore>, root: &str, oid: &str, usage: LinkUse, window: &mut Window, cx: &mut App) {
    request(store, root.to_string(), WebLinkTarget::Commit { sha: oid.to_string() }, usage, None, window, cx);
}

/// A link to a file without lines (Explorer menu); `absolute` is its path on disk.
pub fn file_link(store: &Entity<GraphStore>, absolute: &str, usage: LinkUse, window: &mut Window, cx: &mut App) {
    let roots = store.read(cx).roots();
    match locate_in_repo(roots.iter().map(String::as_str), absolute) {
        Some((root, path)) => request(store, root, WebLinkTarget::File { path, lines: None }, usage, None, window, cx),
        None => overlay::toast_info("This file is not part of an open Git repository.", window, cx),
    }
}

/// A link to the active file with the selected lines (or the cursor line). The editor's lines are mapped
/// to the lines of the file at HEAD first, since that is the text the link shows.
pub fn active_file_link(store: &Entity<GraphStore>, usage: LinkUse, window: &mut Window, cx: &mut App) {
    let Some((_, buffer, state)) = Workbench::for_window(window, cx).and_then(|w| active_file(w.read(cx), cx)) else {
        overlay::toast_info("Open a file first.", window, cx);
        return;
    };
    let path = buffer.read(cx).path().to_string();
    let roots = store.read(cx).roots();
    let Some((root, relative)) = locate_in_repo(roots.iter().map(String::as_str), &path) else {
        overlay::toast_info("This file is not part of an open Git repository.", window, cx);
        return;
    };
    let (text, selection) = {
        let state = state.read(cx);
        (state.text().to_string(), state.selected_range())
    };
    let (start, end) = selected_lines(&text, selection);
    let core = store.read(cx).env().core.clone();
    let (head_root, head_path) = (root.clone(), relative.clone());
    let head = spawn_core(cx, async move { git::git_file_at(&core, head_root, "HEAD".into(), head_path).await });
    let store = store.clone();
    window
        .spawn(cx, async move |cx| {
            let head = head.await;
            let _ = cx.update(|window, cx| match head {
                Ok(Some(head)) => {
                    let lines = paths::map_lines_to_head(&head, &text, start, end);
                    let note = lines.is_none().then_some("The selected lines are new, so the link has no line numbers.");
                    request(&store, root.clone(), WebLinkTarget::File { path: relative.clone(), lines }, usage, note, window, cx);
                }
                Ok(None) => overlay::toast_info("This file is not committed yet, so it has no link.", window, cx),
                Err(error) => overlay::toast_error(error.message, window, cx),
            });
        })
        .detach();
}

#[cfg(test)]
mod tests {
    use super::selected_lines;

    #[test]
    fn selections_become_line_ranges() {
        let text = "one\ntwo\nthree\n";
        assert_eq!(selected_lines(text, 0..0), (1, 1));
        assert_eq!(selected_lines(text, 5..5), (2, 2));
        assert_eq!(selected_lines(text, 0..9), (1, 3));
        // Ends at the start of line 3: line 3 is not included.
        assert_eq!(selected_lines(text, 4..8), (2, 2));
        assert_eq!(selected_lines(text, 0..100), (1, 3), "beyond the end");
        assert_eq!(selected_lines(text, 14..14), (4, 4), "the empty last line");
    }
}
