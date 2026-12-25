//! Small pure pieces of the Linux backend: which kind of session this is,
//! what `open` accepts, and how a captured X11 image becomes RGB bytes.

use deskhawk_core::{Error, Rect, Result};
use deskhawk_scene::open::Platform;

// -------------------------------------------------------------- session

/// What kind of desktop session the process is in. It decides what real
/// input, the guard and `look` can do: all three are X11 only.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionKind {
    X11,
    Wayland,
    /// Neither display is named: a console, a service, or a broken session.
    Unknown,
}

impl SessionKind {
    pub fn name(self) -> &'static str {
        match self {
            SessionKind::X11 => "x11",
            SessionKind::Wayland => "wayland",
            SessionKind::Unknown => "unknown",
        }
    }
}

/// Decide from the session's environment variables. A Wayland session
/// stays Wayland even though it also names an X display: that display is
/// XWayland, which shows X11 apps only and sees none of the person's input
/// to other windows.
pub fn detect_session(
    xdg_session_type: Option<&str>,
    wayland_display: Option<&str>,
    display: Option<&str>,
) -> SessionKind {
    let set = |v: Option<&str>| v.is_some_and(|s| !s.trim().is_empty());
    match xdg_session_type
        .map(|s| s.trim().to_ascii_lowercase())
        .as_deref()
    {
        Some("wayland") => return SessionKind::Wayland,
        Some("x11") if set(display) => return SessionKind::X11,
        _ => {}
    }
    if set(wayland_display) {
        SessionKind::Wayland
    } else if set(display) {
        SessionKind::X11
    } else {
        SessionKind::Unknown
    }
}

/// The sentence for a step that needs real input where there is none.
pub fn no_input_reason(kind: SessionKind) -> &'static str {
    match kind {
        SessionKind::Wayland => {
            "this step needs real mouse or keyboard input, which on Wayland goes through the RemoteDesktop portal; that route is not built"
        }
        _ => "this step needs real mouse or keyboard input, and there is no X11 display to send it to",
    }
}

/// The sentence for `look` where the screen cannot be read. `portal` is
/// whether this session has one, where that is known.
pub fn no_look_reason(kind: SessionKind, portal: Option<bool>) -> &'static str {
    match (kind, portal) {
        (SessionKind::Wayland, Some(false)) => "on Wayland a program reads the screen through the desktop's ScreenCast portal; this session has no portal, and that route is not built",
        (SessionKind::Wayland, _) => "on Wayland a program reads the screen through the desktop's ScreenCast portal, where the person chooses what it sees; that route is not built",
        _ => "there is no X11 display to read the screen from",
    }
}

/// The sentence for a window that cannot be brought to the front. The
/// `activate` request of the protocol xdg-activation (version 1, read
/// 2026-12-24) takes a surface, and a program has only its own.
pub fn no_front_reason(kind: SessionKind) -> &'static str {
    match kind {
        SessionKind::Wayland => "on Wayland a program can ask to have its own window in front and not the window of another one; the protocols that some desktops add for that are not used. invoke, set, toggle and select work in a window that is not in front",
        _ => "there is no X11 display, so a window cannot be brought to the front",
    }
}

/// The sentence for `menu` where no menu can be opened. To press an item of a
/// menu that stays closed is no way around it: a program made with GTK 3 hears
/// nothing more then while a dialog of that item is open, and hangs at the
/// first key in it (seen 2026-12-24).
pub fn no_menu_reason(kind: SessionKind) -> &'static str {
    match kind {
        SessionKind::Wayland => "an open menu takes the mouse and the keyboard, and on Wayland this engine cannot tell whether the person is using them",
        _ => "an open menu takes the mouse and the keyboard, and without an X11 display it cannot be told whether the person is using them",
    }
}

/// The sentence for the clipboard where it cannot be reached.
pub fn no_clipboard_reason(kind: SessionKind) -> &'static str {
    match kind {
        SessionKind::Wayland => "on Wayland only the app with the keyboard focus gets the clipboard, and another program needs the Clipboard portal; that route is not built",
        _ => "there is no X11 display whose clipboard could be used",
    }
}

