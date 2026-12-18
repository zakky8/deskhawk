//! Text recognition with the recogniser built into Windows
//! (`Windows.Media.Ocr`), in the person's profile languages. The picture
//! never leaves the process.
//!
//! Results are remembered by the tile hashes of the region that was read
//! ([`crate::tiles::TileGrid::key`]), so an unchanged region is never read
//! twice.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard};

use deskhawk_core::{Error, Rect, Result};
use windows::core::Interface;
use windows::Graphics::Imaging::{
    BitmapAlphaMode, BitmapBufferAccessMode, BitmapPixelFormat, SoftwareBitmap,
};
use windows::Media::Ocr::OcrEngine;
use windows::Win32::System::WinRT::IMemoryBufferByteAccess;

use crate::frame::{Area, Frame};
use crate::regions::colors_in;
use crate::tiles;

/// Where a recogniser language is installed, for error texts.
pub const LANGUAGE_SETTING: &str = "Settings > Time & language > Language & region: open the options of a language and install \"Optical character recognition\"";

/// Plain margin put around a region before it is read, in pixels.
const MARGIN: u32 = 16;
/// Smallest picture handed to the recogniser, per side.
const MIN_SIDE: u32 = 64;
/// Words lower than this many pixels are small text: the region is read
/// again, scaled up.
const SMALL_TEXT: i32 = 12;
/// Words lower than this are read again at three times their size, not two.
const TINY_TEXT: i32 = 9;
/// A region no higher than this that gave no text is read again scaled up.
const SMALL_REGION: u32 = 96;
/// Largest picture, in pixels, a second reading may hand to the recogniser.
const SECOND_READ_PIXELS: u64 = 6_000_000;
/// Results kept in the cache.
const CACHE_ENTRIES: usize = 512;

/// One recognised word.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Word {
    pub text: String,
    /// Screen rectangle around the word.
    pub rect: Rect,
}

/// One recognised line of text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TextLine {
    pub text: String,
    /// Screen rectangle around the line.
    pub rect: Rect,
    pub words: Vec<Word>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn os(what: &str, e: windows::core::Error) -> Error {
    Error::os(format!("{what}: {:#010x} {}", e.code().0, e.message()))
}

fn no_language() -> Error {
    Error::unsupported(format!(
        "no text recognition language is installed. Add one in {LANGUAGE_SETTING}"
    ))
}

/// The language tags Windows can recognise text in on this PC, for example
/// `en-US`. Empty when none is installed.
pub fn languages() -> Vec<String> {
    let Ok(list) = OcrEngine::AvailableRecognizerLanguages() else {
        return Vec::new();
    };
    let count = list.Size().unwrap_or(0);
    (0..count)
        .filter_map(|i| list.GetAt(i).ok()?.LanguageTag().ok())
        .map(|tag| tag.to_string_lossy())
        .collect()
}

#[derive(Default)]
struct Cache {
    /// Lines with rectangles counted from the frame's top-left.
    lines: HashMap<u64, Arc<Vec<TextLine>>>,
    order: VecDeque<u64>,
    hits: u64,
    reads: u64,
}

/// Counts of a recogniser's work.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct OcrStats {
    /// Regions the recogniser read.
    pub reads: u64,
    /// Regions answered from the cache without reading.
    pub cache_hits: u64,
}

/// A text recogniser with its cache.
pub struct Recogniser {
    engine: OcrEngine,
    language: String,
    max_side: u32,
    cache: Mutex<Cache>,
}

impl Recogniser {
    /// A recogniser for the person's profile languages. `unsupported` when
    /// Windows has no recogniser language installed.
    pub fn new() -> Result<Recogniser> {
        let engine = OcrEngine::TryCreateFromUserProfileLanguages().map_err(|_| no_language())?;
        let language = engine
            .RecognizerLanguage()
            .and_then(|l| l.LanguageTag())
            .map(|t| t.to_string_lossy())
            .unwrap_or_default();
        let max_side = OcrEngine::MaxImageDimension().unwrap_or(2600).max(MIN_SIDE);
        Ok(Recogniser {
            engine,
            language,
            max_side,
            cache: Mutex::new(Cache::default()),
        })
    }

