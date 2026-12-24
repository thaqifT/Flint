//! Downloads: WKDownload delegate, destination selection (auto-saved to
//! ~/Downloads with unique names), and the popover list view.

use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};

use block2::DynBlock;
use objc2::rc::Retained;
use objc2::runtime::NSObjectProtocol;
use objc2::{define_class, msg_send, AnyThread, DefinedClass, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{
    NSBezierPath, NSColor, NSFont, NSLineBreakMode, NSTextAlignment, NSTrackingArea,
    NSTrackingAreaOptions, NSView,
};
use objc2_foundation::{
    NSError, NSPoint, NSRect, NSSize, NSString, NSURL, NSURLResponse,
};
use objc2_web_kit::{WKDownload, WKDownloadDelegate};

use crate::util;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DownloadState {
    InProgress,
    Finished,
    Failed(String),
}

#[derive(Clone)]
pub struct DownloadItem {
    pub filename: String,
    pub host: String,
    pub state: DownloadState,
    pub path: Option<String>,
    pub download: Option<Retained<WKDownload>>,
}

impl std::fmt::Debug for DownloadItem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DownloadItem")
            .field("filename", &self.filename)
            .field("host", &self.host)
            .field("state", &self.state)
            .field("path", &self.path)
            .finish()
    }
}

/// Make a suggested filename safe for a single path component.
pub fn sanitize_filename(suggested: &str) -> String {
    let base = suggested
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(suggested)
        .trim();
    let mut out: String = base
        .chars()
        .map(|c| {
            if c == '\0' || c == ':' || c.is_control() {
                '-'
            } else {
                c
            }
        })
        .collect();
    // Strip leading dots so hidden files are never created silently.
    while out.starts_with('.') {
        out.remove(0);
    }
    let limited: String = out.chars().take(160).collect();
    let trimmed = limited.trim();
    if trimmed.is_empty() || trimmed == "." || trimmed == ".." {
        "download".to_string()
    } else {
        trimmed.to_string()
    }
}

/// Pick a non-existing path inside `dir`, appending " (n)" before the
/// extension for collisions.
pub fn unique_path(dir: &Path, filename: &str) -> PathBuf {
    let first = dir.join(filename);
    if !first.exists() {
        return first;
    }
    let (stem, ext) = match filename.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() && !ext.is_empty() => (stem, Some(ext)),
        _ => (filename, None),
    };
    for n in 1..100_000u32 {
        let candidate_name = match ext {
            Some(ext) => format!("{stem} ({n}).{ext}"),
            None => format!("{stem} ({n})"),
        };
        let candidate = dir.join(candidate_name);
        if !candidate.exists() {
            return candidate;
        }
    }
    dir.join(format!("{stem}-{}{}", std::process::id(), ext.map(|e| format!(".{e}")).unwrap_or_default()))
}

/// The user's auto-save directory (`~/Downloads`).
pub fn downloads_dir() -> PathBuf {
    match std::env::var_os("HOME") {
        Some(home) if !home.is_empty() => PathBuf::from(home).join("Downloads"),
        _ => std::env::temp_dir().join("FlintDownloads"),
    }
}

#[derive(Debug, Default)]
pub struct DownloadDelegateIvars;

