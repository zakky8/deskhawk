//! Capturing pixels with ScreenCaptureKit, the capture API the current SDK
//! documents as supported (the older Quartz capture functions are marked
//! deprecated in favour of it).
//!
//! Run on macOS in CI only: `look` at one window, with and without what lay
//! over it, on one display that is not a Retina display.
//!
//! Two ways, chosen at run time by what the system has. The versions are
//! from Apple's documentation as read on 2026-12-18:
//!
//! - `captureImageInRect:completionHandler:` (macOS 15.2) takes a rectangle
//!   in screen points and may span displays.
//! - Where that method is missing (macOS 14.0 to 15.1), the display that
//!   holds most of the rectangle is captured through a content filter, and
//!   the part on that display is what comes back.
//! - Before macOS 14 there is no `SCScreenshotManager`: `look` is `Unsupported`.
//!
//! Both deliver the picture to a completion block on a queue of the
//! system's choosing; the caller waits for it at most `WAIT`.

use std::sync::mpsc;
use std::time::Duration;

use block2::RcBlock;
use deskhawk_core::{Error, Rect, Result};
use objc2::rc::Retained;
use objc2::runtime::AnyClass;
use objc2::{sel, AnyThread};
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_core_graphics::{
    CGDataProvider, CGDisplayBounds, CGGetActiveDisplayList, CGImage, CGImageAlphaInfo,
    CGMainDisplayID,
};
use objc2_foundation::{NSArray, NSError};
use objc2_screen_capture_kit::{
    SCContentFilter, SCDisplay, SCScreenshotManager, SCShareableContent, SCStreamConfiguration,
    SCWindow,
};

use super::ax::rect_from;
use crate::look::{self, layout_for, to_rgb};
use crate::sys::Shot;

/// The longest a capture is waited for.
const WAIT: Duration = Duration::from_secs(5);
/// The most displays asked about.
const MAX_DISPLAYS: usize = 16;

/// Byte order bits of a bitmap's info word (`kCGBitmapByteOrderMask` and its values).
const ORDER_MASK: u32 = 0x7000;
const ORDER_DEFAULT: u32 = 0;
const ORDER_32_LITTLE: u32 = 2 << 12;
const ORDER_32_BIG: u32 = 4 << 12;

fn cg_rect(r: Rect) -> CGRect {
    CGRect {
        origin: CGPoint {
            x: r.x as f64,
            y: r.y as f64,
        },
        size: CGSize {
            width: r.w as f64,
            height: r.h as f64,
        },
    }
}

fn from_cg(r: CGRect) -> Rect {
    rect_from(
        Some((r.origin.x, r.origin.y)),
        Some((r.size.width, r.size.height)),
    )
}

/// The id of every active display, the main display first.
pub(crate) fn display_ids() -> Vec<u32> {
    let mut ids = [0u32; MAX_DISPLAYS];
    let mut count = 0u32;
    // SAFETY: `ids` has room for `MAX_DISPLAYS` ids and `count` is a valid place for the number written.
    let err = unsafe { CGGetActiveDisplayList(MAX_DISPLAYS as u32, ids.as_mut_ptr(), &mut count) };
    let main = CGMainDisplayID();
    let mut list: Vec<u32> = if err.0 == 0 {
        ids[..(count as usize).min(MAX_DISPLAYS)].to_vec()
    } else {
        vec![main]
    };
    if list.is_empty() {
        list.push(main);
    }
    list.sort_by_key(|id| *id != main);
    list
}

pub(crate) fn display_rect(id: u32) -> Rect {
    from_cg(CGDisplayBounds(id))
}

/// The rectangle of every active display, the main display first.
pub(crate) fn screens() -> Vec<Rect> {
    display_ids()
        .into_iter()
        .map(display_rect)
        .filter(|r| !r.is_empty())
        .collect()
}