    /// The language tag this recogniser reads, for example `en-US`.
    pub fn language(&self) -> &str {
        &self.language
    }

    pub fn stats(&self) -> OcrStats {
        let cache = lock(&self.cache);
        OcrStats {
            reads: cache.reads,
            cache_hits: cache.hits,
        }
    }

    /// Read the text in a screen rectangle of the frame. Rectangles in the
    /// result are in screen coordinates. A region whose pixels were read
    /// before is answered from the cache.
    pub fn recognise(&self, frame: &Frame, rect: Rect) -> Result<Vec<TextLine>> {
        let area = frame
            .area(rect)
            .ok_or_else(|| Error::invalid("the rectangle is outside the frame"))?;
        let key = tiles::key_of(&frame.bgra, frame.width, frame.height, area)?;
        self.recognise_area(frame, area, key)
    }

    /// [`Recogniser::recognise`] for a caller that already holds the tile
    /// hashes of the frame: `key` is [`crate::tiles::TileGrid::key`] of the
    /// area, and no pixel is hashed again.
    pub fn recognise_area(
        &self,
        frame: &Frame,
        area: Area,
        key: Option<u64>,
    ) -> Result<Vec<TextLine>> {
        let area = area.intersection(&frame.full());
        if area.is_empty() {
            return Err(Error::invalid("the rectangle is outside the frame"));
        }
        if let Some(key) = key {
            let mut cache = lock(&self.cache);
            if let Some(found) = cache.lines.get(&key).cloned() {
                cache.hits += 1;
                return Ok(on_screen(&found, frame));
            }
        }
        let mut lines = self.read(frame, area, 1.0)?;
        let mut reads = 1;
        if let Some(scale) = second_scale(&lines, area) {
            let again = self.read(frame, area, scale)?;
            reads += 1;
            if letters(&again) >= letters(&lines) {
                lines = again;
            }
        }
        let mut cache = lock(&self.cache);
        cache.reads += reads;
        if let Some(key) = key {
            if cache.lines.len() >= CACHE_ENTRIES {
                if let Some(oldest) = cache.order.pop_front() {
                    cache.lines.remove(&oldest);
                }
            }
            if cache.lines.insert(key, Arc::new(lines.clone())).is_none() {
                cache.order.push_back(key);
            }
        }
        Ok(on_screen(&lines, frame))
    }

    /// Read a screen rectangle at a chosen scale, past the cache. For
    /// measuring which scale reads best.
    pub fn recognise_scaled(&self, frame: &Frame, rect: Rect, scale: f32) -> Result<Vec<TextLine>> {
        let area = frame
            .area(rect)
            .ok_or_else(|| Error::invalid("the rectangle is outside the frame"))?;
        let lines = self.read(frame, area, scale.clamp(1.0, 4.0))?;
        lock(&self.cache).reads += 1;
        Ok(on_screen(&lines, frame))
    }

