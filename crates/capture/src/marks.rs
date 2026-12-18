//! Marks: numbered labels drawn on a picture, so a model can point at a
//! control it cannot name.
//!
//! A label is a black box with white digits and a white outline, which
//! reads on any background. It sits at the top-left corner of its rectangle
//! unless it would cover the rectangle's centre or another label; then it
//! moves beside the rectangle. The digits are a 5x7 font kept in this file.
//!
//! Nothing here touches the operating system.

use deskhawk_core::{Error, Rect, Result};

/// The digits 0 to 9, 5 wide and 7 high. Each row is 5 bits, left pixel first.
const GLYPHS: [[u8; 7]; 10] = [
    [
        0b01110, 0b10001, 0b10011, 0b10101, 0b11001, 0b10001, 0b01110,
    ],
    [
        0b00100, 0b01100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110,
    ],
    [
        0b01110, 0b10001, 0b00001, 0b00010, 0b00100, 0b01000, 0b11111,
    ],
    [
        0b01110, 0b10001, 0b00001, 0b00110, 0b00001, 0b10001, 0b01110,
    ],
    [
        0b00010, 0b00110, 0b01010, 0b10010, 0b11111, 0b00010, 0b00010,
    ],
    [
        0b11111, 0b10000, 0b11110, 0b00001, 0b00001, 0b10001, 0b01110,
    ],
    [
        0b00110, 0b01000, 0b10000, 0b11110, 0b10001, 0b10001, 0b01110,
    ],
    [
        0b11111, 0b00001, 0b00010, 0b00100, 0b01000, 0b01000, 0b01000,
    ],
    [
        0b01110, 0b10001, 0b10001, 0b01110, 0b10001, 0b10001, 0b01110,
    ],
    [
        0b01110, 0b10001, 0b10001, 0b01111, 0b00001, 0b00010, 0b01100,
    ],
];

const GLYPH_W: i32 = 5;
const GLYPH_H: i32 = 7;
const BOX: [u8; 3] = [0, 0, 0];
const INK: [u8; 3] = [255, 255, 255];
/// How far around a rectangle a free place for its label is searched, in labels.
const SEARCH_RINGS: i32 = 12;

/// The rows of one digit: 5 bits each, left pixel in bit 4.
pub(crate) fn glyph(digit: u32) -> [u8; 7] {
    GLYPHS[(digit % 10) as usize]
}

/// Picture pixels per font pixel. 2 on a picture 1,024 pixels long, and
/// more on a larger one, so labels drawn before scaling down stay readable
/// at 1,024.
pub fn label_scale(width: u32, height: u32) -> u32 {
    let long = width.max(height);
    (long.saturating_add(256) / 512).clamp(2, 8)
}

fn digits_of(n: u32) -> Vec<u32> {
    let mut digits: Vec<u32> = Vec::new();
    let mut rest = n;
    loop {
        digits.push(rest % 10);
        rest /= 10;
        if rest == 0 {
            break;
        }
    }
    digits.reverse();
    digits
}

/// Outline thickness and inner padding for a scale.
fn frame_of(scale: i32) -> (i32, i32) {
    ((scale / 2).max(1), scale)
}

/// The size of the label for `n`, outline included.
fn label_size(n: u32, scale: i32) -> (i32, i32) {
    let count = digits_of(n).len() as i32;
    let (outline, pad) = frame_of(scale);
    let edge = 2 * (outline + pad);
    (
        count * GLYPH_W * scale + (count - 1) * scale + edge,
        GLYPH_H * scale + edge,
    )
}

fn overlaps(a: &Rect, b: &Rect) -> bool {
    a.x < b.x + b.w && b.x < a.x + a.w && a.y < b.y + b.h && b.y < a.y + a.h
}