// ----------------------------------------------------------------- open

/// Check and tidy a target for `open` with the shared rules for Linux (see
/// `deskhawk_scene::open`): white space and one pair of quotes dropped;
/// empty targets, control characters and a leading "-", which the opener
/// would read as an option of its own, `Invalid`; network paths, other
/// schemes and script files `Refused`.
pub fn clean_target(target: &str) -> Result<&str> {
    deskhawk_scene::open::clean_target(target, Platform::Linux)
}

/// Is there anything for the opener in a checked target: a file that
/// `exists`, an address, or what may be the name of a site? A plain word is
/// none of these, and some openers would look for a site of that name.
pub fn may_open(target: &str, exists: bool) -> bool {
    let site = target.contains('.') && !target.starts_with('/');
    let site = site && !target.contains(char::is_whitespace);
    exists || site || deskhawk_scene::open::scheme(target).is_some()
}

// --------------------------------------------------------------- pixels

/// Largest capture, in pixels, so one call cannot ask for unbounded memory.
pub const MAX_CAPTURE_PIXELS: i64 = 64_000_000;

pub fn intersect(a: Rect, b: Rect) -> Rect {
    let x0 = a.x.max(b.x);
    let y0 = a.y.max(b.y);
    let x1 = (a.x as i64 + a.w as i64).min(b.x as i64 + b.w as i64);
    let y1 = (a.y as i64 + a.h as i64).min(b.y as i64 + b.h as i64);
    Rect::new(
        x0,
        y0,
        (x1 - x0 as i64).clamp(0, i32::MAX as i64) as i32,
        (y1 - y0 as i64).clamp(0, i32::MAX as i64) as i32,
    )
}

/// How the X server lays out the pixels of a ZPixmap image of the root
/// window: from the connection setup (bits per pixel and scanline pad of
/// the root depth, byte order) and the root visual (channel masks).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PixelFormat {
    pub bits_per_pixel: u8,
    pub scanline_pad: u8,
    pub msb_first: bool,
    pub red: u32,
    pub green: u32,
    pub blue: u32,
}

impl PixelFormat {
    /// Bytes in one row of an image `width` pixels wide, padding included.
    pub fn bytes_per_line(&self, width: usize) -> usize {
        let pad = (self.scanline_pad as usize).max(8);
        (width * self.bits_per_pixel as usize).div_ceil(pad) * pad / 8
    }
}

/// One colour channel of a pixel, scaled to 0..=255.
fn channel(pixel: u32, mask: u32) -> u8 {
    if mask == 0 {
        return 0;
    }
    let value = (pixel & mask) >> mask.trailing_zeros();
    let max = mask >> mask.trailing_zeros();
    if max == 255 {
        value as u8
    } else {
        ((value as u64 * 255 + max as u64 / 2) / max as u64) as u8
    }
}

/// Turn ZPixmap bytes into RGB (3 bytes per pixel, top row first). Handles
/// 32, 24 and 16 bits per pixel in either byte order.
pub fn decode_zpixmap(
    data: &[u8],
    width: usize,
    height: usize,
    f: &PixelFormat,
) -> Result<Vec<u8>> {
    let bytes = match f.bits_per_pixel {
        32 => 4,
        24 => 3,
        16 => 2,
        other => {
            return Err(Error::unsupported(format!(
                "the screen uses {other} bits per pixel, which this build cannot read"
            )))
        }
    };
    if width == 0 || height == 0 {
        return Ok(Vec::new());
    }
    let line = f.bytes_per_line(width);
    if line < width * bytes || data.len() < line * height {
        return Err(Error::os("the X server sent fewer pixels than it promised"));
    }
    let mut rgb = Vec::with_capacity(width * height * 3);
    for row in data.chunks(line).take(height) {
        for px in row[..width * bytes].chunks_exact(bytes) {
            let mut pixel = 0u32;
            if f.msb_first {
                for b in px {
                    pixel = (pixel << 8) | *b as u32;
                }
            } else {
                for b in px.iter().rev() {
                    pixel = (pixel << 8) | *b as u32;
                }
            }
            rgb.extend_from_slice(&[
                channel(pixel, f.red),
                channel(pixel, f.green),
                channel(pixel, f.blue),
            ]);
        }
    }
    Ok(rgb)
}

