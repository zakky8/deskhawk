//! DeskHawk capture: the picture work, on the PC.
//!
//! The agent gets position, size, colour and text as data, read from the
//! live picture. Nothing here sends a picture anywhere, and nothing here
//! knows the engine.
//!
//! - [`session`]: live frames of one window or monitor (Windows.Graphics.Capture).
//! - [`tiles`]: which parts of a frame really changed.
//! - [`ocr`]: text recognition with the recogniser built into Windows.
//! - [`regions`]: colours of a rectangle, and a surface split into blocks.
//! - [`marks`]: numbered labels drawn on a picture.
//! - [`surface`]: all of it joined into a current list of what a window shows.
//!
//! Rectangles are physical screen pixels unless a function says otherwise.

pub mod frame;
pub mod marks;
pub mod pixels;
pub mod regions;
pub mod tiles;

#[cfg(windows)]
mod gdi;
#[cfg(windows)]
pub mod ocr;
#[cfg(windows)]
pub mod session;
#[cfg(windows)]
pub mod surface;
#[cfg(windows)]
mod win;

pub use frame::{Area, Frame};
#[cfg(windows)]
pub use gdi::grab;
pub use marks::draw_marks;
#[cfg(windows)]
pub use ocr::{recognise, TextLine, Word};
pub use regions::{colors_of, segment, Colors, Region, RegionKind};
#[cfg(windows)]
pub use session::{grab_window, CaptureOptions, CaptureSession, SessionInfo, Stopper};
#[cfg(windows)]
pub use surface::{
    ItemKind, SurfaceChange, SurfaceChangeKind, SurfaceItem, SurfaceWatcher, WatchStats,
};

/// What this PC can do for pictures.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Capabilities {
    /// Live capture of a window or a monitor works.
    pub capture: bool,
    /// The pointer can be left out of the frames.
    pub cursor_off: bool,
    /// The yellow border around a captured window can be turned off.
    pub border_off: bool,
    /// The system reports which parts of a frame changed.
    pub dirty_regions: bool,
    /// Text can be recognised: a recogniser language is installed.
    pub ocr: bool,
    /// The installed recogniser languages, for example `en-US`.
    pub ocr_languages: Vec<String>,
    /// What is missing, one plain sentence each. Empty when nothing is.
    pub missing: Vec<String>,
}

/// What this PC can do for pictures, and exactly what is missing.
///
/// Before a capture session has run in this process, `cursor_off`,
/// `border_off` and `dirty_regions` say whether the system offers the
/// setting. Once a session has run they say what the system really allowed.
#[cfg(windows)]
pub fn capabilities() -> Capabilities {
    use windows::core::HSTRING;
    use windows::Foundation::Metadata::ApiInformation;
    use windows::Graphics::Capture::GraphicsCaptureSession;

    let offered = |class: &str, property: &str| {
        ApiInformation::IsPropertyPresent(&HSTRING::from(class), &HSTRING::from(property))
            .unwrap_or(false)
    };
    let session = "Windows.Graphics.Capture.GraphicsCaptureSession";
    let frame = "Windows.Graphics.Capture.Direct3D11CaptureFrame";

    let mut out = Capabilities {
        capture: GraphicsCaptureSession::IsSupported().unwrap_or(false),
        ..Default::default()
    };
    if out.capture {
        out.cursor_off = session::seen_cursor_off()
            .unwrap_or_else(|| offered(session, "IsCursorCaptureEnabled"));
        out.border_off =
            session::seen_border_off().unwrap_or_else(|| offered(session, "IsBorderRequired"));
        out.dirty_regions = session::seen_dirty_regions().unwrap_or_else(|| {
            offered(session, "DirtyRegionMode") && offered(frame, "DirtyRegions")
        });
        if !out.cursor_off {
            out.missing.push(
                "The pointer cannot be left out of captured frames on this version of Windows."
                    .to_string(),
            );
        }
        if !out.border_off {
            out.missing.push("The yellow capture border cannot be turned off: this version of Windows does not allow it for this program.".to_string());
        }
        if !out.dirty_regions {
            out.missing.push(
                "The system does not report dirty regions; changes are found by tile hashes alone."
                    .to_string(),
            );
        }
    } else {
        out.missing.push("Windows.Graphics.Capture is not available: live capture needs Windows 10 version 1903 or later.".to_string());
    }

    out.ocr_languages = ocr::languages();
    out.ocr = !out.ocr_languages.is_empty() && ocr::shared().is_ok();
    if !out.ocr {
        out.missing.push(format!(
            "No text recognition language is installed. Add one in {}.",
            ocr::LANGUAGE_SETTING
        ));
    }
    out
}

/// What this PC can do for pictures: nothing, off Windows.
#[cfg(not(windows))]
pub fn capabilities() -> Capabilities {
    Capabilities {
        missing: vec!["Live capture and text recognition are built for Windows only.".to_string()],
        ..Default::default()
    }
}

/// Debug output goes to stderr, and only when `DESKHAWK_DEBUG` is set.
/// Messages carry counts and timings, never text read from a window.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn debug(message: impl FnOnce() -> String) {
    if std::env::var_os("DESKHAWK_DEBUG").is_some() {
        eprintln!("[deskhawk-capture] {}", message());
    }
}
