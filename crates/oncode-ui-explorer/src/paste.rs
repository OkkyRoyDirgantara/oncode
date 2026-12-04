//! Copy, Cut and Paste in the Explorer, as in VS Code: files and folders copied or cut in the Explorer, files copied
//! in the system's file manager, and images (a screenshot) are pasted into a folder.

use std::io::Cursor;
use std::path::{Path, PathBuf};

use gpui_kit::{ClipboardEntry, ClipboardItem, Global, ImageFormat};

/// The name of a pasted image file, before its extension: `image.png`, then `image-1.png`, … (as VS Code names them).
pub const IMAGE_STEM: &str = "image";

/// More paths than this in copied text is not a list of copied files.
const MAX_TEXT_FILES: usize = 1000;

/// The files and folders last copied or cut with the Explorer's Copy or Cut. One for the whole application, so they can
/// be pasted in another window too. Their paths are also put on the system clipboard as text, one per line (as file
/// managers do, so pasting them in a terminal gives the paths); the Explorer recognizes its own copy by that text,
/// and anything copied afterwards takes its place.
#[derive(Debug, Clone, Default)]
pub struct ExplorerClipboard {
    pub paths: Vec<String>,
    /// Cut rather than copied: pasting moves them.
    pub cut: bool,
    /// The text put on the system clipboard.
    pub text: String,
}

impl Global for ExplorerClipboard {}

impl ExplorerClipboard {
    pub fn new(paths: Vec<String>, cut: bool) -> Self {
        let text = paths.join("\n");
        Self { paths, cut, text }
    }

    /// Whether `path` was cut and is waiting to be moved (drawn faded in the tree).
    pub fn is_cut(&self, path: &str) -> bool {
        self.cut && self.paths.iter().any(|cut| cut == path)
    }
}

/// What the clipboard holds that can be pasted into a folder.
#[derive(Debug, Clone, PartialEq)]
pub enum Pasted {
    /// Files and folders copied or cut in the Explorer.
    Explorer { paths: Vec<String>, cut: bool },
    /// Files and folders copied in the system's file manager.
    Files(Vec<PathBuf>),
    /// An image, e.g. a screenshot.
    Image { format: ImageFormat, bytes: Vec<u8> },
}

/// What can be pasted from `item`, in this order: files copied in the file manager (Windows and macOS hand them over
/// as such; macOS adds the file's icon as an image), an image, the Explorer's own Copy or Cut (`explorer`, when the
/// clipboard still holds its text), then text that lists existing files (see [`files_in_text`]). `None` for other text.
pub fn pasted(item: &ClipboardItem, explorer: Option<&ExplorerClipboard>, exists: impl Fn(&Path) -> bool) -> Option<Pasted> {
    let entries = item.entries();
    let files = entries.iter().find_map(|entry| match entry {
        ClipboardEntry::ExternalPaths(paths) if !paths.paths().is_empty() => Some(Pasted::Files(paths.paths().to_vec())),
        _ => None,
    });
    let image = || {
        entries.iter().find_map(|entry| match entry {
            ClipboardEntry::Image(image) if !image.bytes.is_empty() => Some(Pasted::Image { format: image.format, bytes: image.bytes.clone() }),
            _ => None,
        })
    };
    let text = || {
        let text = item.text()?;
        match explorer {
            Some(explorer) if !explorer.paths.is_empty() && explorer.text == text => Some(Pasted::Explorer { paths: explorer.paths.clone(), cut: explorer.cut }),
            _ => files_in_text(&text, exists).map(Pasted::Files),
        }
    };
    files.or_else(image).or_else(text)
}

