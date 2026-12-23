//! The sprite pack: pictures made ahead of time and embedded in the binary.
//!
//! `assets/sprites/sprites.json` says what is there, and `build.rs` turns it
//! into the table here. `assets/README.md` says how to put in another pack.
//! No operating-system calls.
//!
//! A sprite is decoded for the DPI it is shown at and kept while a monitor
//! has that DPI. There is a file for each common scale; for one in between
//! the next larger file is reduced. The build takes no pack with a sprite or a
//! file missing. Should a file still not decode, or a name not be there, the
//! answer is `None`, and the caller draws the element flat.

use std::cell::RefCell;
use std::io::Cursor;
use std::rc::Rc;

use crate::layout::{dp, Rect};
use crate::paint::{pixels, premultiply, Canvas, Color};
use crate::sprite::Sprite;
use crate::style::Shadow;

/// The colours for text on a panel, by role.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TextColors {
    pub main: Color,
    pub quiet: Color,
}

/// One sprite as `sprites.json` has it. Lengths are dp; four of them are in
/// the order top, right, bottom, left.
#[derive(Debug)]
pub struct Entry {
    pub name: &'static str,
    pub size: [f64; 2],
    /// The point of the sprite that goes on the point it is for.
    pub anchor: [f64; 2],
    /// For a sprite that is stretched: how much of each side keeps its size.
    pub slice: Option<[f64; 4]>,
    /// How far the sprite reaches out of the body it draws.
    pub margin: [f64; 4],
    /// From the edge of the body to what is in it.
    pub padding: Option<[f64; 4]>,
    pub text: Option<TextColors>,
    /// Drawn at run time, under the body, the first one on top.
    pub shadows: &'static [Shadow],
    /// More pictures of the same thing, for a slow loop.
    pub frames: &'static [&'static str],
    /// A PNG file for each scale, the smallest first.
    pub files: &'static [(f64, &'static [u8])],
}

static ENTRIES: &[Entry] = include!(concat!(env!("OUT_DIR"), "/pack_table.rs"));

pub fn entry(name: &str) -> Option<&'static Entry> {
    ENTRIES.iter().find(|entry| entry.name == name)
}

/// A sprite at a DPI, once it was asked for. `None`: there is none.
struct Made {
    entry: *const Entry,
    dpi: u32,
    picture: Option<Rc<Sprite>>,
}

/// The sprites in use.
#[derive(Default)]
pub struct Pack {
    made: RefCell<Vec<Made>>,
}

impl Pack {
    /// A sprite at a DPI. Its hot pixel is the one with the anchor in it.
    pub fn sprite(&self, name: &str, dpi: u32) -> Option<Rc<Sprite>> {
        let entry = entry(name)?;
        let mut made = self.made.borrow_mut();
        let known = made
            .iter()
            .find(|m| std::ptr::eq(m.entry, entry) && m.dpi == dpi);
        if let Some(known) = known {
            return known.picture.clone();
        }
        let picture = draw(entry, dpi).map(Rc::new);
        made.push(Made {
            entry,
            dpi,
            picture: picture.clone(),
        });
        picture
    }

    /// Have every sprite ready for these DPIs, and let go of all others. The
    /// tray's icons are left out: they have a size of their own.
    pub fn prepare(&self, dpis: &[u32]) {
        self.made.borrow_mut().retain(|m| dpis.contains(&m.dpi));
        for dpi in dpis {
            for entry in ENTRIES.iter().filter(|e| !e.name.starts_with("tray-")) {
                self.sprite(entry.name, *dpi);
            }
        }
    }
}

fn draw(entry: &Entry, dpi: u32) -> Option<Sprite> {
    let [w, h] = entry.size.map(|v| dp(v, dpi).max(1));
    let picture = sized(entry, w, h)?;
    let scale = dpi as f64 / 96.0;
    let hot = |v: f64, most: i32| ((v * scale).floor() as i32).clamp(0, most - 1);
    let (w, h) = (picture.w, picture.h);
    Some(Sprite {
        hot: (hot(entry.anchor[0], w), hot(entry.anchor[1], h)),
        ..picture
    })
}

/// A sprite at a size in pixels: the file of that very size, or else the next
/// larger one reduced, or else the largest one enlarged.
pub fn sized(entry: &Entry, w: i32, h: i32) -> Option<Sprite> {
    let width = |scale: f64| (entry.size[0] * scale).round() as i32;
    let (_, file) = entry
        .files
        .iter()
        .find(|(scale, _)| width(*scale) >= w)
        .or(entry.files.last())?;
    let picture = decode(file)?;
    // The file of this size can be a pixel off: half a pixel is rounded up or
    // down. It is not made less sharp for that.
    Some(if picture.w == w && (picture.h - h).abs() <= 1 {
        picture
    } else {
        resized(&picture, w, h)
    })
}

