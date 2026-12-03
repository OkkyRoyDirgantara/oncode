//! Content that other features add to a diff tab: blocks under lines (review comment threads), markers
//! in the gutter, and a "+" button that starts something on a line (a new review comment).
//!
//! A feature registers a provider once ([`register_extras_provider`]); every diff tab asks the providers
//! when it is drawn, so the content survives the tab being rebuilt. After the feature's data changed
//! (a comment was posted), [`refresh_extras`] makes open diff tabs draw again.

use std::rc::Rc;

use gpui_kit::component::diff::DiffSide;
use gpui_kit::{AnyElement, App, AppContext as _, Entity, Global, SharedString, Window};

use crate::diff_tab::DiffParams;

/// A block drawn under one line.
#[derive(Clone)]
pub struct ExtraBlock {
    pub side: DiffSide,
    /// From 1, on `side`.
    pub line: u32,
    pub render: Rc<dyn Fn(&mut Window, &mut App) -> AnyElement>,
}

/// A marker in the gutter lane beside one line.
#[derive(Clone)]
pub struct ExtraMarker {
    pub side: DiffSide,
    pub line: u32,
    /// Accessible text, e.g. "2 comments".
    pub label: SharedString,
}

/// Called with the side and the first and last line (from 1) when "+" is pressed.
pub type AddHandler = Rc<dyn Fn(DiffSide, u32, u32, &mut Window, &mut App)>;

/// What a provider adds to one diff tab.
#[derive(Clone, Default)]
pub struct DiffExtras {
    pub blocks: Vec<ExtraBlock>,
    pub markers: Vec<ExtraMarker>,
    /// Shows the "+" button on lines when set.
    pub on_add: Option<AddHandler>,
}

impl DiffExtras {
    pub fn is_empty(&self) -> bool {
        self.blocks.is_empty() && self.markers.is_empty() && self.on_add.is_none()
    }
}

/// Returns the extras for a diff tab, or `None` for tabs the provider does not know.
pub type ExtrasProvider = Rc<dyn Fn(&DiffParams, &App) -> Option<DiffExtras>>;

#[derive(Default)]
struct Providers(Vec<ExtrasProvider>);

impl Global for Providers {}

/// Observed by every diff tab; notified by [`refresh_extras`].
pub(crate) struct ExtrasNotifier;

struct Notifier(Entity<ExtrasNotifier>);

impl Global for Notifier {}

pub fn register_extras_provider(provider: ExtrasProvider, cx: &mut App) {
    cx.default_global::<Providers>().0.push(provider);
}

/// Makes open diff tabs ask the providers again.
pub fn refresh_extras(cx: &mut App) {
    let notifier = notifier(cx);
    notifier.update(cx, |_, cx| cx.notify());
}

pub(crate) fn notifier(cx: &mut App) -> Entity<ExtrasNotifier> {
    if let Some(notifier) = cx.try_global::<Notifier>() {
        return notifier.0.clone();
    }
    let notifier = cx.new(|_| ExtrasNotifier);
    cx.set_global(Notifier(notifier.clone()));
    notifier
}

/// The extras of all providers for one tab, merged.
pub(crate) fn extras_for(params: &DiffParams, cx: &App) -> DiffExtras {
    let mut merged = DiffExtras::default();
    let Some(providers) = cx.try_global::<Providers>() else { return merged };
    for provider in &providers.0 {
        if let Some(extras) = provider(params, cx) {
            merged.blocks.extend(extras.blocks);
            merged.markers.extend(extras.markers);
            if merged.on_add.is_none() {
                merged.on_add = extras.on_add;
            }
        }
    }
    merged
}