define_class!(
    #[unsafe(super(objc2_foundation::NSObject))]
    #[thread_kind = MainThreadOnly]
    #[ivars = DownloadDelegateIvars]
    pub struct DownloadDelegate;

    unsafe impl NSObjectProtocol for DownloadDelegate {}

    unsafe impl WKDownloadDelegate for DownloadDelegate {
        #[unsafe(method(download:decideDestinationUsingResponse:suggestedFilename:completionHandler:))]
        fn decide_destination(
            &self,
            download: &WKDownload,
            _response: &NSURLResponse,
            suggested_filename: &NSString,
            completion_handler: &DynBlock<dyn Fn(*mut NSURL)>,
        ) {
            let suggested = suggested_filename.to_string();
            let filename = sanitize_filename(&suggested);
            let dir = downloads_dir();
            let _ = std::fs::create_dir_all(&dir);
            let path = unique_path(&dir, &filename);
            let display_name = path
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or(filename);
            crate::app::on_download_destination(download, &path.to_string_lossy(), &display_name);
            let url = NSURL::fileURLWithPath(&util::nsstr(&path.to_string_lossy()));
            let ptr = Retained::autorelease_return(url);
            completion_handler.call((ptr,));
        }

        #[unsafe(method(downloadDidFinish:))]
        fn download_did_finish(&self, download: &WKDownload) {
            crate::app::on_download_finished(download);
        }

        #[unsafe(method(download:didFailWithError:resumeData:))]
        fn download_did_fail(
            &self,
            download: &WKDownload,
            error: &NSError,
            _resume_data: Option<&objc2_foundation::NSData>,
        ) {
            crate::app::on_download_failed(download, &error.localizedDescription().to_string());
        }
    }
);

impl DownloadDelegate {
    pub fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(DownloadDelegateIvars);
        unsafe { msg_send![super(this), init] }
    }
}

// ---------------------------------------------------------------------------
// DownloadsListView: custom-drawn popover list with a trailing action per row.
// ---------------------------------------------------------------------------

pub const ROW_HEIGHT: f64 = 46.0;
const LIST_PAD: f64 = 8.0;
const ACTION_WIDTH: f64 = 74.0;
const ACTION_HEIGHT: f64 = 24.0;

pub struct DownloadsListIvars {
    items: RefCell<Vec<DownloadItem>>,
    actions: RefCell<Vec<NSRect>>,
    hovered: Cell<Option<usize>>,
    title_font: Retained<NSFont>,
    detail_font: Retained<NSFont>,
    button_font: Retained<NSFont>,
    empty_font: Retained<NSFont>,
}

define_class!(
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[ivars = DownloadsListIvars]
    pub struct DownloadsListView;

    impl DownloadsListView {
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            true
        }

        #[unsafe(method(acceptsFirstMouse:))]
        fn accepts_first_mouse(&self, _event: &objc2_app_kit::NSEvent) -> bool {
            true
        }

        #[unsafe(method(drawRect:))]
        fn draw_rect(&self, _dirty_rect: NSRect) {
            self.draw_list();
        }

        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, event: &objc2_app_kit::NSEvent) {
            let point = self.convertPoint_fromView(event.locationInWindow(), None);
            let hit = {
                let actions = self.ivars().actions.borrow();
                actions.iter().position(|rect| {
                    point.x >= rect.origin.x
                        && point.x <= rect.origin.x + rect.size.width
                        && point.y >= rect.origin.y
                        && point.y <= rect.origin.y + rect.size.height
                })
            };
            if let Some(index) = hit {
                crate::app::download_action(index);
            }
        }

        #[unsafe(method(mouseMoved:))]
        fn mouse_moved(&self, event: &objc2_app_kit::NSEvent) {
            let point = self.convertPoint_fromView(event.locationInWindow(), None);
            let hovered = if point.y >= LIST_PAD {
                let row = ((point.y - LIST_PAD) / ROW_HEIGHT).floor() as isize;
                if row >= 0 && (row as usize) < self.ivars().items.borrow().len() {
                    Some(row as usize)
                } else {
                    None
                }
            } else {
                None
            };
            if hovered != self.ivars().hovered.get() {
                self.ivars().hovered.set(hovered);
                self.setNeedsDisplay(true);
            }
        }

        #[unsafe(method(mouseExited:))]
        fn mouse_exited(&self, _event: &objc2_app_kit::NSEvent) {
            if self.ivars().hovered.take().is_some() {
                self.setNeedsDisplay(true);
            }
        }

        #[unsafe(method(viewDidChangeEffectiveAppearance))]
        fn view_did_change_effective_appearance(&self) {
            let _: () = unsafe { msg_send![super(self), viewDidChangeEffectiveAppearance] };
            self.setNeedsDisplay(true);
        }
    }

    unsafe impl NSObjectProtocol for DownloadsListView {}
);