/// A sprite whose file is of this very size. Nothing is reduced or enlarged.
pub fn exact(entry: &Entry, side: i32) -> Option<Sprite> {
    let width = |scale: f64| (entry.size[0] * scale).round() as i32;
    let (_, file) = entry.files.iter().find(|(s, _)| width(*s) == side)?;
    decode(file)
}

/// The largest side of a PNG file that is read.
const MOST_PIXELS: u32 = 2048;

/// A PNG file as premultiplied pixels.
fn decode(file: &[u8]) -> Option<Sprite> {
    let mut decoder = png::Decoder::new(Cursor::new(file));
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder.read_info().ok()?;
    let (w, h) = (reader.info().width, reader.info().height);
    if w == 0 || h == 0 || w > MOST_PIXELS || h > MOST_PIXELS {
        return None;
    }
    let mut bytes = vec![0; reader.output_buffer_size()?];
    let frame = reader.next_frame(&mut bytes).ok()?;
    let bytes = &bytes[..frame.buffer_size()];
    let px: Vec<u32> = match frame.color_type {
        png::ColorType::Rgba => bytes
            .chunks_exact(4)
            .map(|p| premultiply(p[0], p[1], p[2], p[3]))
            .collect(),
        png::ColorType::Rgb => bytes
            .chunks_exact(3)
            .map(|p| premultiply(p[0], p[1], p[2], 255))
            .collect(),
        png::ColorType::GrayscaleAlpha => bytes
            .chunks_exact(2)
            .map(|p| premultiply(p[0], p[0], p[0], p[1]))
            .collect(),
        png::ColorType::Grayscale => bytes.iter().map(|v| premultiply(*v, *v, *v, 255)).collect(),
        png::ColorType::Indexed => return None,
    };
    let (w, h) = (w as i32, h as i32);
    (Some(px.len()) == pixels(w, h)).then_some(Sprite {
        w,
        h,
        px,
        body: Rect::new(0, 0, w, h),
        hot: (0, 0),
    })
}

/// The same picture at another size. The pixels are premultiplied, so what
/// is transparent adds no colour at the edges. A size past the limit for a
/// picture gives the picture as it is.
pub fn resized(from: &Sprite, w: i32, h: i32) -> Sprite {
    let (w, h) = (w.max(1), h.max(1));
    let (Some(count), Some(between)) = (pixels(w, h), pixels(w, from.h)) else {
        return from.clone();
    };
    let split = |p: &u32| [24, 16, 8, 0].map(|shift| (p >> shift & 0xFF) as f32);
    let whole: Vec<[f32; 4]> = from.px.iter().map(split).collect();
    let across = weights(from.w, w);
    let mut rows = Vec::with_capacity(between);
    for y in 0..from.h {
        let row = &whole[(y * from.w) as usize..][..from.w as usize];
        rows.extend(across.iter().map(|(start, each)| {
            each.iter()
                .zip(&row[*start..])
                .fold([0.0; 4], |sum, (k, p)| add(sum, *p, *k))
        }));
    }
    let down = weights(from.h, h);
    let mut px = Vec::with_capacity(count);
    for (start, each) in &down {
        for x in 0..w as usize {
            let sum = each.iter().enumerate().fold([0.0; 4], |sum, (i, k)| {
                add(sum, rows[(start + i) * w as usize + x], *k)
            });
            // The filter can overshoot a little: keep the pixel a valid one.
            let a = sum[0].round().clamp(0.0, 255.0);
            let [r, g, b] = [sum[1], sum[2], sum[3]].map(|v| v.round().clamp(0.0, a) as u32);
            px.push((a as u32) << 24 | r << 16 | g << 8 | b);
        }
    }
    let scale = (w as f64 / from.w as f64, h as f64 / from.h as f64);
    let hot = |v: i32, scale: f64, most: i32| {
        (((v as f64 + 0.5) * scale).floor() as i32).clamp(0, most - 1)
    };
    Sprite {
        w,
        h,
        px,
        body: Rect::new(0, 0, w, h),
        hot: (hot(from.hot.0, scale.0, w), hot(from.hot.1, scale.1, h)),
    }
}

fn add(sum: [f32; 4], pixel: [f32; 4], share: f32) -> [f32; 4] {
    std::array::from_fn(|i| sum[i] + pixel[i] * share)
}