/// The files listed in copied text, if every line is one that `exists`: an absolute path, or a `file://` URI. This is
/// how files copied in a Linux file manager arrive (GNOME Files puts their paths, one per line; older versions put
/// `x-special/nautilus-clipboard`, `copy`, then URIs).
pub fn files_in_text(text: &str, exists: impl Fn(&Path) -> bool) -> Option<Vec<PathBuf>> {
    let mut lines = text.lines().map(str::trim).filter(|line| !line.is_empty()).peekable();
    if lines.peek() == Some(&"x-special/nautilus-clipboard") {
        lines.next();
        if matches!(lines.peek(), Some(&"copy") | Some(&"cut")) {
            lines.next();
        }
    }
    let mut paths = Vec::new();
    for line in lines {
        if paths.len() == MAX_TEXT_FILES {
            return None;
        }
        let path = match line.strip_prefix("file://") {
            Some(rest) => file_uri_path(rest)?,
            None => PathBuf::from(line),
        };
        if !path.is_absolute() || !exists(&path) {
            return None;
        }
        paths.push(path);
    }
    (!paths.is_empty()).then_some(paths)
}

/// The path of a `file://` URI, given what follows `file://`: `/home/me/a%20b.txt`, `localhost/…`, or on Windows
/// `/C:/Users/…`. `None` for a URI of another host.
fn file_uri_path(rest: &str) -> Option<PathBuf> {
    let rest = rest.strip_prefix("localhost").unwrap_or(rest);
    if !rest.starts_with('/') {
        return None;
    }
    let decoded = percent_decode(rest)?;
    if cfg!(windows) {
        // `/C:/Users/me` → `C:\Users\me`.
        let bytes = decoded.as_bytes();
        if bytes.len() >= 3 && bytes[0] == b'/' && bytes[1].is_ascii_alphabetic() && bytes[2] == b':' {
            return Some(PathBuf::from(decoded[1..].replace('/', "\\")));
        }
    }
    Some(PathBuf::from(decoded))
}

