//! Review comments inside the diff of a pull request's changed file: each conversation is drawn under its
//! line with a marker in the gutter, pending comments of the review being written too, and the "+" button
//! on a line starts a new comment there. The diff tab asks for this content through the extension point
//! of `oncode-ui-diff` ([`oncode_ui_diff::extras`]).

use std::collections::HashMap;
use std::rc::Rc;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::diff::DiffSide;
use gpui_kit::component::{h_flex, v_flex, ActiveTheme as _, Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{div, AnyElement, App, Entity, Global, IntoElement, ParentElement as _, SharedString, Styled as _, WeakEntity, Window};
use oncode_forge::{NewReviewComment, ReviewComment, ReviewSide};
use oncode_git::DiffSource;
use oncode_ui::overlay::{self, TextPrompt};
use oncode_ui::Lucide;
use oncode_ui_diff::extras::{register_extras_provider, DiffExtras, ExtraBlock, ExtraMarker};
use oncode_ui_diff::DiffParams;

use crate::util::{now_seconds, relative_time};
use crate::views::PullRequestTab;

/// The PR tabs whose changed files are shown, by (repository root, merge base, head ref): exactly the
/// `Range` source of the diff tabs they open.
#[derive(Default)]
struct ReviewTargets(HashMap<(String, String, String), WeakEntity<PullRequestTab>>);

impl Global for ReviewTargets {}

pub(crate) fn init(cx: &mut App) {
    register_extras_provider(Rc::new(extras_for), cx);
}

/// Remembers which tab owns the diffs of `base..head` in `root`.
pub(crate) fn track(root: &str, base: &str, head: &str, tab: WeakEntity<PullRequestTab>, cx: &mut App) {
    let targets = &mut cx.default_global::<ReviewTargets>().0;
    targets.retain(|_, tab| tab.upgrade().is_some());
    targets.insert((root.to_string(), base.to_string(), head.to_string()), tab);
}

fn diff_side(side: ReviewSide) -> DiffSide {
    match side {
        ReviewSide::Left => DiffSide::Original,
        ReviewSide::Right => DiffSide::Modified,
    }
}

fn review_side(side: DiffSide) -> ReviewSide {
    if side == DiffSide::Original {
        ReviewSide::Left
    } else {
        ReviewSide::Right
    }
}

/// One conversation: its first comment decides where it is drawn.
struct Thread {
    id: String,
    side: ReviewSide,
    line: u32,
    comments: Vec<ReviewComment>,
}

/// The conversations on `path` that still have a line (outdated ones stay in the PR tab's list), in order.
fn threads(comments: &[ReviewComment], path: &str) -> Vec<Thread> {
    let mut threads: Vec<Thread> = Vec::new();
    for comment in comments.iter().filter(|c| c.path == path) {
        match threads.iter_mut().find(|t| t.id == comment.thread) {
            Some(thread) => thread.comments.push(comment.clone()),
            None => {
                let Some(line) = comment.line else { continue };
                threads.push(Thread { id: comment.thread.clone(), side: comment.side, line, comments: vec![comment.clone()] });
            }
        }
    }
    threads
}

fn extras_for(params: &DiffParams, cx: &App) -> Option<DiffExtras> {
    let DiffSource::Range { from, to } = &params.source else { return None };
    let tab = cx.try_global::<ReviewTargets>()?.0.get(&(params.root.clone(), from.clone(), to.clone()))?.upgrade()?;
    let (comments, pending, orig_path) = {
        let tab = tab.read(cx);
        (tab.review_comments().to_vec(), tab.pending_comments().to_vec(), tab.orig_path_of(&params.path))
    };
    let mut extras = DiffExtras::default();
    let weak = tab.downgrade();
    for (index, thread) in threads(&comments, &params.path).into_iter().enumerate() {
        let count = thread.comments.len();
        extras.markers.push(ExtraMarker { side: diff_side(thread.side), line: thread.line, label: format!("{count} comment{}", if count == 1 { "" } else { "s" }).into() });
        let (side, line) = (diff_side(thread.side), thread.line);
        let weak = weak.clone();
        let thread = Rc::new(thread);
        extras.blocks.push(ExtraBlock { side, line, render: Rc::new(move |_, cx| render_thread(index, &thread, weak.clone(), cx)) });
    }
    for (index, comment) in pending.iter().enumerate().filter(|(_, c)| c.path == params.path) {
        let (weak, comment) = (weak.clone(), comment.clone());
        extras.blocks.push(ExtraBlock { side: diff_side(comment.side), line: comment.line, render: Rc::new(move |_, cx| render_pending(index, &comment, weak.clone(), cx)) });
    }
    let path = params.path.clone();
    extras.on_add = Some(Rc::new(move |side, _start, end, window, cx| add_comment(weak.clone(), path.clone(), orig_path.clone(), review_side(side), end, window, cx)));
    Some(extras)
}

fn render_thread(index: usize, thread: &Thread, tab: WeakEntity<PullRequestTab>, cx: &mut App) -> AnyElement {
    let theme = cx.theme();
    let now = now_seconds();
    let thread_id = thread.id.clone();
    v_flex()
        .w_full()
        .my_1()
        .p_2()
        .gap_1()
        .rounded(theme.radius)
        .border_1()
        .border_color(theme.border)
        .bg(theme.secondary)
        .text_xs()
        .children(thread.comments.iter().map(|comment| {
            v_flex()
                .gap_0p5()
                .when(comment.is_reply, |el| el.ml_3())
                .child(div().text_color(theme.muted_foreground).child(SharedString::from(format!("{} · {}", comment.author, relative_time(comment.created_at, now)))))
                .child(div().text_sm().child(SharedString::from(comment.body.clone())))
        }))
        .child(h_flex().child(Button::new(SharedString::from(format!("forge-diff-reply-{index}"))).ghost().xsmall().label("Reply").on_click(move |_, window, cx| {
            let thread = thread_id.clone();
            let _ = tab.update(cx, |tab, cx| tab.reply(thread, window, cx));
        })))
        .into_any_element()
}

fn render_pending(index: usize, comment: &NewReviewComment, tab: WeakEntity<PullRequestTab>, cx: &mut App) -> AnyElement {
    let theme = cx.theme();
    h_flex()
        .w_full()
        .my_1()
        .p_2()
        .gap_2()
        .rounded(theme.radius)
        .border_1()
        .border_color(theme.primary)
        .text_xs()
        .child(div().text_color(theme.muted_foreground).child("Pending"))
        .child(div().flex_1().min_w_0().text_sm().child(SharedString::from(comment.body.clone())))
        .child(Button::new(SharedString::from(format!("forge-diff-pending-remove-{index}"))).ghost().xsmall().icon(Icon::new(Lucide::X)).tooltip("Remove from the review").on_click(move |_, _, cx| {
            let _ = tab.update(cx, |tab, cx| tab.remove_pending_comment(index, cx));
        }))
        .into_any_element()
}

/// The "+" button on a line: asks for the comment and adds it to the review being written.
fn add_comment(tab: WeakEntity<PullRequestTab>, path: String, orig_path: Option<String>, side: ReviewSide, line: u32, window: &mut Window, cx: &mut App) {
    let place = format!("{path}:{}{line}", if side == ReviewSide::Left { "-" } else { "" });
    let body = overlay::prompt_text(TextPrompt::new(format!("Comment on {place}"), "Add to Review").placeholder("Your comment"), window, cx);
    window
        .spawn(cx, async move |cx| {
            let Some(body) = body.await.filter(|b| !b.trim().is_empty()) else { return };
            let _ = tab.update(cx, |tab, cx| tab.add_pending_comment(NewReviewComment { path, line, side, body, orig_path }, cx));
        })
        .detach();
}

/// The tab owning a diff, for tests.
pub fn tab_for(params: &DiffParams, cx: &App) -> Option<Entity<PullRequestTab>> {
    let DiffSource::Range { from, to } = &params.source else { return None };
    cx.try_global::<ReviewTargets>()?.0.get(&(params.root.clone(), from.clone(), to.clone()))?.upgrade()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn comment(id: &str, thread: &str, path: &str, line: Option<u32>, reply: bool) -> ReviewComment {
        ReviewComment { id: id.into(), thread: thread.into(), path: path.into(), line, side: ReviewSide::Right, body: format!("body {id}"), author: "ana".into(), created_at: 0.0, is_reply: reply }
    }

    #[test]
    fn conversations_are_grouped_and_outdated_ones_left_out() {
        let comments = [
            comment("1", "1", "a.rs", Some(3), false),
            comment("2", "1", "a.rs", Some(3), true),
            comment("3", "3", "b.rs", Some(1), false),
            comment("4", "4", "a.rs", None, false),
            comment("5", "4", "a.rs", None, true),
            comment("6", "6", "a.rs", Some(9), false),
        ];
        let found: Vec<(String, u32, usize)> = threads(&comments, "a.rs").into_iter().map(|t| (t.id, t.line, t.comments.len())).collect();
        assert_eq!(found, [("1".to_string(), 3, 2), ("6".to_string(), 9, 1)]);
    }
}