/// For each of `to` pixels: the first of `from` pixels it is made of, and
/// the share of each. The filter is Catmull-Rom, which keeps edges crisp,
/// widened when the picture gets smaller, so that no pixel is skipped.
fn weights(from: i32, to: i32) -> Vec<(usize, Vec<f32>)> {
    let step = from as f32 / to as f32;
    let wide = step.max(1.0);
    let cubic = |x: f32| {
        let x = x.abs();
        if x < 1.0 {
            1.5 * x * x * x - 2.5 * x * x + 1.0
        } else if x < 2.0 {
            -0.5 * x * x * x + 2.5 * x * x - 4.0 * x + 2.0
        } else {
            0.0
        }
    };
    (0..to)
        .map(|i| {
            let centre = (i as f32 + 0.5) * step;
            let first = ((centre - 2.0 * wide).floor() as i32).clamp(0, from - 1);
            let last = ((centre + 2.0 * wide).ceil() as i32).clamp(first + 1, from);
            let mut each: Vec<f32> = (first..last)
                .map(|at| cubic((at as f32 + 0.5 - centre) / wide))
                .collect();
            let sum: f32 = each.iter().sum();
            each.iter_mut().for_each(|k| *k /= sum);
            (first as usize, each)
        })
        .collect()
}

/// The same picture seen in a mirror.
pub fn mirrored(from: &Sprite) -> Sprite {
    let mut px = from.px.clone();
    px.chunks_exact_mut(from.w.max(1) as usize)
        .for_each(<[u32]>::reverse);
    Sprite {
        px,
        hot: (from.w - 1 - from.hot.0, from.hot.1),
        ..*from
    }
}

/// The same picture upside down.
pub fn flipped(from: &Sprite) -> Sprite {
    let rows = from.px.chunks_exact(from.w.max(1) as usize).rev();
    Sprite {
        px: rows.flatten().copied().collect(),
        hot: (from.hot.0, from.h - 1 - from.hot.1),
        ..*from
    }
}

/// `share` of the way from one picture to another of the same size. Anything
/// else gives the second.
pub fn mixed(from: &Sprite, to: &Sprite, share: f64) -> Sprite {
    let mut out = to.clone();
    if (from.w, from.h) == (to.w, to.h) {
        let share = (share.clamp(0.0, 1.0) * 256.0).round() as u32;
        for (to, from) in out.px.iter_mut().zip(&from.px) {
            *to = between(*from, *to, share);
        }
    }
    out
}

/// `share` of 256 of the way from one premultiplied pixel to another.
fn between(from: u32, to: u32, share: u32) -> u32 {
    let mut out = 0;
    for shift in [24, 16, 8, 0] {
        let (a, b) = (from >> shift & 0xFF, to >> shift & 0xFF);
        out |= (a * (256 - share) + b * share + 128) >> 8 << shift;
    }
    out
}

/// Draw a sprite over `area`: its corners keep their size, its edges are
/// stretched along the sides and its middle fills the rest. `slice` is how
/// many pixels of the top, right, bottom and left keep theirs.
pub fn nine_slice(canvas: &mut Canvas<'_>, area: Rect, art: &Sprite, slice: [i32; 4]) {
    let Some(count) = pixels(area.w, area.h).filter(|_| art.w > 0 && art.h > 0) else {
        return;
    };
    let across = stretched(area.w, art.w, slice[3], slice[1]);
    let down = stretched(area.h, art.h, slice[0], slice[2]);
    let mut px = Vec::with_capacity(count);
    for (y, y_next, y_share) in down {
        let row = |y: usize| &art.px[y * art.w as usize..][..art.w as usize];
        let (above, below) = (row(y), row(y_next));
        px.extend(across.iter().map(|(x, x_next, x_share)| {
            let a = between(above[*x], above[*x_next], *x_share);
            if y_share == 0 {
                a
            } else {
                between(a, between(below[*x], below[*x_next], *x_share), y_share)
            }
        }));
    }
    canvas.image(area, &px, 255);
}

/// For each of `to` pixels: the two of `from` pixels it lies between, and how
/// far it is towards the second, of 256. The first `near` and the last `far`
/// are taken as they are.
fn stretched(to: i32, from: i32, near: i32, far: i32) -> Vec<(usize, usize, u32)> {
    // With no room for both ends they share what there is.
    let (mut near, mut far) = (
        near.clamp(0, from),
        far.clamp(0, from - near.clamp(0, from)),
    );
    if near + far > to {
        near = near * to / (near + far);
        far = to - near;
    }
    let (middle_to, middle_from) = (to - near - far, from - near - far);
    (0..to)
        .map(|i| {
            if i < near {
                (i as usize, i as usize, 0)
            } else if i >= to - far {
                let at = (from - (to - i)) as usize;
                (at, at, 0)
            } else if middle_from <= 0 {
                let at = near.min(from - 1) as usize;
                (at, at, 0)
            } else {
                let at = (i - near) as f32 + 0.5;
                let at = at * middle_from as f32 / middle_to as f32 - 0.5;
                let at = at.clamp(0.0, (middle_from - 1) as f32);
                let first = near + at.floor() as i32;
                let next = (first + 1).min(near + middle_from - 1);
                let share = ((at - at.floor()) * 256.0).round() as u32;
                (first as usize, next as usize, share)
            }
        })
        .collect()
}

#[cfg(test)]
#[path = "pack_tests.rs"]
mod tests;