/// Turn what a completion block received into pixels.
fn shot_from(image: *mut CGImage, error: *mut NSError, rect: Rect) -> Result<Shot> {
    // SAFETY: the system passes a live image or null, valid for the length of the call.
    let Some(image) = (unsafe { image.as_ref() }) else {
        // SAFETY: the system passes a live error or null, valid for the length of the call.
        let code = unsafe { error.as_ref() }.map(|e| e.code());
        return Err(match code {
            Some(code) => Error::os(format!(
                "the screen could not be captured (ScreenCaptureKit error {code})"
            )),
            None => Error::os("the screen could not be captured"),
        });
    };
    let image = Some(image);
    let (width, height) = (CGImage::width(image), CGImage::height(image));
    let (bits, per_part) = (
        CGImage::bits_per_pixel(image),
        CGImage::bits_per_component(image),
    );
    if bits != 32 || per_part != 8 {
        return Err(Error::unsupported(format!(
            "the capture came with {bits} bits per pixel; only 32-bit pictures are read"
        )));
    }
    let alpha = CGImage::alpha_info(image);
    let alpha_first = [
        CGImageAlphaInfo::PremultipliedFirst,
        CGImageAlphaInfo::First,
        CGImageAlphaInfo::NoneSkipFirst,
    ]
    .contains(&alpha);
    let alpha_last = [
        CGImageAlphaInfo::PremultipliedLast,
        CGImageAlphaInfo::Last,
        CGImageAlphaInfo::NoneSkipLast,
    ]
    .contains(&alpha);
    let order = CGImage::bitmap_info(image).0 & ORDER_MASK;
    let little = order == ORDER_32_LITTLE;
    if !(alpha_first || alpha_last) || !(little || order == ORDER_32_BIG || order == ORDER_DEFAULT)
    {
        return Err(Error::unsupported(
            "the capture came in a pixel layout this build does not read",
        ));
    }
    let provider = CGImage::data_provider(image);
    let data = CGDataProvider::data(provider.as_deref())
        .ok_or_else(|| Error::os("the captured picture has no pixel data"))?;
    // SAFETY: `data` is an immutable copy this function owns; nothing changes it while the slice is in use.
    let bytes = unsafe { data.as_bytes_unchecked() };
    let rgb = to_rgb(
        bytes,
        width,
        height,
        CGImage::bytes_per_row(image),
        layout_for(alpha_first, little),
    )?;
    Ok(Shot {
        rgb,
        width: width as u32,
        height: height as u32,
        rect,
    })
}

fn wait(done: mpsc::Receiver<Result<Shot>>) -> Result<Shot> {
    done.recv_timeout(WAIT).unwrap_or_else(|_| {
        Err(Error::timeout(format!(
            "the capture did not finish within {} s",
            WAIT.as_secs()
        )))
    })
}

/// The whole rectangle at once.
fn capture_rect(rect: Rect) -> Result<Shot> {
    let (tx, done) = mpsc::channel::<Result<Shot>>();
    let block = RcBlock::new(move |image: *mut CGImage, error: *mut NSError| {
        let _ = tx.send(shot_from(image, error, rect));
    });
    // SAFETY: the rectangle is plain data and the system copies the block before it returns.
    unsafe {
        SCScreenshotManager::captureImageInRect_completionHandler(cg_rect(rect), Some(&block))
    };
    wait(done)
}

/// The display that holds the largest part of a rectangle, and that part.
fn best_display(
    content: &SCShareableContent,
    rect: Rect,
) -> Option<(Retained<SCDisplay>, Rect, Rect)> {
    // SAFETY: a call on the live object the system handed to the completion block.
    let displays = unsafe { content.displays() };
    let mut best: Option<(Retained<SCDisplay>, Rect, Rect)> = None;
    let mut best_area = 0i64;
    for display in displays.to_vec() {
        // SAFETY: a call on a live display object.
        let frame = from_cg(unsafe { display.frame() });
        let part = look::intersect(rect, frame);
        let area = part.w as i64 * part.h as i64;
        if area > best_area {
            best_area = area;
            best = Some((display, frame, part));
        }
    }
    best
}

/// The part of the rectangle on one display, through a content filter.
fn capture_display(rect: Rect) -> Result<Shot> {
    let (tx, done) = mpsc::channel::<Result<Shot>>();
    let block = RcBlock::new(
        move |content: *mut SCShareableContent, error: *mut NSError| {
            // SAFETY: the system passes live shareable content or null, valid for the length of the call.
            let Some(content) = (unsafe { content.as_ref() }) else {
                // SAFETY: the system passes a live error or null, valid for the length of the call.
                let code = unsafe { error.as_ref() }.map(|e| e.code()).unwrap_or(0);
                let _ = tx.send(Err(Error::os(format!(
                    "the displays could not be listed (ScreenCaptureKit error {code})"
                ))));
                return;
            };
            let Some((display, frame, part)) = best_display(content, rect) else {
                let _ = tx.send(Err(Error::invalid("the rectangle is not on any screen")));
                return;
            };
            let nothing: Retained<NSArray<SCWindow>> = NSArray::from_retained_slice(&[]);
            // SAFETY: both arguments are live objects of the classes the initialiser takes.
            let filter = unsafe {
                SCContentFilter::initWithDisplay_excludingWindows(
                    SCContentFilter::alloc(),
                    &display,
                    &nothing,
                )
            };
            // SAFETY: a call on the filter just made.
            let scale = match unsafe { filter.pointPixelScale() } as f64 {
                s if s.is_finite() && s > 0.0 => s,
                _ => 1.0,
            };
            // The source rectangle is in the display's own points.
            let source = Rect::new(part.x - frame.x, part.y - frame.y, part.w, part.h);
            // SAFETY: a new configuration object and plain numbers for its properties.
            let config = unsafe {
                let config = SCStreamConfiguration::new();
                config.setSourceRect(cg_rect(source));
                config.setWidth((part.w as f64 * scale).round().max(1.0) as usize);
                config.setHeight((part.h as f64 * scale).round().max(1.0) as usize);
                config.setShowsCursor(false);
                config
            };
            let tx = tx.clone();
            let inner = RcBlock::new(move |image: *mut CGImage, error: *mut NSError| {
                let _ = tx.send(shot_from(image, error, part));
            });
            // SAFETY: the filter and the configuration are live, and the system copies the block before it returns.
            unsafe {
                SCScreenshotManager::captureImageWithFilter_configuration_completionHandler(
                    &filter,
                    &config,
                    Some(&inner),
                )
            };
        },
    );
    // SAFETY: plain flags, and the system copies the block before it returns.
    unsafe {
        SCShareableContent::getShareableContentExcludingDesktopWindows_onScreenWindowsOnly_completionHandler(false, true, &block)
    };
    wait(done)
}

