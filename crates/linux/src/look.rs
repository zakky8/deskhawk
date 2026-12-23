//! `look`: capture a part of the screen as a PNG, with its main colours.
//!
//! The pixels come from the system (`System::capture`): on X11 the region
//! is read from the root window; on Wayland the system answers
//! `Unsupported` and so does this.

use deskhawk_capture::pixels;
use deskhawk_core::place::numbered;
use deskhawk_core::{Error, Look, LookTarget, Result, WindowSel};

use crate::engine::Engine;
use crate::session::{intersect, MAX_CAPTURE_PIXELS};

/// Longest side of the PNG when the caller passes 0.
const DEFAULT_MAX_PX: u32 = 1024;
/// Largest `max_px` honoured.
const MAX_MAX_PX: u32 = 4096;

impl Engine {
    pub fn look(&self, target: &LookTarget, max_px: u32) -> Result<Look> {
        // First, so a session that cannot look says why before anything else.
        let screen = self.sys.screen()?;
        let wanted = match target {
            LookTarget::Element(r) => {
                let target = self.resolve_ref(r)?;
                self.sure_of_place(target.window)?;
                let rect = target.element.rect;
                if rect.is_empty() {
                    return Err(Error::refused(format!("{r} has no rectangle on screen")));
                }
                rect
            }
            LookTarget::Window(WindowSel::All) | LookTarget::Screen => screen,
            LookTarget::Window(sel) => {
                let info = self.resolve(sel)?;
                self.sure_of_place(info.id)?;
                if info.minimized {
                    return Err(Error::refused(
                        "the window is minimized; nothing of it is on screen",
                    ));
                }
                info.rect
            }
            LookTarget::Region(rect) => *rect,
            LookTarget::Display(number) => numbered(&self.displays()?, *number)?.rect,
        };
        let rect = intersect(wanted, screen);
        if rect.is_empty() {
            return Err(Error::invalid("the rectangle is not on any screen"));
        }
        if rect.w as i64 * rect.h as i64 > MAX_CAPTURE_PIXELS {
            return Err(Error::invalid("the rectangle is too large to capture"));
        }
        let rgb = self.sys.capture(rect)?;
        if rgb.len() != rect.w as usize * rect.h as usize * 3 {
            return Err(Error::os("the screen could not be captured"));
        }
        let max_px = if max_px == 0 {
            DEFAULT_MAX_PX
        } else {
            max_px.min(MAX_MAX_PX)
        };
        let (width, height) = pixels::scaled_size(rect.w as u32, rect.h as u32, max_px);
        let colors = pixels::main_colors(&rgb, 5);
        let scaled = pixels::downscale(&rgb, rect.w as u32, rect.h as u32, width, height);
        let png = pixels::encode_png(&scaled, width, height)?;
        Ok(Look {
            png,
            rect,
            width,
            height,
            colors,
        })
    }

    /// A picture that could be of another window than the one asked for is
    /// not taken.
    fn sure_of_place(&self, window: u64) -> Result<()> {
        if self.sys.place_is_a_guess(window) {
            return Err(Error::refused(
                "it cannot be told for sure which of the window manager's windows this one is, so the picture could show another one; it may be told while the window is in front",
            ));
        }
        Ok(())
    }
}