/// `%XX` escapes decoded; `None` if they are malformed or the result is not UTF-8.
fn percent_decode(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' {
            let hex = std::str::from_utf8(bytes.get(index + 1..index + 3)?).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            index += 3;
        } else {
            out.push(bytes[index]);
            index += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// The extension and contents of the file for a pasted image. PNG, JPEG, GIF, WebP and SVG are written as they are.
/// A bitmap (Windows hands screenshots over as one) or a TIFF is stored as PNG, which is far smaller and opens
/// everywhere; if it cannot be read, it is written as it is.
pub fn image_file(format: ImageFormat, bytes: Vec<u8>) -> (&'static str, Vec<u8>) {
    let convert = |from: image::ImageFormat| -> Option<Vec<u8>> {
        let decoded = image::load_from_memory_with_format(&bytes, from).ok()?;
        let mut png = Vec::new();
        decoded.write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png).ok()?;
        Some(png)
    };
    match format {
        ImageFormat::Png => ("png", bytes),
        ImageFormat::Jpeg => ("jpg", bytes),
        ImageFormat::Gif => ("gif", bytes),
        ImageFormat::Webp => ("webp", bytes),
        ImageFormat::Svg => ("svg", bytes),
        ImageFormat::Ico => ("ico", bytes),
        ImageFormat::Pnm => ("pnm", bytes),
        ImageFormat::Bmp => match convert(image::ImageFormat::Bmp) {
            Some(png) => ("png", png),
            None => ("bmp", bytes),
        },
        ImageFormat::Tiff => match convert(image::ImageFormat::Tiff) {
            Some(png) => ("png", png),
            None => ("tiff", bytes),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::{ExternalPaths, Image};

    /// A 2×1 picture encoded as `format`.
    fn picture(format: image::ImageFormat) -> Vec<u8> {
        let pixels = image::RgbImage::from_fn(2, 1, |x, _| if x == 0 { image::Rgb([255, 0, 0]) } else { image::Rgb([0, 0, 255]) });
        let mut bytes = Vec::new();
        pixels.write_to(&mut Cursor::new(&mut bytes), format).unwrap();
        bytes
    }

    fn image_entry(format: ImageFormat, bytes: Vec<u8>) -> ClipboardEntry {
        ClipboardEntry::Image(Image { format, bytes, id: 1 })
    }

    fn everything_exists(_: &Path) -> bool {
        true
    }

    #[test]
    fn copied_files_come_first_then_an_image_then_the_explorers_copy() {
        let paths = ExternalPaths(vec![PathBuf::from("/home/me/shot.png")].into());
        let finder = ClipboardItem { entries: vec![ClipboardEntry::ExternalPaths(paths), image_entry(ImageFormat::Tiff, vec![1])] };
        assert_eq!(pasted(&finder, None, everything_exists), Some(Pasted::Files(vec![PathBuf::from("/home/me/shot.png")])));

        let screenshot = ClipboardItem { entries: vec![image_entry(ImageFormat::Png, vec![1, 2])] };
        assert_eq!(pasted(&screenshot, None, everything_exists), Some(Pasted::Image { format: ImageFormat::Png, bytes: vec![1, 2] }));
        assert_eq!(pasted(&ClipboardItem { entries: vec![image_entry(ImageFormat::Png, vec![])] }, None, everything_exists), None);

        // The Explorer's Cut is known by its text; once something else is copied, that wins.
        let cut = ExplorerClipboard::new(vec!["/p/a.txt".into(), "/p/src".into()], true);
        let item = ClipboardItem::new_string(cut.text.clone());
        assert_eq!(pasted(&item, Some(&cut), everything_exists), Some(Pasted::Explorer { paths: vec!["/p/a.txt".into(), "/p/src".into()], cut: true }));
        assert!(cut.is_cut("/p/src") && !cut.is_cut("/p"));
        assert_eq!(pasted(&ClipboardItem::new_string("hello".into()), Some(&cut), everything_exists), None);
        assert_eq!(pasted(&screenshot, Some(&cut), everything_exists), Some(Pasted::Image { format: ImageFormat::Png, bytes: vec![1, 2] }));
    }

    #[test]
    #[cfg(unix)]
    fn files_copied_in_a_linux_file_manager_arrive_as_text() {
        let exists = |path: &Path| path.starts_with("/home/me");
        // GNOME Files: paths, one per line.
        assert_eq!(files_in_text("/home/me/a b.txt\n/home/me/src\n", exists), Some(vec![PathBuf::from("/home/me/a b.txt"), PathBuf::from("/home/me/src")]));
        // Older GNOME Files, and URIs elsewhere.
        let nautilus = "x-special/nautilus-clipboard\ncopy\nfile:///home/me/a%20b.txt\nfile://localhost/home/me/caf%C3%A9.md";
        assert_eq!(files_in_text(nautilus, exists), Some(vec![PathBuf::from("/home/me/a b.txt"), PathBuf::from("/home/me/café.md")]));
        // Not a list of existing files: nothing to paste.
        for text in ["hello", "/home/me/a.txt\nhello", "/etc/hosts", "relative/path", "file://server/share/a", "file:///home/me/%zz", ""] {
            assert_eq!(files_in_text(text, exists), None, "{text:?}");
        }
        assert_eq!(pasted(&ClipboardItem::new_string("/home/me/a.txt".into()), None, exists), Some(Pasted::Files(vec![PathBuf::from("/home/me/a.txt")])));
    }

    #[test]
    fn a_bitmap_screenshot_is_stored_as_png() {
        let (extension, bytes) = image_file(ImageFormat::Bmp, picture(image::ImageFormat::Bmp));
        assert_eq!(extension, "png");
        let decoded = image::load_from_memory_with_format(&bytes, image::ImageFormat::Png).unwrap().to_rgb8();
        assert_eq!((decoded.width(), decoded.height()), (2, 1));
        assert_eq!(decoded.get_pixel(1, 0), &image::Rgb([0, 0, 255]));

        // Formats that open everywhere are kept as they are; a bitmap that cannot be read too.
        let png = picture(image::ImageFormat::Png);
        assert_eq!(image_file(ImageFormat::Png, png.clone()), ("png", png));
        assert_eq!(image_file(ImageFormat::Jpeg, vec![1, 2, 3]), ("jpg", vec![1, 2, 3]));
        assert_eq!(image_file(ImageFormat::Bmp, vec![1, 2, 3]), ("bmp", vec![1, 2, 3]));
    }
}