/// The screenshot class, which came with macOS 14. Asking the runtime for it
/// by name does not fail on an older system the way using it would.
fn screenshot_class() -> Result<&'static AnyClass> {
    AnyClass::get(c"SCScreenshotManager").ok_or_else(|| {
        Error::unsupported("look needs macOS 14 or later: this system has no screenshot API that is still supported")
    })
}

/// One window alone, through a content filter made for that window only.
/// The filter takes the window's own content, so what lies over it is not
/// in the picture. Its shadow is left out, so the picture is the frame.
fn capture_one_window(id: u32) -> Result<Shot> {
    let (tx, done) = mpsc::channel::<Result<Shot>>();
    let block = RcBlock::new(
        move |content: *mut SCShareableContent, error: *mut NSError| {
            // SAFETY: the system passes live shareable content or null, valid for the length of the call.
            let Some(content) = (unsafe { content.as_ref() }) else {
                // SAFETY: the system passes a live error or null, valid for the length of the call.
                let code = unsafe { error.as_ref() }.map(|e| e.code()).unwrap_or(0);
                let _ = tx.send(Err(Error::os(format!(
                    "the windows could not be listed (ScreenCaptureKit error {code})"
                ))));
                return;
            };
            // SAFETY: a call on the live object the system handed to the completion block.
            let windows = unsafe { content.windows() };
            // SAFETY: a call on a live window object; the id is the window's CGWindowID.
            let Some(window) = windows
                .to_vec()
                .into_iter()
                .find(|w| unsafe { w.windowID() } == id)
            else {
                let _ = tx.send(Err(Error::not_found(format!(
                    "no window with id 0x{id:x} can be captured"
                ))));
                return;
            };
            // SAFETY: a call on a live window object.
            let frame = from_cg(unsafe { window.frame() });
            if frame.is_empty() {
                let _ = tx.send(Err(Error::os("the window has no size to capture")));
                return;
            }
            // SAFETY: the argument is a live window object of the class the initialiser takes.
            let filter = unsafe {
                SCContentFilter::initWithDesktopIndependentWindow(SCContentFilter::alloc(), &window)
            };
            // SAFETY: a call on the filter just made.
            let scale = match unsafe { filter.pointPixelScale() } as f64 {
                s if s.is_finite() && s > 0.0 => s,
                _ => 1.0,
            };
            // SAFETY: a new configuration object and plain values for its properties.
            let config = unsafe {
                let config = SCStreamConfiguration::new();
                config.setWidth((frame.w as f64 * scale).round().max(1.0) as usize);
                config.setHeight((frame.h as f64 * scale).round().max(1.0) as usize);
                config.setIgnoreShadowsSingleWindow(true);
                config.setShowsCursor(false);
                config
            };
            let tx = tx.clone();
            let inner = RcBlock::new(move |image: *mut CGImage, error: *mut NSError| {
                let _ = tx.send(shot_from(image, error, frame));
            });
            // SAFETY: the filter and the configuration are live, and the system copies the block before it returns.
            unsafe {
                SCScreenshotManager::captureImageWithFilter_configuration_completionHandler(
                    &filter,
                    &config,
                    Some(&inner),
                )
            };
        },
    );
    // Not only the windows on screen: one covered by another window is
    // still listed, and so is one on another display.
    // SAFETY: plain flags, and the system copies the block before it returns.
    unsafe {
        SCShareableContent::getShareableContentExcludingDesktopWindows_onScreenWindowsOnly_completionHandler(true, false, &block)
    };
    wait(done)
}

/// Capture one window alone. `window` is a `CGWindowID`: the window list
/// takes its ids from `kCGWindowNumber`.
pub(crate) fn capture_window(window: u64) -> Result<Shot> {
    screenshot_class()?;
    let id = u32::try_from(window)
        .map_err(|_| Error::not_found(format!("no window with id 0x{window:x}")))?;
    capture_one_window(id)
}

/// Capture a rectangle given in screen points.
pub(crate) fn capture(rect: Rect) -> Result<Shot> {
    let class = screenshot_class()?;
    if class
        .class_method(sel!(captureImageInRect:completionHandler:))
        .is_some()
    {
        capture_rect(rect)
    } else {
        capture_display(rect)
    }
}