impl DownloadsListView {
    pub fn new(mtm: MainThreadMarker) -> Retained<Self> {
        let ivars = DownloadsListIvars {
            items: RefCell::new(Vec::new()),
            actions: RefCell::new(Vec::new()),
            hovered: Cell::new(None),
            title_font: NSFont::systemFontOfSize_weight(12.5, util::w_medium()),
            detail_font: NSFont::systemFontOfSize_weight(11.0, util::w_regular()),
            button_font: NSFont::systemFontOfSize_weight(11.5, util::w_medium()),
            empty_font: NSFont::systemFontOfSize_weight(12.5, util::w_regular()),
        };
        let this = Self::alloc(mtm).set_ivars(ivars);
        let view: Retained<Self> = unsafe {
            msg_send![
                super(this),
                initWithFrame: NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(340.0, 62.0))
            ]
        };
        let options = NSTrackingAreaOptions::MouseEnteredAndExited
            | NSTrackingAreaOptions::MouseMoved
            | NSTrackingAreaOptions::ActiveInKeyWindow
            | NSTrackingAreaOptions::InVisibleRect;
        let area = unsafe {
            NSTrackingArea::initWithRect_options_owner_userInfo(
                NSTrackingArea::alloc(),
                NSRect::default(),
                options,
                Some(util::any_ref(&*view)),
                None,
            )
        };
        view.addTrackingArea(&area);
        view
    }

    pub fn preferred_size(count: usize) -> NSSize {
        let rows = count.min(8);
        let height = if rows == 0 {
            58.0
        } else {
            2.0 * LIST_PAD + rows as f64 * ROW_HEIGHT
        };
        NSSize::new(340.0, height)
    }

    pub fn set_items(&self, items: &[DownloadItem]) {
        *self.ivars().items.borrow_mut() = items.to_vec();
        self.recompute_actions();
        self.setNeedsDisplay(true);
    }

    fn recompute_actions(&self) {
        let bounds = self.bounds();
        let count = self.ivars().items.borrow().len().min(8);
        let mut actions = Vec::with_capacity(count);
        let x = bounds.size.width - 12.0 - ACTION_WIDTH;
        for i in 0..count {
            let y = LIST_PAD + i as f64 * ROW_HEIGHT + ((ROW_HEIGHT - ACTION_HEIGHT) / 2.0).floor();
            actions.push(NSRect::new(
                NSPoint::new(x, y),
                NSSize::new(ACTION_WIDTH, ACTION_HEIGHT),
            ));
        }
        *self.ivars().actions.borrow_mut() = actions;
    }

    fn draw_list(&self) {
        let iv = self.ivars();
        let bounds = self.bounds();
        let w = bounds.size.width;
        let h = bounds.size.height;
        if w <= 1.0 || h <= 1.0 {
            return;
        }
        let items = iv.items.borrow();
        if items.is_empty() {
            let rect = util::optical_text_rect_y(0.0, (h - 24.0) / 2.0, w, 24.0, &iv.empty_font);
            util::draw_text(
                "No downloads yet",
                rect,
                &iv.empty_font,
                &NSColor::secondaryLabelColor(),
                NSTextAlignment::Center,
                NSLineBreakMode::ByTruncatingTail,
            );
            return;
        }
        let actions = iv.actions.borrow();
        for (i, item) in items.iter().take(8).enumerate() {
            let row_y = LIST_PAD + i as f64 * ROW_HEIGHT;
            if iv.hovered.get() == Some(i) {
                let row_rect = NSRect::new(
                    NSPoint::new(6.0, row_y + 2.0),
                    NSSize::new(w - 12.0, ROW_HEIGHT - 4.0),
                );
                NSColor::controlAccentColor().colorWithAlphaComponent(0.12).setFill();
                NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(row_rect, 8.0, 8.0).fill();
            }
            if i + 1 < items.len().min(8) {
                NSColor::separatorColor().colorWithAlphaComponent(0.35).setFill();
                NSBezierPath::bezierPathWithRect(NSRect::new(
                    NSPoint::new(14.0, row_y + ROW_HEIGHT - 0.5),
                    NSSize::new(w - 28.0, 0.5),
                ))
                .fill();
            }

            let text_x = 14.0;
            let text_w = (w - text_x - 12.0 - ACTION_WIDTH - 10.0).max(60.0);
            let title_rect = util::optical_text_rect_y(text_x, row_y + 5.0, text_w, 18.0, &iv.title_font);
            util::draw_text(
                &item.filename,
                title_rect,
                &iv.title_font,
                &NSColor::labelColor(),
                NSTextAlignment::Left,
                NSLineBreakMode::ByTruncatingMiddle,
            );
            let (status, action_label, accent) = match &item.state {
                DownloadState::InProgress => (
                    if item.host.is_empty() {
                        "Downloading…".to_string()
                    } else {
                        format!("Downloading from {}…", item.host)
                    },
                    "Cancel",
                    false,
                ),
                DownloadState::Finished => ("Downloaded — saved to Downloads".to_string(), "Show", true),
                DownloadState::Failed(reason) => (format!("Failed: {reason}"), "Dismiss", false),
            };
            let detail_rect = util::optical_text_rect_y(text_x, row_y + 23.0, text_w, 16.0, &iv.detail_font);
            util::draw_text(
                &status,
                detail_rect,
                &iv.detail_font,
                &NSColor::secondaryLabelColor(),
                NSTextAlignment::Left,
                NSLineBreakMode::ByTruncatingTail,
            );

            if let Some(action_rect) = actions.get(i) {
                let path =
                    NSBezierPath::bezierPathWithRoundedRect_xRadius_yRadius(*action_rect, 7.0, 7.0);
                if accent {
                    NSColor::controlAccentColor().colorWithAlphaComponent(0.18).setFill();
                } else {
                    NSColor::secondaryLabelColor().colorWithAlphaComponent(0.14).setFill();
                }
                path.fill();
                let label_rect = util::optical_text_rect_y(
                    action_rect.origin.x,
                    action_rect.origin.y,
                    action_rect.size.width,
                    action_rect.size.height,
                    &iv.button_font,
                );
                let action_color: Retained<NSColor> = if accent {
                    NSColor::controlAccentColor()
                } else {
                    NSColor::labelColor()
                };
                util::draw_text(
                    action_label,
                    label_rect,
                    &iv.button_font,
                    &action_color,
                    NSTextAlignment::Center,
                    NSLineBreakMode::ByTruncatingTail,
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitizes_suggested_names() {
        assert_eq!(sanitize_filename("report.pdf"), "report.pdf");
        assert_eq!(sanitize_filename("../../etc/passwd"), "passwd");
        assert_eq!(sanitize_filename("..\\evil\\x.bin"), "x.bin");
        assert_eq!(sanitize_filename("  .hidden "), "hidden");
        assert_eq!(sanitize_filename("..."), "download");
        assert_eq!(sanitize_filename(""), "download");
        assert_eq!(sanitize_filename("a:b\0c"), "a-b-c");
    }

    #[test]
    fn unique_path_avoids_collisions() {
        let dir = std::env::temp_dir().join(format!("flint-dl-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let first = unique_path(&dir, "file.txt");
        assert_eq!(first.file_name().unwrap().to_string_lossy(), "file.txt");
        std::fs::write(&first, b"x").unwrap();
        let second = unique_path(&dir, "file.txt");
        assert_eq!(second.file_name().unwrap().to_string_lossy(), "file (1).txt");
        std::fs::write(&second, b"x").unwrap();
        let third = unique_path(&dir, "plain");
        assert_eq!(third.file_name().unwrap().to_string_lossy(), "plain");
        std::fs::write(&third, b"x").unwrap();
        let fourth = unique_path(&dir, "plain");
        assert_eq!(fourth.file_name().unwrap().to_string_lossy(), "plain (1)");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
