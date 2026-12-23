//! What the person set in the system and the overlay follows: animation
//! effects, high contrast, and whether apps and the taskbar are light.

use std::cell::Cell;
use std::ffi::c_void;
use std::mem::size_of;

use windows::core::{w, BOOL, PCWSTR};
use windows::Win32::Graphics::Gdi::{
    GetSysColor, COLOR_HIGHLIGHT, COLOR_WINDOW, COLOR_WINDOWTEXT, SYS_COLOR_INDEX,
};
use windows::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD};
use windows::Win32::UI::Accessibility::{HCF_HIGHCONTRASTON, HIGHCONTRASTW};
use windows::Win32::UI::WindowsAndMessaging::{
    SystemParametersInfoW, SPI_GETCLIENTAREAANIMATION, SPI_GETHIGHCONTRAST,
};

use crate::paint::Color;
use crate::style::{Palette, SystemColors, Theme};

thread_local! {
    /// The palette in use, for the bar's window procedure, which cannot
    /// reach the thread's state.
    static PALETTE: Cell<Palette> = const { Cell::new(Palette::STANDARD) };
}

pub fn palette() -> Palette {
    PALETTE.try_with(Cell::get).unwrap_or(Palette::STANDARD)
}

/// Read the palette to use from the system and keep it for [`palette`].
pub fn read_palette() -> Palette {
    let palette = if high_contrast() {
        Palette::high_contrast(SystemColors {
            window: system_color(COLOR_WINDOW),
            window_text: system_color(COLOR_WINDOWTEXT),
            highlight: system_color(COLOR_HIGHLIGHT),
        })
    } else {
        Palette::STANDARD
    };
    let _ = PALETTE.try_with(|kept| kept.set(palette));
    palette
}

/// The theme of apps, which the panels follow. The overlay is left out of
/// what it draws over, so it cannot go by what is behind it.
pub fn app_theme() -> Theme {
    theme(w!("AppsUseLightTheme"))
}

/// The theme of the taskbar, which the tray icon follows.
pub fn taskbar_theme() -> Theme {
    theme(w!("SystemUsesLightTheme"))
}

/// A system that does not say has the dark one.
fn theme(value: PCWSTR) -> Theme {
    let mut light = 0u32;
    let mut size = size_of::<u32>() as u32;
    // SAFETY: both names are NUL-terminated, and the flag lets only a DWORD
    // into `light`, whose size is given.
    let answer = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
            value,
            RRF_RT_REG_DWORD,
            None,
            Some((&raw mut light).cast::<c_void>()),
            Some(&mut size),
        )
    };
    if answer.is_ok() && light != 0 {
        Theme::Light
    } else {
        Theme::Dark
    }
}

fn system_color(index: SYS_COLOR_INDEX) -> Color {
    // SAFETY: takes any index.
    let value = unsafe { GetSysColor(index) };
    Color::rgb(value as u8, (value >> 8) as u8, (value >> 16) as u8)
}

fn high_contrast() -> bool {
    let mut contrast = HIGHCONTRASTW {
        cbSize: size_of::<HIGHCONTRASTW>() as u32,
        ..Default::default()
    };
    // SAFETY: `contrast` is a HIGHCONTRASTW with its size set, which is what
    // this query fills.
    let known = unsafe {
        SystemParametersInfoW(
            SPI_GETHIGHCONTRAST,
            contrast.cbSize,
            Some((&raw mut contrast).cast::<c_void>()),
            Default::default(),
        )
    }
    .is_ok();
    known && contrast.dwFlags.0 & HCF_HIGHCONTRASTON.0 != 0
}

/// True when the person turned animation effects off.
pub fn animation_is_off() -> bool {
    let mut on = BOOL(1);
    // SAFETY: this query fills one BOOL.
    let known = unsafe {
        SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            Some((&raw mut on).cast::<c_void>()),
            Default::default(),
        )
    }
    .is_ok();
    known && !on.as_bool()
}