#[cfg(test)]
mod tests {
    use super::*;
    use deskhawk_core::ErrorCode;

    #[test]
    fn the_session_kind_follows_the_environment() {
        use SessionKind::*;
        assert_eq!(detect_session(Some("x11"), None, Some(":0")), X11);
        assert_eq!(
            detect_session(Some("wayland"), Some("wayland-0"), Some(":0")),
            Wayland
        );
        // XWayland's display does not make a Wayland session X11.
        assert_eq!(detect_session(None, Some("wayland-0"), Some(":1")), Wayland);
        assert_eq!(detect_session(Some("Wayland"), None, None), Wayland);
        assert_eq!(detect_session(None, None, Some(":0")), X11);
        assert_eq!(detect_session(Some("tty"), None, Some(":0")), X11);
        assert_eq!(detect_session(Some("tty"), None, None), Unknown);
        assert_eq!(detect_session(Some("x11"), None, Some("")), Unknown);
        assert_eq!(detect_session(None, None, None), Unknown);
    }

    #[test]
    fn the_reasons_name_the_portal_route() {
        assert!(no_input_reason(SessionKind::Wayland).contains("portal"));
        assert!(no_input_reason(SessionKind::Wayland).contains("not built"));
        for (portal, says) in [
            (Some(false), "this session has no portal"),
            (Some(true), "the person chooses"),
            (None, "the person chooses"),
        ] {
            let reason = no_look_reason(SessionKind::Wayland, portal);
            assert!(reason.contains(says) && reason.contains("not built"));
        }
        assert!(no_look_reason(SessionKind::Unknown, Some(false)).contains("X11"));
        assert!(no_front_reason(SessionKind::Wayland).contains("its own window"));
        assert!(no_front_reason(SessionKind::Unknown).contains("X11"));
        assert!(no_menu_reason(SessionKind::Wayland).contains("on Wayland"));
        assert!(no_menu_reason(SessionKind::Unknown).contains("X11"));
        assert!(no_input_reason(SessionKind::Unknown).contains("X11"));
        assert!(no_clipboard_reason(SessionKind::Wayland).contains("not built"));
        assert!(no_clipboard_reason(SessionKind::Unknown).contains("X11"));
    }

    #[test]
    fn the_opener_gets_no_plain_word() {
        for target in ["https://example.org", "mailto:a@example.org", "file:///a"] {
            assert!(may_open(target, false), "{target}");
        }
        assert!(may_open("www.example.org/a", false));
        for target in ["Text Editor", "gedit", "/no/such.file", "v 1.2"] {
            assert!(!may_open(target, false), "{target}");
            assert!(may_open(target, true), "{target}");
        }
    }

    #[test]
    fn open_targets_are_tidied_and_checked() {
        assert_eq!(
            clean_target("  https://example.org/a b  ").unwrap(),
            "https://example.org/a b"
        );
        assert_eq!(
            clean_target("\"/home/me/My File.txt\"").unwrap(),
            "/home/me/My File.txt"
        );
        // The whole text stays one thing to open: nothing splits it.
        assert_eq!(clean_target("gedit; rm -rf ~").unwrap(), "gedit; rm -rf ~");
        assert_eq!(clean_target("   ").unwrap_err().code, ErrorCode::Invalid);
        assert_eq!(clean_target("\"\"").unwrap_err().code, ErrorCode::Invalid);
        assert_eq!(clean_target("a\nb").unwrap_err().code, ErrorCode::Invalid);
        assert_eq!(clean_target("--help").unwrap_err().code, ErrorCode::Invalid);
        assert_eq!(clean_target(" -x").unwrap_err().code, ErrorCode::Invalid);
        for (target, message) in [
            ("/home/me/app.desktop", "open: script files are not run"),
            ("~/run.sh", "open: script files are not run"),
            (
                "file:///home/me/App.AppImage",
                "open: script files are not run",
            ),
            (
                "//server/share",
                "open: network and device paths are not opened",
            ),
            (
                "file://server/share/a.txt",
                "open: network and device paths are not opened",
            ),
            (
                "smb://server/share",
                "open: the scheme \"smb\" is not opened",
            ),
        ] {
            let e = clean_target(target).unwrap_err();
            assert_eq!(
                (e.code, e.message.as_str()),
                (ErrorCode::Refused, message),
                "{target}"
            );
        }
    }