/// Where each label goes: one box per mark, in the order given. The boxes
/// lie inside the picture and do not overlap while the picture has room.
pub fn place_marks(width: u32, height: u32, marks: &[(u32, Rect)]) -> Vec<Rect> {
    let scale = label_scale(width, height) as i32;
    let (w, h) = (
        width.min(i32::MAX as u32) as i32,
        height.min(i32::MAX as u32) as i32,
    );
    let centres: Vec<(i64, i64)> = marks
        .iter()
        .map(|(_, r)| (r.x as i64 + r.w as i64 / 2, r.y as i64 + r.h as i64 / 2))
        .collect();
    let holds = |b: &Rect, c: (i64, i64)| {
        c.0 >= b.x as i64
            && c.1 >= b.y as i64
            && c.0 < b.x as i64 + b.w as i64
            && c.1 < b.y as i64 + b.h as i64
    };
    let mut placed: Vec<Rect> = Vec::with_capacity(marks.len());

    for (i, (n, rect)) in marks.iter().enumerate() {
        let (lw, lh) = label_size(*n, scale);
        let at = |x: i32, y: i32| {
            Rect::new(
                x.clamp(0, (w - lw).max(0)),
                y.clamp(0, (h - lh).max(0)),
                lw,
                lh,
            )
        };
        let (rx, ry) = (rect.x.clamp(-lw, w), rect.y.clamp(-lh, h));
        let (below, right) = (
            rect.y.saturating_add(rect.h).clamp(-lh, h),
            rect.x.saturating_add(rect.w).clamp(-lw, w),
        );

        // In order of preference: on the corner, above, left, below, right,
        // then in rings around the corner.
        let mut spots = vec![
            at(rx, ry),
            at(rx, ry - lh),
            at(rx - lw, ry),
            at(rx, below),
            at(right, ry),
            at(rx - lw, ry - lh),
        ];
        for ring in 1..=SEARCH_RINGS {
            for dy in -ring..=ring {
                for dx in -ring..=ring {
                    if dx.abs() == ring || dy.abs() == ring {
                        spots.push(at(rx + dx * lw, ry + dy * lh));
                    }
                }
            }
        }

        let free = |b: &Rect| !placed.iter().any(|p| overlaps(p, b));
        let off_own = |b: &Rect| !holds(b, centres[i]);
        let off_others = |b: &Rect| {
            !centres
                .iter()
                .enumerate()
                .any(|(j, c)| j != i && holds(b, *c))
        };
        let chosen = spots
            .iter()
            .find(|b| free(b) && off_own(b) && off_others(b))
            .or_else(|| spots.iter().find(|b| free(b) && off_own(b)))
            .or_else(|| spots.iter().find(|b| free(b)))
            .copied()
            .or_else(|| {
                // Crowded around the corner: the first free place in the picture.
                (0..=(h - lh).max(0))
                    .step_by(lh.max(1) as usize)
                    .flat_map(|y| {
                        (0..=(w - lw).max(0))
                            .step_by(lw.max(1) as usize)
                            .map(move |x| (x, y))
                    })
                    .map(|(x, y)| at(x, y))
                    .find(|b| free(b))
            })
            .unwrap_or(spots[0]);
        placed.push(chosen);
    }
    placed
}

fn fill(rgb: &mut [u8], width: i32, height: i32, area: Rect, color: [u8; 3]) {
    let x0 = area.x.max(0);
    let y0 = area.y.max(0);
    let x1 = area.x.saturating_add(area.w).min(width);
    let y1 = area.y.saturating_add(area.h).min(height);
    for y in y0..y1 {
        for x in x0..x1 {
            let at = (y as usize * width as usize + x as usize) * 3;
            rgb[at..at + 3].copy_from_slice(&color);
        }
    }
}

/// Draw a numbered label for every mark on an RGB picture (3 bytes per
/// pixel, top row first). A mark is a number and the rectangle it names, in
/// the picture's own pixels. Returns the box of each label, in the order
/// given.
pub fn draw_marks(
    rgb: &mut [u8],
    width: u32,
    height: u32,
    marks: &[(u32, Rect)],
) -> Result<Vec<Rect>> {
    if width == 0
        || height == 0
        || width > i32::MAX as u32
        || height > i32::MAX as u32
        || rgb.len() as u64 != width as u64 * height as u64 * 3
    {
        return Err(Error::invalid("image size does not match its pixels"));
    }
    let scale = label_scale(width, height) as i32;
    let (outline, pad) = frame_of(scale);
    let (w, h) = (width as i32, height as i32);
    let boxes = place_marks(width, height, marks);
    for ((n, _), b) in marks.iter().zip(&boxes) {
        fill(rgb, w, h, *b, INK);
        fill(
            rgb,
            w,
            h,
            Rect::new(
                b.x + outline,
                b.y + outline,
                b.w - 2 * outline,
                b.h - 2 * outline,
            ),
            BOX,
        );
        let mut x = b.x + outline + pad;
        let y = b.y + outline + pad;
        for digit in digits_of(*n) {
            for (row, bits) in glyph(digit).iter().enumerate() {
                for col in 0..GLYPH_W {
                    if bits & (0x10 >> col) != 0 {
                        fill(
                            rgb,
                            w,
                            h,
                            Rect::new(x + col * scale, y + row as i32 * scale, scale, scale),
                            INK,
                        );
                    }
                }
            }
            x += (GLYPH_W + 1) * scale;
        }
    }
    Ok(boxes)
}

#[cfg(test)]
mod tests {
    use super::*;

    const GREY: u8 = 128;

    fn canvas(w: u32, h: u32) -> Vec<u8> {
        vec![GREY; (w * h * 3) as usize]
    }

