//! Mermaid diagrams in the preview: a ```` ```mermaid ```` code block is drawn as its diagram.
//!
//! The diagram's SVG is made while the document is parsed, with `mermaid-svg` (pure Rust, no browser). It is
//! rasterized afterwards on a background thread with GPUI's SVG renderer, at the window's scale. A picture
//! stays in the GPU atlas until it is removed explicitly, so the preview keeps its pictures in [`Diagrams`] and
//! removes the ones its document no longer shows: editing a diagram does not pile up old pictures.

use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::sync::{Arc, Mutex};

use gpui_kit::base::text::{markdown_ast as mdast, MarkdownNode, MarkdownParseContext};
use gpui_kit::component::{v_flex, ActiveTheme as _};
use gpui_kit::{
    div, img, px, AnyElement, App, AppContext as _, EntityId, ImageSource, InteractiveElement as _, IntoElement, ObjectFit, ParentElement as _, RenderImage,
    SharedString, Styled as _, StyledImage as _, TestSupportExt as _, Window, SMOOTH_SVG_SCALE_FACTOR,
};

/// The name of the custom Markdown node for a diagram.
pub const NODE: &str = "mermaid";

/// The longest side, in pixels, of a diagram's picture. A larger diagram is rasterized smaller.
const MAX_RASTER_SIDE: f32 = 4096.;
/// Diagram sources whose SVG is kept, so a document can be parsed again (on every edit) without redrawing
/// the diagrams that did not change.
const SVG_CACHE_LIMIT: usize = 32;

/// A diagram as parsed: its source and its SVG, or why there is none.
pub struct Diagram {
    pub source: SharedString,
    pub svg: Result<Svg, SharedString>,
}

/// A diagram's SVG and its own size, in logical pixels.
#[derive(Clone)]
pub struct Svg {
    pub bytes: Arc<[u8]>,
    pub width: f32,
    pub height: f32,
    /// Identifies the SVG (a hash of its bytes).
    pub key: u64,
}

/// SVGs of recently parsed diagram sources, keyed by the source and the color scheme.
#[derive(Default)]
pub struct SvgCache(Mutex<HashMap<u64, Arc<Result<Svg, SharedString>>>>);

fn hash_of(value: impl Hash) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    value.hash(&mut hasher);
    hasher.finish()
}

/// The language of a fenced code block that is a Mermaid diagram (`mermaid`, any case).
fn is_mermaid(lang: Option<&str>) -> bool {
    lang.is_some_and(|lang| lang.eq_ignore_ascii_case("mermaid"))
}

/// The block parser: a `mermaid` code block becomes a [`NODE`] node with the diagram's SVG.
pub fn parse_block(node: &mdast::Node, cx: &MarkdownParseContext<'_>, dark: bool, cache: &SvgCache) -> Option<MarkdownNode> {
    let mdast::Node::Code(code) = node else { return None };
    if !is_mermaid(code.lang.as_deref()) {
        return None;
    }
    let svg = svg_for(&code.value, dark, cache);
    let source = SharedString::from(code.value.clone());
    let markdown = cx.node_source(node).unwrap_or(code.value.as_str()).to_string();
    Some(MarkdownNode::new(NODE, Diagram { source: source.clone(), svg: (*svg).clone() }).text(source).markdown(markdown).accessibility_label("Mermaid diagram"))
}

fn svg_for(source: &str, dark: bool, cache: &SvgCache) -> Arc<Result<Svg, SharedString>> {
    let key = hash_of((source, dark));
    let mut cached = cache.0.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(svg) = cached.get(&key) {
        return svg.clone();
    }
    let svg = Arc::new(render_svg(source, dark));
    if cached.len() >= SVG_CACHE_LIMIT {
        cached.clear();
    }
    cached.insert(key, svg.clone());
    svg
}

