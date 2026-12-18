//! Regions and colours: what a surface looks like, as data.
//!
//! [`colors_of`] names the colour that covers most of a rectangle and the
//! next one. [`segment`] splits a surface into visually separate blocks:
//! flat fills, blocks of text and pictures. Both read a frame that is
//! already in memory; nothing here touches the operating system.

use deskhawk_core::{ColorShare, Error, Rect, Result};

use crate::frame::{Area, Frame};
use crate::pixels::color_name;

/// Most regions [`segment`] returns.
pub const MAX_REGIONS: usize = 200;

/// Side of the cells a surface is judged in, in pixels.
const CELL: u32 = 8;
/// Largest spread of a channel inside a cell that still counts as one colour.
const FLAT_SPREAD: u8 = 12;
/// Smallest step between two neighbouring pixels that counts as an edge.
const EDGE_STEP: u8 = 24;
/// Largest spread of a cell with no edge in it that still joins a flat block.
const SOFT_SPREAD: u8 = 48;
/// Two flat cells join when every channel of their colours is this close.
const FLAT_JOIN: u8 = 16;
/// Colours this close in every channel count as one in [`colors_of`].
const SAME_COLOR: i32 = 20;
/// A colour is a mixture of the fill and another colour only when that
/// other colour is at least this much further from the fill, summed over
/// the channels.
const BLEND_STEP: i32 = 48;
/// How far outside the span from the fill to the other colour a channel of
/// a mixture may lie.
const BLEND_SLACK: i32 = 8;
/// Share of a busy cell its main colour must cover for the cell to read as
/// text on a background instead of a picture.
const TEXT_BACKGROUND: f32 = 0.40;
/// Smallest flat block worth reporting, in cells.
const MIN_FLAT_CELLS: usize = 4;
/// Smallest text or picture block worth reporting, in cells.
const MIN_BUSY_CELLS: usize = 2;

/// What a block of a surface is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum RegionKind {
    /// One colour.
    Flat,
    /// Marks on a background: text, or glyphs that read like it.
    Text,
    /// Many colours: a picture, a chart, a gradient.
    Image,
}

impl RegionKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            RegionKind::Flat => "flat",
            RegionKind::Text => "text",
            RegionKind::Image => "image",
        }
    }
}

/// The two main colours of a rectangle.
#[derive(Clone, Debug, PartialEq)]
pub struct Colors {
    /// The colour that covers most of the rectangle.
    pub fill: ColorShare,
    /// The next colour by share that is not a shade of the fill: usually the
    /// text or the icon. `None` when the rectangle is one colour.
    pub ink: Option<ColorShare>,
}

/// One visually separate block of a surface.
#[derive(Clone, Debug, PartialEq)]
pub struct Region {
    /// Screen rectangle around the block.
    pub rect: Rect,
    pub kind: RegionKind,
    pub colors: Colors,
}

fn outside() -> Error {
    Error::invalid("the rectangle is outside the frame")
}

/// The fill and ink colours of a screen rectangle of the frame, with the
/// colour names of [`crate::pixels::color_name`].
///
/// Pixels are grouped by the top 4 bits of each channel, as in
/// [`crate::pixels::main_colors`]. Groups within a few shades of the largest
/// one count towards the fill, so a fill that straddles two groups is still
/// one colour and the ink is a different colour, not a shade of the fill.
///
/// The ink is the largest other colour that is not a mixture of the fill
/// and a third colour. The smoothed edges of text are such mixtures, and
/// with coloured smoothing one of them can cover more pixels than the
/// colour of the letters itself.
pub fn colors_of(frame: &Frame, rect: Rect) -> Result<Colors> {
    let area = frame.area(rect).ok_or_else(outside)?;
    colors_in(&frame.bgra, frame.width, area).ok_or_else(outside)
}