    /// Run the recogniser on one area. Rectangles in the result are counted
    /// from the frame's top-left.
    fn read(&self, frame: &Frame, area: Area, scale: f32) -> Result<Vec<TextLine>> {
        if area.w < 4 || area.h < 4 {
            return Ok(Vec::new());
        }
        // A region too large to scale up is read as it is.
        let fits = |s: f32| {
            (area.w.max(area.h) as f32 * s) as u64 + 2 * MARGIN as u64 <= self.max_side as u64
        };
        let scale = if fits(scale) { scale } else { 1.0 };
        if !fits(scale) {
            return Err(Error::invalid(format!(
                "the region is too large to read: the recogniser takes at most {} pixels a side",
                self.max_side
            )));
        }
        let picture = prepare(frame, area, scale);
        let bitmap = to_bitmap(&picture)
            .map_err(|e| os("the picture could not be handed to the recogniser", e))?;
        let result = self
            .engine
            .RecognizeAsync(&bitmap)
            .and_then(|operation| operation.join())
            .map_err(|e| os("text recognition failed", e));
        let _ = bitmap.Close();
        let result = result?;

        // The recogniser sometimes decides a picture is turned by a degree or
        // so and then reports rectangles in the straightened picture.
        let angle = result
            .TextAngle()
            .ok()
            .and_then(|a| a.Value().ok())
            .unwrap_or(0.0);
        let (sin, cos) = (
            angle.to_radians().sin() as f32,
            angle.to_radians().cos() as f32,
        );
        let (cx, cy) = (picture.width as f32 / 2.0, picture.height as f32 / 2.0);
        let straight = |x: f32, y: f32, w: f32, h: f32| -> (f32, f32) {
            let (dx, dy) = (x + w / 2.0 - cx, y + h / 2.0 - cy);
            (
                cx + dx * cos - dy * sin - w / 2.0,
                cy + dx * sin + dy * cos - h / 2.0,
            )
        };

        let mut out = Vec::new();
        let lines = result
            .Lines()
            .map_err(|e| os("text recognition gave no lines", e))?;
        for i in 0..lines.Size().unwrap_or(0) {
            let Ok(line) = lines.GetAt(i) else { continue };
            let Ok(words) = line.Words() else { continue };
            let mut found: Vec<Word> = Vec::new();
            for j in 0..words.Size().unwrap_or(0) {
                let Ok(word) = words.GetAt(j) else { continue };
                let (Ok(text), Ok(b)) = (word.Text(), word.BoundingRect()) else {
                    continue;
                };
                let (x, y) = straight(b.X, b.Y, b.Width, b.Height);
                let Some(rect) = picture.to_frame(x, y, b.Width, b.Height, area) else {
                    continue;
                };
                found.push(Word {
                    text: text.to_string_lossy(),
                    rect,
                });
            }
            let Some(first) = found.first() else { continue };
            let rect = found
                .iter()
                .skip(1)
                .fold(first.rect, |all, w| union(all, w.rect));
            let text = line
                .Text()
                .map(|t| t.to_string_lossy())
                .unwrap_or_else(|_| {
                    found
                        .iter()
                        .map(|w| w.text.as_str())
                        .collect::<Vec<_>>()
                        .join(" ")
                });
            if !text.trim().is_empty() {
                out.push(TextLine {
                    text,
                    rect,
                    words: found,
                });
            }
        }
        Ok(out)
    }
}

fn union(a: Rect, b: Rect) -> Rect {
    let x = a.x.min(b.x);
    let y = a.y.min(b.y);
    Rect::new(
        x,
        y,
        (a.x + a.w).max(b.x + b.w) - x,
        (a.y + a.h).max(b.y + b.h) - y,
    )
}

fn letters(lines: &[TextLine]) -> usize {
    lines
        .iter()
        .flat_map(|l| l.words.iter())
        .map(|w| w.text.chars().count())
        .sum()
}

/// Whether a region is worth a second reading, scaled up, and by how much.
///
/// Measured on the fixture: at its own size (18-pixel text) a plain reading
/// gets every control right and a scaled one is slower and no better, so
/// the first reading is never scaled. Pictures of the fixture shrunk to two
/// thirds and to half read better at two and three times their size. So a
/// region is read again only when the first reading found small words, or
/// found nothing in a small region.
fn second_scale(first: &[TextLine], area: Area) -> Option<f32> {
    let mut heights: Vec<i32> = first
        .iter()
        .flat_map(|l| l.words.iter())
        .map(|w| w.rect.h)
        .collect();
    heights.sort_unstable();
    let wanted = match heights.get(heights.len() / 2) {
        Some(&median) if median >= SMALL_TEXT => return None,
        Some(&median) if median >= TINY_TEXT => 2.0,
        Some(_) => 3.0,
        None if area.h <= SMALL_REGION => 3.0,
        None => return None,
    };
    [wanted, 2.0f32]
        .into_iter()
        .find(|s| (area.pixels() as f32 * s * s) as u64 <= SECOND_READ_PIXELS)
}