/// Draws a diagram as SVG, in Mermaid's dark theme on a dark editor theme. A theme the diagram names itself
/// (`%%{init: {"theme": ...}}%%` or front matter) still wins.
pub fn render_svg(source: &str, dark: bool) -> Result<Svg, SharedString> {
    let mut theme = if dark { mermaid_svg::Theme::by_name("dark").unwrap_or_default() } else { mermaid_svg::Theme::default() };
    // A fixed size (not `width="100%"`): the preview sizes the picture itself.
    theme.responsive = false;
    let svg = mermaid_svg::render_with(source, &theme).map_err(|error| SharedString::from(error.to_string()))?;
    let (width, height) = svg_size(&svg).ok_or_else(|| SharedString::from("the diagram has no size"))?;
    let key = hash_of(&svg);
    Ok(Svg { bytes: svg.into_bytes().into(), width, height, key })
}

/// The size of an SVG from its root element's `viewBox` (or `width` and `height`).
fn svg_size(svg: &str) -> Option<(f32, f32)> {
    let start = svg.find("<svg")?;
    let root = &svg[start..start + svg[start..].find('>')?];
    let attribute = |name: &str| {
        let at = root.find(&format!(" {name}=\""))? + name.len() + 3;
        root[at..].split('"').next()
    };
    let size = match attribute("viewBox").map(|view_box| view_box.split([' ', ',']).filter(|part| !part.is_empty()).filter_map(|part| part.parse::<f32>().ok()).collect::<Vec<_>>()) {
        Some(parts) if parts.len() == 4 => (parts[2], parts[3]),
        _ => (attribute("width")?.trim_end_matches("px").parse().ok()?, attribute("height")?.trim_end_matches("px").parse().ok()?),
    };
    (size.0 > 0. && size.1 > 0. && size.0.is_finite() && size.1.is_finite()).then_some(size)
}

/// The SVG raster scale (GPUI rasterizes at `scale` × [`SMOOTH_SVG_SCALE_FACTOR`]) for a diagram shown at most
/// `max_width` wide on a screen with `window_scale`: as many pixels as the screen shows, and never more than
/// [`MAX_RASTER_SIDE`] on a side.
pub fn raster_scale(width: f32, height: f32, max_width: f32, window_scale: f32) -> f32 {
    let shown = (max_width / width).min(1.);
    let pixels = (shown * window_scale).min(MAX_RASTER_SIDE / width.max(height).max(1.));
    pixels / SMOOTH_SVG_SCALE_FACTOR
}

enum Slot {
    Pending,
    Ready(Arc<RenderImage>),
    Failed(SharedString),
}

/// The pictures of a preview's diagrams, by SVG and raster scale.
#[derive(Default)]
pub struct Diagrams {
    slots: HashMap<u64, Slot>,
    /// Diagrams drawn since the last [`Diagrams::sweep`].
    drawn: HashSet<u64>,
}

impl Diagrams {
    /// Forgets the diagrams that were not drawn since the last sweep (the document no longer has them) and
    /// returns their pictures, to be removed from the GPU atlas.
    pub fn sweep(&mut self) -> Vec<Arc<RenderImage>> {
        let drawn = std::mem::take(&mut self.drawn);
        let stale: Vec<u64> = self.slots.keys().filter(|key| !drawn.contains(key)).copied().collect();
        stale
            .into_iter()
            .filter_map(|key| match self.slots.remove(&key) {
                Some(Slot::Ready(image)) => Some(image),
                _ => None,
            })
            .collect()
    }

    /// Forgets every diagram and returns their pictures.
    pub fn clear(&mut self) -> Vec<Arc<RenderImage>> {
        self.drawn.clear();
        self.slots
            .drain()
            .filter_map(|(_, slot)| match slot {
                Slot::Ready(image) => Some(image),
                _ => None,
            })
            .collect()
    }

    /// Number of diagrams with a picture (ready or being made).
    pub fn len(&self) -> usize {
        self.slots.len()
    }

    pub fn is_empty(&self) -> bool {
        self.slots.is_empty()
    }

    /// Number of diagrams whose picture is ready.
    pub fn ready(&self) -> usize {
        self.slots.values().filter(|slot| matches!(slot, Slot::Ready(_))).count()
    }
}