    #[test]
    fn rectangles_intersect() {
        let screen = Rect::new(0, 0, 1920, 1080);
        assert_eq!(
            intersect(Rect::new(-10, -10, 100, 100), screen),
            Rect::new(0, 0, 90, 90)
        );
        assert_eq!(
            intersect(Rect::new(1900, 1000, 100, 100), screen),
            Rect::new(1900, 1000, 20, 80)
        );
        assert!(intersect(Rect::new(3000, 0, 10, 10), screen).is_empty());
    }

    const BGRX: PixelFormat = PixelFormat {
        bits_per_pixel: 32,
        scanline_pad: 32,
        msb_first: false,
        red: 0xff0000,
        green: 0xff00,
        blue: 0xff,
    };

    #[test]
    fn the_usual_32_bit_screen_decodes() {
        // Two pixels: pure red, then 0x102030. Little-endian: B G R X.
        let data = [0, 0, 255, 0, 0x30, 0x20, 0x10, 0];
        assert_eq!(
            decode_zpixmap(&data, 2, 1, &BGRX).unwrap(),
            vec![255, 0, 0, 0x10, 0x20, 0x30]
        );
        // The same pixels from a big-endian server.
        let big = PixelFormat {
            msb_first: true,
            ..BGRX
        };
        let data = [0, 255, 0, 0, 0, 0x10, 0x20, 0x30];
        assert_eq!(
            decode_zpixmap(&data, 2, 1, &big).unwrap(),
            vec![255, 0, 0, 0x10, 0x20, 0x30]
        );
    }

    #[test]
    fn rows_are_padded_in_24_bit_images() {
        let f = PixelFormat {
            bits_per_pixel: 24,
            scanline_pad: 32,
            msb_first: false,
            red: 0xff0000,
            green: 0xff00,
            blue: 0xff,
        };
        assert_eq!(f.bytes_per_line(1), 4);
        assert_eq!(f.bytes_per_line(3), 12);
        // One pixel per row, two rows, one byte of padding each.
        let data = [3, 2, 1, 0xee, 6, 5, 4, 0xee];
        assert_eq!(
            decode_zpixmap(&data, 1, 2, &f).unwrap(),
            vec![1, 2, 3, 4, 5, 6]
        );
    }

    #[test]
    fn sixteen_bit_channels_are_scaled_up() {
        let f = PixelFormat {
            bits_per_pixel: 16,
            scanline_pad: 32,
            msb_first: false,
            red: 0xf800,
            green: 0x07e0,
            blue: 0x001f,
        };
        // White, then black, in one padded row.
        let data = [0xff, 0xff, 0, 0];
        assert_eq!(
            decode_zpixmap(&data, 2, 1, &f).unwrap(),
            vec![255, 255, 255, 0, 0, 0]
        );
    }

    #[test]
    fn short_or_strange_images_are_errors() {
        assert_eq!(
            decode_zpixmap(&[0; 7], 2, 1, &BGRX).unwrap_err().code,
            ErrorCode::Os
        );
        let odd = PixelFormat {
            bits_per_pixel: 8,
            ..BGRX
        };
        assert_eq!(
            decode_zpixmap(&[0; 8], 2, 1, &odd).unwrap_err().code,
            ErrorCode::Unsupported
        );
        assert_eq!(decode_zpixmap(&[], 0, 0, &BGRX).unwrap(), Vec::<u8>::new());
    }
}