pub(crate) fn colors_in(bgra: &[u8], width: u32, area: Area) -> Option<Colors> {
    if area.is_empty() {
        return None;
    }
    // Per group: count, then the sums of red, green and blue.
    let mut groups = vec![[0u64; 4]; 4096];
    let stride = width as usize * 4;
    for row in area.y..area.bottom() {
        let start = row as usize * stride + area.x as usize * 4;
        let line = bgra.get(start..start + area.w as usize * 4)?;
        for px in line.chunks_exact(4) {
            let key =
                ((px[2] as usize >> 4) << 8) | ((px[1] as usize >> 4) << 4) | (px[0] as usize >> 4);
            let g = &mut groups[key];
            g[0] += 1;
            g[1] += px[2] as u64;
            g[2] += px[1] as u64;
            g[3] += px[0] as u64;
        }
    }
    // (count, average colour), largest first; equal counts in group order.
    let mut used: Vec<(u64, [i32; 3])> = groups
        .iter()
        .filter(|g| g[0] > 0)
        .map(|g| {
            (
                g[0],
                [
                    (g[1] / g[0]) as i32,
                    (g[2] / g[0]) as i32,
                    (g[3] / g[0]) as i32,
                ],
            )
        })
        .collect();
    used.sort_by_key(|group| std::cmp::Reverse(group.0));
    let total = area.pixels() as f32;
    let near = |a: &[i32; 3], b: &[i32; 3]| (0..3).all(|i| (a[i] - b[i]).abs() <= SAME_COLOR);
    let share = |seed: &[i32; 3], not: Option<&[i32; 3]>| -> f32 {
        used.iter()
            .filter(|(_, c)| near(c, seed) && not.is_none_or(|n| !near(c, n)))
            .map(|(n, _)| *n)
            .sum::<u64>() as f32
            / total
    };
    let name = |c: &[i32; 3], share: f32| ColorShare {
        hex: format!("#{:02X}{:02X}{:02X}", c[0], c[1], c[2]),
        name: color_name(c[0] as u8, c[1] as u8, c[2] as u8),
        share,
    };

    let fill = used.first()?.1;
    let far = |c: &[i32; 3]| (0..3).map(|i| (c[i] - fill[i]).abs()).sum::<i32>();
    // A mixture lies between the fill and the colour it leads to in every
    // channel, and that colour is there in numbers of the same order.
    let blend = |n: u64, c: &[i32; 3]| {
        used.iter().any(|(kn, k)| {
            kn.saturating_mul(4) >= n
                && !near(k, &fill)
                && far(k) >= far(c) + BLEND_STEP
                && (0..3).all(|i| {
                    c[i] >= fill[i].min(k[i]) - BLEND_SLACK
                        && c[i] <= fill[i].max(k[i]) + BLEND_SLACK
                })
        })
    };
    let ink = used
        .iter()
        .find(|(n, c)| !near(c, &fill) && !blend(*n, c))
        .map(|(_, c)| *c);
    Some(Colors {
        fill: name(&fill, share(&fill, None)),
        ink: ink.map(|c| name(&c, share(&c, Some(&fill)))),
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Cell {
    /// One colour.
    Flat,
    /// A straight boundary between blocks: steps in one direction only.
    Edge,
    /// Marks on a background.
    Text,
    /// Many colours.
    Image,
}

/// Judge one cell of the picture.
fn judge(bgra: &[u8], stride: usize, x: u32, y: u32, w: u32, h: u32) -> (Cell, [u8; 3]) {
    let (x, y, w, h) = (x as usize, y as usize, w as usize, h as usize);
    let px = |cx: usize, cy: usize| -> [u8; 3] {
        let at = (y + cy) * stride + (x + cx) * 4;
        [bgra[at + 2], bgra[at + 1], bgra[at]]
    };
    let step = |a: [u8; 3], b: [u8; 3]| (0..3).any(|i| a[i].abs_diff(b[i]) > EDGE_STEP);

    let mut low = [255u8; 3];
    let mut high = [0u8; 3];
    let mut sum = [0u32; 3];
    let mut keys = [0u16; (CELL * CELL) as usize];
    let (mut across, mut down) = (0u32, 0u32);
    for cy in 0..h {
        for cx in 0..w {
            let p = px(cx, cy);
            for i in 0..3 {
                low[i] = low[i].min(p[i]);
                high[i] = high[i].max(p[i]);
                sum[i] += p[i] as u32;
            }
            keys[cy * w + cx] =
                ((p[0] as u16 >> 4) << 8) | ((p[1] as u16 >> 4) << 4) | (p[2] as u16 >> 4);
            if cx > 0 && step(px(cx - 1, cy), p) {
                across += 1;
            }
            if cy > 0 && step(px(cx, cy - 1), p) {
                down += 1;
            }
        }
    }
    let n = (w * h) as u32;
    let mean = [(sum[0] / n) as u8, (sum[1] / n) as u8, (sum[2] / n) as u8];
    let spread = (0..3).map(|i| high[i] - low[i]).max().unwrap_or(0);
    if spread <= FLAT_SPREAD {
        return (Cell::Flat, mean);
    }
    if across + down == 0 {
        // A soft gradient: no edge anywhere in the cell.
        return (
            if spread <= SOFT_SPREAD {
                Cell::Flat
            } else {
                Cell::Image
            },
            mean,
        );
    }
    if across.min(down) <= 2 {
        return (Cell::Edge, mean);
    }
    // The share of the cell its largest colour group covers.
    let keys = &mut keys[..n as usize];
    keys.sort_unstable();
    let (mut best, mut run) = (1u32, 1u32);
    for pair in keys.windows(2) {
        run = if pair[0] == pair[1] { run + 1 } else { 1 };
        best = best.max(run);
    }
    (
        if best as f32 / n as f32 >= TEXT_BACKGROUND {
            Cell::Text
        } else {
            Cell::Image
        },
        mean,
    )
}

struct Block {
    kind: RegionKind,
    cells: usize,
    /// First and last column and row, in cells.
    c0: u32,
    c1: u32,
    r0: u32,
    r1: u32,
}

/// Split a screen rectangle of the frame into visually separate blocks.
///
/// The rectangle is judged in 8x8 cells: one colour, a straight edge, marks
/// on a background, or many colours. Neighbouring cells of a kind form a
/// block; a block is reported with the rectangle around it and its colours.
/// The same picture always gives the same regions, in reading order, and
/// never more than [`MAX_REGIONS`]: when there are more, the largest stay.
pub fn segment(frame: &Frame, rect: Rect) -> Result<Vec<Region>> {
    let area = frame.area(rect).ok_or_else(outside)?;
    let blocks = segment_area(&frame.bgra, frame.width, area);
    Ok(blocks
        .into_iter()
        .map(|(a, kind, colors)| Region {
            rect: frame.screen(a),
            kind,
            colors,
        })
        .collect())
}

pub(crate) fn segment_area(bgra: &[u8], width: u32, area: Area) -> Vec<(Area, RegionKind, Colors)> {
    let stride = width as usize * 4;
    let needed = (area.bottom() as usize).saturating_sub(1) * stride + area.right() as usize * 4;
    if area.is_empty() || bgra.len() < needed {
        return Vec::new();
    }
    let cols = area.w.div_ceil(CELL);
    let rows = area.h.div_ceil(CELL);
    let at = |c: u32, r: u32| (r * cols + c) as usize;

    let mut cells = Vec::with_capacity((cols * rows) as usize);
    for r in 0..rows {
        for c in 0..cols {
            let (x, y) = (area.x + c * CELL, area.y + r * CELL);
            cells.push(judge(
                bgra,
                stride,
                x,
                y,
                CELL.min(area.right() - x),
                CELL.min(area.bottom() - y),
            ));
        }
    }

    // A lone upright stroke reads as an edge. Next to text on its row it is text.
    let judged: Vec<Cell> = cells.iter().map(|c| c.0).collect();
    for r in 0..rows {
        for c in 0..cols {
            if judged[at(c, r)] == Cell::Edge
                && ((c > 0 && judged[at(c - 1, r)] == Cell::Text)
                    || (c + 1 < cols && judged[at(c + 1, r)] == Cell::Text))
            {
                cells[at(c, r)].0 = Cell::Text;
            }
        }
    }

    let busy = |cell: Cell| matches!(cell, Cell::Text | Cell::Image);
    let mut seen = vec![false; cells.len()];
    let mut blocks: Vec<Block> = Vec::new();
    let mut stack: Vec<(u32, u32)> = Vec::new();
    for r in 0..rows {
        for c in 0..cols {
            if seen[at(c, r)] {
                continue;
            }
            let (class, seed) = cells[at(c, r)];
            if class == Cell::Edge {
                continue;
            }
            seen[at(c, r)] = true;
            stack.push((c, r));
            let mut block = Block {
                kind: RegionKind::Flat,
                cells: 0,
                c0: c,
                c1: c,
                r0: r,
                r1: r,
            };
            let mut pictures = 0usize;
            while let Some((bc, br)) = stack.pop() {
                block.cells += 1;
                block.c0 = block.c0.min(bc);
                block.c1 = block.c1.max(bc);
                block.r0 = block.r0.min(br);
                block.r1 = block.r1.max(br);
                if cells[at(bc, br)].0 == Cell::Image {
                    pictures += 1;
                }
                let mut visit = |nc: i64, nr: i64, stack: &mut Vec<(u32, u32)>| {
                    if nc < 0 || nr < 0 || nc >= cols as i64 || nr >= rows as i64 {
                        return;
                    }
                    let (nc, nr) = (nc as u32, nr as u32);
                    if seen[at(nc, nr)] {
                        return;
                    }
                    let (other, color) = cells[at(nc, nr)];
                    let joins = if busy(class) {
                        busy(other)
                    } else {
                        other == Cell::Flat
                            && (0..3).all(|i| color[i].abs_diff(seed[i]) <= FLAT_JOIN)
                    };
                    if joins {
                        seen[at(nc, nr)] = true;
                        stack.push((nc, nr));
                    }
                };
                let (bc, br) = (bc as i64, br as i64);
                if busy(class) {
                    // Marks join across corners and across one empty cell on
                    // their row, which is the gap between two words.
                    for (dc, dr) in [
                        (-1, -1),
                        (0, -1),
                        (1, -1),
                        (-1, 0),
                        (1, 0),
                        (-1, 1),
                        (0, 1),
                        (1, 1),
                        (-2, 0),
                        (2, 0),
                    ] {
                        visit(bc + dc, br + dr, &mut stack);
                    }
                } else {
                    for (dc, dr) in [(0, -1), (-1, 0), (1, 0), (0, 1)] {
                        visit(bc + dc, br + dr, &mut stack);
                    }
                }
            }
            if busy(class) {
                block.kind = if pictures * 3 >= block.cells {
                    RegionKind::Image
                } else {
                    RegionKind::Text
                };
            }
            let enough = if busy(class) {
                MIN_BUSY_CELLS
            } else {
                MIN_FLAT_CELLS
            };
            if block.cells >= enough {
                blocks.push(block);
            }
        }
    }

    let px = |b: &Block| {
        let x = area.x + b.c0 * CELL;
        let y = area.y + b.r0 * CELL;
        Area::new(
            x,
            y,
            (area.x + (b.c1 + 1) * CELL).min(area.right()) - x,
            (area.y + (b.r1 + 1) * CELL).min(area.bottom()) - y,
        )
    };
    // A flat patch inside a picture is part of the picture.
    let pictures: Vec<Area> = blocks
        .iter()
        .filter(|b| b.kind == RegionKind::Image)
        .map(&px)
        .collect();
    let mut out: Vec<(Area, RegionKind)> = blocks
        .iter()
        .map(|b| (px(b), b.kind))
        .filter(|(a, kind)| {
            *kind != RegionKind::Flat || !pictures.iter().any(|p| p.intersection(a) == *a)
        })
        .collect();

    // Keep the largest, then put them in reading order.
    out.sort_by(|a, b| {
        b.0.pixels()
            .cmp(&a.0.pixels())
            .then((a.0.y, a.0.x, a.1).cmp(&(b.0.y, b.0.x, b.1)))
    });
    out.truncate(MAX_REGIONS);
    out.sort_by_key(|(a, kind)| (a.y, a.x, a.h, a.w, *kind));
    out.into_iter()
        .filter_map(|(a, kind)| colors_in(bgra, width, a).map(|colors| (a, kind, colors)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::marks;

    const WHITE: [u8; 3] = [255, 255, 255];
    const GREY: [u8; 3] = [225, 225, 225];
    const BLUE: [u8; 3] = [0, 120, 215];
    const BLACK: [u8; 3] = [0, 0, 0];

    /// A canvas in RGB that becomes a frame at screen position 1000,500.
    struct Canvas {
        w: u32,
        h: u32,
        rgb: Vec<u8>,
    }

    impl Canvas {
        fn new(w: u32, h: u32, color: [u8; 3]) -> Self {
            Self {
                w,
                h,
                rgb: color
                    .iter()
                    .copied()
                    .cycle()
                    .take((w * h * 3) as usize)
                    .collect(),
            }
        }
        fn set(&mut self, x: u32, y: u32, color: [u8; 3]) {
            let at = ((y * self.w + x) * 3) as usize;
            self.rgb[at..at + 3].copy_from_slice(&color);
        }
        fn fill(&mut self, x: u32, y: u32, w: u32, h: u32, color: [u8; 3]) {
            for py in y..y + h {
                for px in x..x + w {
                    self.set(px, py, color);
                }
            }
        }
        /// Lines of digits, drawn with the font the marks use: the nearest
        /// thing to text that needs no font file.
        fn text(&mut self, x: u32, y: u32, lines: u32, digits: u32, color: [u8; 3]) {
            for line in 0..lines {
                for d in 0..digits {
                    let glyph = marks::glyph((d + line) % 10);
                    for (gy, row) in glyph.iter().enumerate() {
                        for gx in 0..5u32 {
                            if row & (0x10 >> gx) != 0 {
                                self.fill(
                                    x + d * 12 + gx * 2,
                                    y + line * 20 + gy as u32 * 2,
                                    2,
                                    2,
                                    color,
                                );
                            }
                        }
                    }
                }
            }
        }
        /// A block of pixels that never repeats: a stand-in for a photo.
        fn picture(&mut self, x: u32, y: u32, w: u32, h: u32) {
            let mut state = 0x2545_F491_4F6C_DD1Du64;
            for py in y..y + h {
                for px in x..x + w {
                    state ^= state << 13;
                    state ^= state >> 7;
                    state ^= state << 17;
                    self.set(
                        px,
                        py,
                        [(state >> 8) as u8, (state >> 24) as u8, (state >> 40) as u8],
                    );
                }
            }
        }
        fn frame(&self) -> Frame {
            let mut bgra = Vec::with_capacity((self.w * self.h * 4) as usize);
            for px in self.rgb.chunks_exact(3) {
                bgra.extend_from_slice(&[px[2], px[1], px[0], 255]);
            }
            Frame::new(1000, 500, self.w, self.h, bgra).unwrap()
        }
    }

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 0.005
    }

    #[test]
    fn fill_is_the_largest_colour_and_ink_the_next() {
        let mut c = Canvas::new(100, 100, WHITE);
        c.fill(0, 0, 50, 50, BLACK);
        c.fill(50, 0, 10, 50, [220, 0, 0]);
        let colors = colors_of(&c.frame(), Rect::new(1000, 500, 100, 100)).unwrap();
        assert_eq!(
            (colors.fill.hex.as_str(), colors.fill.name.as_str()),
            ("#FFFFFF", "white")
        );
        assert!(close(colors.fill.share, 0.70));
        let ink = colors.ink.unwrap();
        assert_eq!((ink.hex.as_str(), ink.name.as_str()), ("#000000", "black"));
        assert!(close(ink.share, 0.25));
    }

    #[test]
    fn a_rectangle_is_read_alone_and_one_colour_has_no_ink() {
        let mut c = Canvas::new(100, 100, WHITE);
        c.fill(20, 20, 40, 40, BLUE);
        let f = c.frame();
        let colors = colors_of(&f, Rect::new(1020, 520, 40, 40)).unwrap();
        assert_eq!(
            (colors.fill.hex.as_str(), colors.fill.name.as_str()),
            ("#0078D7", "blue")
        );
        assert!(close(colors.fill.share, 1.0));
        assert_eq!(colors.ink, None);
        // A rectangle that hangs over the frame is cut to it.
        let colors = colors_of(&f, Rect::new(900, 400, 140, 140)).unwrap();
        assert_eq!(colors.fill.name, "white");
        assert_eq!(colors.ink.unwrap().name, "blue");
        assert!(colors_of(&f, Rect::new(0, 0, 10, 10)).is_err());
    }

    #[test]
    fn shades_of_the_fill_are_not_its_ink() {
        // 223 and 224 fall into different colour groups but are one fill.
        let mut c = Canvas::new(100, 100, [223, 223, 223]);
        c.fill(0, 0, 100, 45, [224, 224, 224]);
        c.fill(10, 60, 20, 10, [30, 30, 30]);
        let colors = colors_of(&c.frame(), Rect::new(1000, 500, 100, 100)).unwrap();
        assert_eq!(colors.fill.name, "light grey");
        assert!(close(colors.fill.share, 0.98));
        let ink = colors.ink.unwrap();
        assert_eq!(ink.hex, "#1E1E1E");
        assert!(close(ink.share, 0.02));
    }

    #[test]
    fn the_smoothed_edges_of_text_are_not_its_ink() {
        // Black letters on light grey with coloured smoothing: the brown
        // and blue edge colours each cover more pixels than the black.
        let mut c = Canvas::new(100, 40, [240, 240, 240]);
        c.fill(10, 10, 20, 4, [134, 53, 0]);
        c.fill(40, 10, 20, 4, [60, 130, 220]);
        c.fill(70, 10, 12, 4, BLACK);
        let colors = colors_of(&c.frame(), Rect::new(1000, 500, 100, 40)).unwrap();
        assert_eq!(colors.fill.hex, "#F0F0F0");
        let ink = colors.ink.unwrap();
        assert_eq!((ink.hex.as_str(), ink.name.as_str()), ("#000000", "black"));
        assert!(close(ink.share, 0.012));
        // A large block of another colour is not taken for the edge of a
        // few dark letters: it is the ink.
        let mut c = Canvas::new(100, 100, WHITE);
        c.fill(0, 0, 100, 30, BLUE);
        c.fill(10, 60, 20, 5, BLACK);
        let colors = colors_of(&c.frame(), Rect::new(1000, 500, 100, 100)).unwrap();
        assert_eq!(colors.ink.unwrap().name, "blue");
    }

    #[test]
    fn a_plain_surface_is_one_flat_region() {
        let c = Canvas::new(160, 96, GREY);
        let regions = segment(&c.frame(), Rect::new(1000, 500, 160, 96)).unwrap();
        assert_eq!(regions.len(), 1);
        assert_eq!(regions[0].rect, Rect::new(1000, 500, 160, 96));
        assert_eq!(regions[0].kind, RegionKind::Flat);
        assert_eq!(regions[0].colors.fill.name, "light grey");
        assert_eq!(regions[0].colors.ink, None);
    }

    #[test]
    fn two_fills_are_two_flat_regions() {
        let mut c = Canvas::new(160, 96, GREY);
        c.fill(80, 0, 80, 96, BLUE);
        let regions = segment(&c.frame(), Rect::new(1000, 500, 160, 96)).unwrap();
        assert_eq!(regions.len(), 2);
        assert_eq!(
            (regions[0].rect, regions[0].kind),
            (Rect::new(1000, 500, 80, 96), RegionKind::Flat)
        );
        assert_eq!(
            (regions[1].rect, regions[1].kind),
            (Rect::new(1080, 500, 80, 96), RegionKind::Flat)
        );
        assert_eq!(regions[1].colors.fill.name, "blue");
    }

    #[test]
    fn a_boundary_inside_a_cell_belongs_to_neither_block() {
        // The fills meet at x = 83, in the middle of a cell.
        let mut c = Canvas::new(160, 96, GREY);
        c.fill(83, 0, 77, 96, BLUE);
        let regions = segment(&c.frame(), Rect::new(1000, 500, 160, 96)).unwrap();
        assert_eq!(regions.len(), 2);
        assert_eq!(regions[0].rect, Rect::new(1000, 500, 80, 96));
        assert_eq!(regions[1].rect, Rect::new(1088, 500, 72, 96));
        assert!(regions.iter().all(|r| r.kind == RegionKind::Flat));
    }

    #[test]
    fn lines_of_marks_on_a_background_are_a_text_region() {
        let mut c = Canvas::new(320, 160, WHITE);
        c.text(40, 40, 3, 16, BLACK);
        let regions = segment(&c.frame(), Rect::new(1000, 500, 320, 160)).unwrap();
        let text: Vec<&Region> = regions
            .iter()
            .filter(|r| r.kind == RegionKind::Text)
            .collect();
        assert!(!text.is_empty());
        // Every text region lies around the drawn lines, and together they cover them.
        let drawn = Rect::new(1040, 540, 16 * 12 - 2, 2 * 20 + 14);
        for t in &text {
            assert!(
                t.rect.x >= drawn.x - 8 && t.rect.y >= drawn.y - 8,
                "{:?}",
                t.rect
            );
            assert!(
                t.rect.x + t.rect.w <= drawn.x + drawn.w + 8
                    && t.rect.y + t.rect.h <= drawn.y + drawn.h + 8,
                "{:?}",
                t.rect
            );
            assert_eq!(t.colors.fill.name, "white");
            assert_eq!(t.colors.ink.as_ref().unwrap().name, "black");
        }
        let (x0, x1) = (
            text.iter().map(|t| t.rect.x).min().unwrap(),
            text.iter().map(|t| t.rect.x + t.rect.w).max().unwrap(),
        );
        let (y0, y1) = (
            text.iter().map(|t| t.rect.y).min().unwrap(),
            text.iter().map(|t| t.rect.y + t.rect.h).max().unwrap(),
        );
        assert!(
            x0 <= drawn.x && x1 >= drawn.x + drawn.w && y0 <= drawn.y && y1 >= drawn.y + drawn.h
        );
        assert!(regions.iter().all(|r| r.kind != RegionKind::Image));
        assert!(regions
            .iter()
            .any(|r| r.kind == RegionKind::Flat && r.rect == Rect::new(1000, 500, 320, 160)));
    }

    #[test]
    fn a_block_of_many_colours_is_an_image_region() {
        let mut c = Canvas::new(320, 160, WHITE);
        c.picture(64, 32, 96, 64);
        let regions = segment(&c.frame(), Rect::new(1000, 500, 320, 160)).unwrap();
        let images: Vec<&Region> = regions
            .iter()
            .filter(|r| r.kind == RegionKind::Image)
            .collect();
        assert_eq!(images.len(), 1);
        assert_eq!(images[0].rect, Rect::new(1064, 532, 96, 64));
        assert!(regions.iter().all(|r| r.kind != RegionKind::Text));
    }

    #[test]
    fn text_a_picture_and_a_fill_side_by_side() {
        let mut c = Canvas::new(480, 160, WHITE);
        c.text(16, 48, 2, 10, BLACK);
        c.picture(200, 32, 96, 96);
        c.fill(344, 32, 104, 96, BLUE);
        let regions = segment(&c.frame(), Rect::new(1000, 500, 480, 160)).unwrap();
        let kinds: Vec<RegionKind> = regions.iter().map(|r| r.kind).collect();
        assert!(kinds.contains(&RegionKind::Text) && kinds.contains(&RegionKind::Image));
        assert!(regions
            .iter()
            .any(|r| r.kind == RegionKind::Image && r.rect == Rect::new(1200, 532, 96, 96)));
        assert!(regions.iter().any(|r| r.kind == RegionKind::Flat
            && r.rect == Rect::new(1344, 532, 104, 96)
            && r.colors.fill.name == "blue"));
        // Reading order: top to bottom, then left to right.
        let order: Vec<(i32, i32)> = regions.iter().map(|r| (r.rect.y, r.rect.x)).collect();
        let mut sorted = order.clone();
        sorted.sort();
        assert_eq!(order, sorted);
    }

    #[test]
    fn the_same_picture_gives_the_same_regions() {
        let mut c = Canvas::new(480, 160, WHITE);
        c.text(16, 48, 2, 10, BLACK);
        c.picture(200, 32, 96, 96);
        let f = c.frame();
        let rect = Rect::new(1000, 500, 480, 160);
        assert_eq!(segment(&f, rect).unwrap(), segment(&f, rect).unwrap());
    }

    #[test]
    fn never_more_than_the_cap() {
        // A board of 16x16 squares in two colours: 30 x 20 = 600 blocks.
        let mut c = Canvas::new(480, 320, WHITE);
        for by in 0..20 {
            for bx in 0..30 {
                if (bx + by) % 2 == 0 {
                    c.fill(bx * 16, by * 16, 16, 16, BLUE);
                }
            }
        }
        let regions = segment(&c.frame(), Rect::new(1000, 500, 480, 320)).unwrap();
        assert_eq!(regions.len(), MAX_REGIONS);
        assert!(regions
            .iter()
            .all(|r| r.kind == RegionKind::Flat && r.rect.w == 16 && r.rect.h == 16));
    }

    #[test]
    fn a_part_of_the_frame_is_segmented_alone() {
        let mut c = Canvas::new(320, 160, WHITE);
        c.picture(0, 0, 96, 64);
        c.fill(160, 80, 160, 80, BLUE);
        let f = c.frame();
        let regions = segment(&f, Rect::new(1160, 580, 160, 80)).unwrap();
        assert_eq!(regions.len(), 1);
        assert_eq!(
            (regions[0].rect, regions[0].kind),
            (Rect::new(1160, 580, 160, 80), RegionKind::Flat)
        );
        assert!(segment(&f, Rect::new(0, 0, 10, 10)).is_err());
    }
}