    fn pixel(rgb: &[u8], w: u32, x: i32, y: i32) -> [u8; 3] {
        let at = ((y as u32 * w + x as u32) * 3) as usize;
        [rgb[at], rgb[at + 1], rgb[at + 2]]
    }

    /// The font, written out a second time as pictures.
    const DIGITS: [[&str; 7]; 10] = [
        [
            ".###.", "#...#", "#..##", "#.#.#", "##..#", "#...#", ".###.",
        ],
        [
            "..#..", ".##..", "..#..", "..#..", "..#..", "..#..", ".###.",
        ],
        [
            ".###.", "#...#", "....#", "...#.", "..#..", ".#...", "#####",
        ],
        [
            ".###.", "#...#", "....#", "..##.", "....#", "#...#", ".###.",
        ],
        [
            "...#.", "..##.", ".#.#.", "#..#.", "#####", "...#.", "...#.",
        ],
        [
            "#####", "#....", "####.", "....#", "....#", "#...#", ".###.",
        ],
        [
            "..##.", ".#...", "#....", "####.", "#...#", "#...#", ".###.",
        ],
        [
            "#####", "....#", "...#.", "..#..", ".#...", ".#...", ".#...",
        ],
        [
            ".###.", "#...#", "#...#", ".###.", "#...#", "#...#", ".###.",
        ],
        [
            ".###.", "#...#", "#...#", ".####", "....#", "...#.", ".##..",
        ],
    ];

    #[test]
    fn the_scale_gives_readable_digits_at_1024() {
        assert_eq!(label_scale(1024, 576), 2);
        assert_eq!(label_scale(300, 200), 2);
        assert_eq!(label_scale(2560, 1440), 5);
        assert_eq!(label_scale(1440, 2560), 5);
        assert_eq!(label_scale(20000, 100), 8);
        // A full-size frame scaled to 1,024 keeps two pixels per font pixel.
        assert!(label_scale(2560, 1440) as f32 * 1024.0 / 2560.0 >= 2.0);
    }

