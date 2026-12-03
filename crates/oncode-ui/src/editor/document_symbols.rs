//! The symbols of open files, shared by the breadcrumbs above each editor and the Outline view.
//!
//! Symbols come from the same providers as Go to Symbol (the language server), or from the file's text
//! patterns when none answers. Each file view asks again when its file loads, is saved, or a little
//! after an edit; answers to older requests are dropped. [`mark_stale`] makes every view ask again
//! (a language server became ready).

use std::collections::HashMap;
use std::rc::Rc;

use gpui_kit::{App, AppContext as _, Entity, EntityId, EventEmitter, Global, Task, Window};

use super::buffer::Buffer;
use super::goto_symbol::{document_symbol_providers, text_outline, SymbolItem};

/// The symbols of one file.
#[derive(Debug, Clone, Default)]
pub struct FileSymbols {
    pub items: Rc<Vec<SymbolItem>>,
    /// Found by text patterns, not a language server.
    pub approximate: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SymbolCacheEvent {
    /// The symbols of the buffer with this entity id changed.
    Changed(EntityId),
    /// Every file's symbols should be read again.
    Stale,
}

#[derive(Default)]
pub struct SymbolCache {
    files: HashMap<EntityId, FileSymbols>,
    /// The newest request per buffer; an answer to an older one is dropped.
    requests: HashMap<EntityId, u64>,
    next_request: u64,
}

impl EventEmitter<SymbolCacheEvent> for SymbolCache {}

struct CacheGlobal(Entity<SymbolCache>);

impl Global for CacheGlobal {}

pub fn symbol_cache(cx: &mut App) -> Entity<SymbolCache> {
    if let Some(cache) = cx.try_global::<CacheGlobal>() {
        return cache.0.clone();
    }
    let cache = cx.new(|_| SymbolCache::default());
    cx.set_global(CacheGlobal(cache.clone()));
    cache
}

/// The symbols last read for `buffer`, without asking again.
pub fn symbols_of(buffer: &Entity<Buffer>, cx: &App) -> Option<FileSymbols> {
    cx.try_global::<CacheGlobal>()?.0.read(cx).files.get(&buffer.entity_id()).cloned()
}

/// Makes every file view read its symbols again.
pub fn mark_stale(cx: &mut App) {
    let cache = symbol_cache(cx);
    cache.update(cx, |_, cx| cx.emit(SymbolCacheEvent::Stale));
}

/// Reads the symbols of `buffer` and stores them; the returned task finishes when they are stored.
pub(crate) fn refresh(buffer: &Entity<Buffer>, window: &mut Window, cx: &mut App) -> Task<()> {
    let cache = symbol_cache(cx);
    let id = buffer.entity_id();
    let request = cache.update(cx, |cache, _| {
        cache.next_request += 1;
        cache.requests.insert(id, cache.next_request);
        cache.next_request
    });
    let providers = document_symbol_providers(cx);
    let buffer = buffer.clone();
    window.spawn(cx, async move |cx| {
        let mut found = None;
        for provider in providers {
            let Ok(Some(task)) = cx.update(|window, cx| provider(&buffer, window, cx)) else { continue };
            if let Some(items) = task.await.filter(|items| !items.is_empty()) {
                found = Some(items);
                break;
            }
        }
        let _ = cx.update(|_, cx| {
            let symbols = match found {
                Some(items) => FileSymbols { items: Rc::new(items), approximate: false },
                None => {
                    let buffer = buffer.read(cx);
                    let text = buffer.text(cx).map(|text| text.to_string()).unwrap_or_default();
                    FileSymbols { items: Rc::new(text_outline(buffer.path(), &text)), approximate: true }
                }
            };
            cache.update(cx, |cache, cx| {
                if cache.requests.get(&id) != Some(&request) {
                    return;
                }
                cache.files.insert(id, symbols);
                cx.emit(SymbolCacheEvent::Changed(id));
            });
        });
    })
}