fn lock(diagrams: &Mutex<Diagrams>) -> std::sync::MutexGuard<'_, Diagrams> {
    diagrams.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// The block renderer: the diagram's picture, made in the background the first time it is drawn. `view` is
/// notified when a picture is ready; `max_width` is the widest the document shows a block.
pub fn render_block(node: &MarkdownNode, diagrams: &Arc<Mutex<Diagrams>>, view: EntityId, max_width: f32, window: &mut Window, cx: &mut App) -> AnyElement {
    let Some(diagram) = node.data::<Diagram>() else { return div().into_any_element() };
    let svg = match &diagram.svg {
        Ok(svg) => svg,
        Err(error) => return render_error(error, &diagram.source, cx),
    };
    let scale = raster_scale(svg.width, svg.height, max_width, window.scale_factor());
    let key = hash_of((svg.key, scale.to_bits()));
    let picture = {
        let mut slots = lock(diagrams);
        slots.drawn.insert(key);
        match slots.slots.get(&key) {
            Some(Slot::Ready(image)) => Some(Ok(image.clone())),
            Some(Slot::Failed(error)) => Some(Err(error.clone())),
            Some(Slot::Pending) => None,
            None => {
                slots.slots.insert(key, Slot::Pending);
                drop(slots);
                rasterize(svg.bytes.clone(), scale, key, diagrams.clone(), view, cx);
                None
            }
        }
    };
    match picture {
        Some(Err(error)) => render_error(&error, &diagram.source, cx),
        // While the picture is made, its place is kept, so the document does not jump when it appears.
        picture => {
            let frame = div().w_full().max_w(px(svg.width)).aspect_ratio(svg.width / svg.height);
            let frame = match picture {
                Some(Ok(image)) => frame.child(img(ImageSource::Render(image)).id("mermaid-picture").object_fit(ObjectFit::Contain).size_full().test_support()),
                _ => frame.rounded_md().bg(cx.theme().muted.opacity(0.4)),
            };
            div().w_full().flex().justify_center().child(frame).into_any_element()
        }
    }
}

/// Makes a diagram's picture in the background and stores it under `key`, unless the diagram was forgotten
/// meanwhile (the picture was never drawn, so dropping it is enough).
fn rasterize(bytes: Arc<[u8]>, scale: f32, key: u64, diagrams: Arc<Mutex<Diagrams>>, view: EntityId, cx: &mut App) {
    let renderer = cx.svg_renderer();
    let task = cx.background_spawn(async move { renderer.render_single_frame(&bytes, scale).map_err(|error| SharedString::from(error.to_string())) });
    cx.spawn(async move |cx| {
        let result = task.await;
        cx.update(|cx| {
            let mut slots = lock(&diagrams);
            if let Some(slot @ Slot::Pending) = slots.slots.get_mut(&key) {
                *slot = match result {
                    Ok(image) => Slot::Ready(image),
                    Err(error) => Slot::Failed(error),
                };
                drop(slots);
                cx.notify(view);
            }
        });
    })
    .detach();
}