    #[test]
    fn every_digit_is_drawn_as_its_picture() {
        let (w, h) = (1024u32, 576u32);
        for digit in 0..10u32 {
            let mut rgb = canvas(w, h);
            let boxes =
                draw_marks(&mut rgb, w, h, &[(digit, Rect::new(400, 300, 200, 100))]).unwrap();
            let b = boxes[0];
            assert_eq!(b, Rect::new(400, 300, 5 * 2 + 6, 7 * 2 + 6));
            for (row, line) in DIGITS[digit as usize].iter().enumerate() {
                for (col, mark) in line.bytes().enumerate() {
                    let want = if mark == b'#' { INK } else { BOX };
                    for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                        let (x, y) = (b.x + 3 + col as i32 * 2 + dx, b.y + 3 + row as i32 * 2 + dy);
                        assert_eq!(
                            pixel(&rgb, w, x, y),
                            want,
                            "digit {digit} font pixel {col},{row}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn a_label_has_an_outline_and_leaves_the_rest_alone() {
        let (w, h) = (1024u32, 576u32);
        let mut rgb = canvas(w, h);
        let b = draw_marks(&mut rgb, w, h, &[(8, Rect::new(400, 300, 200, 100))]).unwrap()[0];
        for x in b.x..b.x + b.w {
            assert_eq!(pixel(&rgb, w, x, b.y), INK);
            assert_eq!(pixel(&rgb, w, x, b.y + b.h - 1), INK);
        }
        for y in b.y..b.y + b.h {
            assert_eq!(pixel(&rgb, w, b.x, y), INK);
            assert_eq!(pixel(&rgb, w, b.x + b.w - 1, y), INK);
        }
        // Inside the outline, around the digit, the box is black.
        assert_eq!(pixel(&rgb, w, b.x + 1, b.y + 1), BOX);
        assert_eq!(pixel(&rgb, w, b.x + b.w - 2, b.y + b.h - 2), BOX);
        // Outside the label nothing changed.
        let changed = (0..h as i32)
            .flat_map(|y| (0..w as i32).map(move |x| (x, y)))
            .filter(|&(x, y)| pixel(&rgb, w, x, y) != [GREY; 3])
            .count();
        assert_eq!(changed, (b.w * b.h) as usize);
    }

    #[test]
    fn numbers_with_several_digits_are_drawn_left_to_right() {
        let (w, h) = (1024u32, 576u32);
        let mut rgb = canvas(w, h);
        let b = draw_marks(&mut rgb, w, h, &[(407, Rect::new(100, 100, 300, 200))]).unwrap()[0];
        assert_eq!((b.w, b.h), (3 * 10 + 2 * 2 + 6, 20));
        for (i, digit) in [4usize, 0, 7].into_iter().enumerate() {
            for (row, line) in DIGITS[digit].iter().enumerate() {
                for (col, mark) in line.bytes().enumerate() {
                    let want = if mark == b'#' { INK } else { BOX };
                    let (x, y) = (
                        b.x + 3 + i as i32 * 12 + col as i32 * 2,
                        b.y + 3 + row as i32 * 2,
                    );
                    assert_eq!(
                        pixel(&rgb, w, x, y),
                        want,
                        "digit {digit} at place {i}, font pixel {col},{row}"
                    );
                }
            }
        }
    }

    #[test]
    fn labels_stay_inside_the_picture() {
        let (w, h) = (640u32, 480u32);
        let marks = [
            (1, Rect::new(0, 0, 10, 10)),
            (22, Rect::new(630, 0, 10, 10)),
            (333, Rect::new(0, 470, 10, 10)),
            (4444, Rect::new(630, 470, 10, 10)),
            (5, Rect::new(-50, -50, 20, 20)),
            (6, Rect::new(5000, 5000, 20, 20)),
            (7, Rect::new(-10, 200, 30, 30)),
            (4_000_000_000, Rect::new(600, 200, 100, 100)),
            (9, Rect::new(i32::MAX - 5, i32::MIN + 5, i32::MAX, i32::MAX)),
        ];
        let mut rgb = canvas(w, h);
        let boxes = draw_marks(&mut rgb, w, h, &marks).unwrap();
        assert_eq!(boxes.len(), marks.len());
        for b in &boxes {
            assert!(
                b.x >= 0 && b.y >= 0 && b.x + b.w <= w as i32 && b.y + b.h <= h as i32,
                "{b:?}"
            );
        }
    }

    #[test]
    fn close_marks_do_not_overlap() {
        let (w, h) = (1024u32, 576u32);
        // Four controls on one corner, and a tight row of small ones.
        let mut marks = vec![
            (1, Rect::new(300, 200, 120, 40)),
            (2, Rect::new(300, 200, 120, 40)),
            (3, Rect::new(302, 203, 90, 30)),
            (4, Rect::new(298, 198, 200, 100)),
        ];
        for i in 0..12 {
            marks.push((10 + i, Rect::new(500 + i as i32 * 6, 300, 5, 5)));
        }
        let boxes = place_marks(w, h, &marks);
        for (i, a) in boxes.iter().enumerate() {
            for b in &boxes[i + 1..] {
                assert!(!overlaps(a, b), "{a:?} overlaps {b:?}");
            }
        }
    }

    #[test]
    fn a_label_never_covers_the_centre_of_a_small_control() {
        let (w, h) = (1024u32, 576u32);
        // A 16x16 icon button: the label is larger than the control.
        let small = Rect::new(500, 300, 16, 16);
        let b = place_marks(w, h, &[(3, small)])[0];
        let (cx, cy) = small.center();
        assert!(!b.contains(cx, cy), "{b:?} covers the centre of {small:?}");
        // It sits right above the control.
        assert_eq!(b, Rect::new(500, 300 - 20, 16, 20));
        // A large control keeps its label on the corner.
        let large = Rect::new(100, 100, 300, 200);
        assert_eq!(
            place_marks(w, h, &[(3, large)])[0],
            Rect::new(100, 100, 16, 20)
        );
        // In a row of small controls no label covers any of their centres.
        let row: Vec<(u32, Rect)> = (0..8)
            .map(|i| (i, Rect::new(200 + i as i32 * 20, 50, 16, 16)))
            .collect();
        let boxes = place_marks(w, h, &row);
        for b in &boxes {
            for (_, r) in &row {
                let (cx, cy) = r.center();
                assert!(!b.contains(cx, cy), "{b:?} covers the centre of {r:?}");
            }
        }
    }

    #[test]
    fn a_picture_smaller_than_a_label_is_drawn_without_a_panic() {
        let mut rgb = canvas(6, 5);
        let boxes = draw_marks(&mut rgb, 6, 5, &[(88, Rect::new(0, 0, 6, 5))]).unwrap();
        assert_eq!(boxes.len(), 1);
        let mut one = canvas(1, 1);
        assert!(draw_marks(
            &mut one,
            1,
            1,
            &[(1, Rect::new(0, 0, 1, 1)), (2, Rect::new(0, 0, 1, 1))]
        )
        .is_ok());
    }

    #[test]
    fn a_picture_of_the_wrong_size_is_an_error() {
        let mut rgb = vec![0u8; 10];
        assert!(draw_marks(&mut rgb, 4, 4, &[]).is_err());
        assert!(draw_marks(&mut [], 0, 0, &[]).is_err());
    }

    #[test]
    fn no_marks_change_nothing() {
        let mut rgb = canvas(64, 64);
        assert!(draw_marks(&mut rgb, 64, 64, &[]).unwrap().is_empty());
        assert!(rgb.iter().all(|&b| b == GREY));
    }
}