/// Lines counted from the frame's top-left, moved to the screen.
fn on_screen(lines: &[TextLine], frame: &Frame) -> Vec<TextLine> {
    let shift = |r: Rect| {
        Rect::new(
            r.x.saturating_add(frame.x),
            r.y.saturating_add(frame.y),
            r.w,
            r.h,
        )
    };
    lines
        .iter()
        .map(|l| TextLine {
            text: l.text.clone(),
            rect: shift(l.rect),
            words: l
                .words
                .iter()
                .map(|w| Word {
                    text: w.text.clone(),
                    rect: shift(w.rect),
                })
                .collect(),
        })
        .collect()
}

/// A region made ready for the recogniser: scaled, with a plain margin.
struct Picture {
    width: u32,
    height: u32,
    bgra: Vec<u8>,
    /// Where the region starts in the picture.
    left: u32,
    top: u32,
    scale: f32,
}

impl Picture {
    /// A rectangle of the picture as a rectangle of the frame, cut to `area`.
    fn to_frame(&self, x: f32, y: f32, w: f32, h: f32, area: Area) -> Option<Rect> {
        let back =
            |v: f32, start: u32, origin: u32| (v - start as f32) / self.scale + origin as f32;
        let x0 = back(x, self.left, area.x).floor().max(area.x as f32);
        let y0 = back(y, self.top, area.y).floor().max(area.y as f32);
        let x1 = back(x + w, self.left, area.x)
            .ceil()
            .min(area.right() as f32);
        let y1 = back(y + h, self.top, area.y)
            .ceil()
            .min(area.bottom() as f32);
        if !(x1 > x0 && y1 > y0) {
            return None;
        }
        Some(Rect::new(
            x0 as i32,
            y0 as i32,
            (x1 - x0) as i32,
            (y1 - y0) as i32,
        ))
    }
}

/// Cut `area` out of the frame, scale it and put it on a plain background of
/// its own main colour. The margin keeps text at the border readable and
/// lifts small regions to a size the recogniser accepts.
fn prepare(frame: &Frame, area: Area, scale: f32) -> Picture {
    let (sw, sh) = (area.w as usize, area.h as usize);
    let dw = ((area.w as f32 * scale).round() as u32).max(1);
    let dh = ((area.h as f32 * scale).round() as u32).max(1);
    let left = MARGIN.max((MIN_SIDE.saturating_sub(dw)).div_ceil(2));
    let top = MARGIN.max((MIN_SIDE.saturating_sub(dh)).div_ceil(2));
    let (width, height) = (dw + 2 * left, dh + 2 * top);

    let fill = colors_in(&frame.bgra, frame.width, area)
        .and_then(|c| u32::from_str_radix(c.fill.hex.trim_start_matches('#'), 16).ok())
        .unwrap_or(0xFFFFFF);
    let background = [fill as u8, (fill >> 8) as u8, (fill >> 16) as u8, 255];
    let mut bgra: Vec<u8> = background
        .iter()
        .copied()
        .cycle()
        .take(width as usize * height as usize * 4)
        .collect();

    let stride = frame.width as usize * 4;
    let source = |x: usize, y: usize| -> &[u8] {
        let at = (area.y as usize + y) * stride + (area.x as usize + x) * 4;
        &frame.bgra[at..at + 4]
    };
    for dy in 0..dh as usize {
        let row = ((top as usize + dy) * width as usize + left as usize) * 4;
        if scale == 1.0 {
            let at = (area.y as usize + dy) * stride + area.x as usize * 4;
            bgra[row..row + sw * 4].copy_from_slice(&frame.bgra[at..at + sw * 4]);
            continue;
        }
        // Each new pixel is a blend of the four old pixels around its centre.
        let fy = ((dy as f32 + 0.5) / scale - 0.5).clamp(0.0, (sh - 1) as f32);
        let y0 = fy as usize;
        let y1 = (y0 + 1).min(sh - 1);
        let wy = fy - y0 as f32;
        for dx in 0..dw as usize {
            let fx = ((dx as f32 + 0.5) / scale - 0.5).clamp(0.0, (sw - 1) as f32);
            let x0 = fx as usize;
            let x1 = (x0 + 1).min(sw - 1);
            let wx = fx - x0 as f32;
            let (a, b, c, d) = (
                source(x0, y0),
                source(x1, y0),
                source(x0, y1),
                source(x1, y1),
            );
            let out = &mut bgra[row + dx * 4..row + dx * 4 + 3];
            for i in 0..3 {
                let upper = a[i] as f32 * (1.0 - wx) + b[i] as f32 * wx;
                let lower = c[i] as f32 * (1.0 - wx) + d[i] as f32 * wx;
                out[i] = (upper * (1.0 - wy) + lower * wy + 0.5) as u8;
            }
        }
    }
    // Frames can carry see-through pixels; the recogniser gets an opaque picture.
    for px in bgra.chunks_exact_mut(4) {
        px[3] = 255;
    }
    Picture {
        width,
        height,
        bgra,
        left,
        top,
        scale,
    }
}