/// A diagram that cannot be drawn: why, and its source.
fn render_error(error: &SharedString, source: &SharedString, cx: &App) -> AnyElement {
    let theme = cx.theme();
    v_flex()
        .id("mermaid-error")
        .test_support()
        .w_full()
        .gap_2()
        .p_3()
        .rounded_md()
        .border_1()
        .border_color(theme.danger.opacity(0.5))
        .bg(theme.muted.opacity(0.4))
        .child(div().text_xs().text_color(theme.danger).child(SharedString::from(format!("Mermaid diagram error: {error}"))))
        .child(div().font_family(theme.mono_font_family.clone()).text_xs().text_color(theme.muted_foreground).whitespace_normal().children(source.lines().map(|line| div().child(SharedString::from(line.to_string())))))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    const FLOWCHART: &str = "graph TD\n    A[Start] --> B{Ok?}\n    B -->|yes| C[Done]\n    B -->|no| A\n";

    #[test]
    fn a_flowchart_becomes_an_svg_with_its_size() {
        let svg = render_svg(FLOWCHART, false).expect("renders");
        let text = std::str::from_utf8(&svg.bytes).unwrap();
        assert!(text.starts_with("<svg"));
        assert!(text.contains("Start") && text.contains("Done"));
        assert!(svg.width > 10. && svg.height > 10.);
        // A fixed size, not `width="100%"`: the preview sizes the picture itself.
        assert!(!text[..text.find('>').unwrap()].contains("100%"));
    }

    #[test]
    fn the_dark_scheme_draws_differently() {
        let (light, dark) = (render_svg(FLOWCHART, false).unwrap(), render_svg(FLOWCHART, true).unwrap());
        assert_ne!(light.key, dark.key);
        assert_eq!((light.width, light.height), (dark.width, dark.height));
    }

    #[test]
    fn other_diagram_kinds_render() {
        for source in ["sequenceDiagram\n    Alice->>Bob: Hi\n    Bob-->>Alice: Hello\n", "pie title Pets\n    \"Dogs\" : 3\n    \"Cats\" : 2\n", "classDiagram\n    Animal <|-- Duck\n"] {
            assert!(render_svg(source, false).is_ok(), "{source}");
        }
    }

    #[test]
    fn an_invalid_diagram_is_an_error() {
        assert!(render_svg("this is not a diagram", false).is_err());
    }

    #[test]
    fn svg_size_reads_the_view_box_or_the_size() {
        assert_eq!(svg_size(r#"<svg xmlns="x" width="100%" viewBox="0 0 120.5 80" style="">"#), Some((120.5, 80.)));
        assert_eq!(svg_size(r#"<?xml version="1.0"?><svg width="30px" height="20">"#), Some((30., 20.)));
        assert_eq!(svg_size(r#"<svg viewBox="0 0 0 10">"#), None);
        assert_eq!(svg_size("<p>"), None);
    }

    #[test]
    fn raster_scale_matches_the_screen_and_caps_the_size() {
        // GPUI doubles the scale it is given.
        assert_eq!(raster_scale(400., 300., 800., 1.5), 0.75);
        // Wider than the column: as many pixels as the column shows.
        assert_eq!(raster_scale(1600., 300., 800., 1.), 0.25);
        // Huge: at most MAX_RASTER_SIDE pixels on a side.
        assert_eq!(raster_scale(100., 16384., 800., 2.), MAX_RASTER_SIDE / 16384. / 2.);
    }

    #[test]
    fn only_mermaid_code_blocks_are_diagrams() {
        assert!(is_mermaid(Some("mermaid")) && is_mermaid(Some("Mermaid")));
        assert!(!is_mermaid(Some("rust")) && !is_mermaid(None));
    }

    #[test]
    fn the_svg_cache_reuses_unchanged_diagrams() {
        let cache = SvgCache::default();
        let first = svg_for(FLOWCHART, false, &cache);
        assert!(Arc::ptr_eq(&first, &svg_for(FLOWCHART, false, &cache)));
        assert!(!Arc::ptr_eq(&first, &svg_for(FLOWCHART, true, &cache)));
        for n in 0..SVG_CACHE_LIMIT * 2 {
            svg_for(&format!("graph TD\n A{n} --> B\n"), false, &cache);
        }
        assert!(cache.0.lock().unwrap().len() <= SVG_CACHE_LIMIT);
    }

    #[test]
    fn sweep_forgets_the_diagrams_not_drawn() {
        let mut diagrams = Diagrams::default();
        let image = Arc::new(RenderImage::new(vec![image::Frame::new(image::RgbaImage::new(1, 1))]));
        diagrams.slots.insert(1, Slot::Ready(image));
        diagrams.slots.insert(2, Slot::Pending);
        diagrams.drawn.insert(1);
        assert!(diagrams.sweep().is_empty(), "drawn in the last frame: kept");
        assert_eq!(diagrams.len(), 1, "the pending diagram was not drawn");
        assert_eq!(diagrams.sweep().len(), 1, "not drawn since: its picture is returned for removal");
        assert!(diagrams.is_empty());
    }
}