/// Copy a picture into a bitmap of the kind the recogniser takes.
fn to_bitmap(picture: &Picture) -> windows::core::Result<SoftwareBitmap> {
    let bitmap = SoftwareBitmap::CreateWithAlpha(
        BitmapPixelFormat::Bgra8,
        picture.width as i32,
        picture.height as i32,
        BitmapAlphaMode::Premultiplied,
    )?;
    {
        let buffer = bitmap.LockBuffer(BitmapBufferAccessMode::Write)?;
        let plane = buffer.GetPlaneDescription(0)?;
        let reference = buffer.CreateReference()?;
        let access: IMemoryBufferByteAccess = reference.cast()?;
        let mut data: *mut u8 = std::ptr::null_mut();
        let mut capacity = 0u32;
        // SAFETY: the out values live through the call; the memory they
        // describe stays valid until `reference` is closed below.
        unsafe { access.GetBuffer(&mut data, &mut capacity) }?;
        let row = picture.width as usize * 4;
        let stride = plane.Stride.max(0) as usize;
        let start = plane.StartIndex.max(0) as usize;
        let needed = start + stride * (picture.height as usize - 1) + row;
        if data.is_null() || stride < row || (capacity as usize) < needed {
            return Err(windows::core::Error::empty());
        }
        // SAFETY: `data` points at `capacity` writable bytes, and `needed <= capacity`.
        let target = unsafe { std::slice::from_raw_parts_mut(data, needed) };
        for (y, line) in picture.bgra.chunks_exact(row).enumerate() {
            let at = start + y * stride;
            target[at..at + row].copy_from_slice(line);
        }
        let _ = reference.Close();
        let _ = buffer.Close();
    }
    Ok(bitmap)
}

static SHARED: Mutex<Option<Arc<Recogniser>>> = Mutex::new(None);

/// The recogniser the whole process shares, made on first use.
pub fn shared() -> Result<Arc<Recogniser>> {
    let mut slot = lock(&SHARED);
    if let Some(found) = slot.as_ref() {
        return Ok(found.clone());
    }
    let made = Arc::new(Recogniser::new()?);
    *slot = Some(made.clone());
    Ok(made)
}

/// Read the text in a screen rectangle of the frame, with the recogniser
/// built into Windows and the person's profile languages. Rectangles in the
/// result are in screen coordinates. `unsupported`, naming the Windows
/// setting, when no recogniser language is installed.
pub fn recognise(frame: &Frame, rect: Rect) -> Result<Vec<TextLine>> {
    shared()?.recognise(frame, rect)
}
