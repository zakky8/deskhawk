//! Confirmed changes: split a frame into 32x32 tiles, hash each, and compare
//! with the hashes of the frame before.
//!
//! The system's dirty list is a hint only. [`ChangeDetector`] hashes the
//! hinted area first and sweeps the rest of the frame at least every 500 ms,
//! so a change the system did not report is still found.
//!
//! Nothing here touches the operating system.

use deskhawk_core::Result;

use crate::frame::{check_size, Area};

/// Side of a tile in pixels.
pub const TILE: u32 = 32;
/// Longest a change outside the hint may stay unnoticed, in milliseconds.
pub const SWEEP_EVERY_MS: u64 = 500;

/// One tile of the grid: column and row, counted from the top-left.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Tile {
    pub row: u32,
    pub col: u32,
}

/// The hash of one tile's pixels. Fast and not cryptographic: a rotate, an
/// exclusive-or and a multiply for every 8 bytes, then a final mix.
fn hash_tile(bgra: &[u8], stride: usize, x: usize, y: usize, w: usize, h: usize) -> u64 {
    const K: u64 = 0x517C_C1B7_2722_0A95;
    let mut hash = 0x9E37_79B9_7F4A_7C15u64 ^ (((w as u64) << 32) | h as u64);
    for row in y..y + h {
        let start = row * stride + x * 4;
        let line = &bgra[start..start + w * 4];
        let mut chunks = line.chunks_exact(8);
        for chunk in &mut chunks {
            let word = u64::from_le_bytes([
                chunk[0], chunk[1], chunk[2], chunk[3], chunk[4], chunk[5], chunk[6], chunk[7],
            ]);
            hash = (hash.rotate_left(5) ^ word).wrapping_mul(K);
        }
        // A tile at the right edge can be an odd number of pixels wide.
        let rest = chunks.remainder();
        if !rest.is_empty() {
            let mut last = [0u8; 8];
            last[..rest.len()].copy_from_slice(rest);
            hash = (hash.rotate_left(5) ^ u64::from_le_bytes(last)).wrapping_mul(K);
        }
    }
    mix(hash)
}

fn mix(mut hash: u64) -> u64 {
    hash ^= hash >> 32;
    hash = hash.wrapping_mul(0xD6E8_FEB8_6659_FD93);
    hash ^= hash >> 32;
    hash
}

/// The tile hashes of the latest frame.
#[derive(Clone, Debug, Default)]
pub struct TileGrid {
    width: u32,
    height: u32,
    cols: u32,
    rows: u32,
    hashes: Vec<u64>,
    /// The pass in which each tile was last hashed.
    stamps: Vec<u32>,
    pass: u32,
}

impl TileGrid {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn height(&self) -> u32 {
        self.height
    }

    /// Tiles in the grid.
    pub fn len(&self) -> usize {
        self.hashes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.hashes.is_empty()
    }

    fn tile_area(&self, col: u32, row: u32) -> (usize, usize, usize, usize) {
        let x = col * TILE;
        let y = row * TILE;
        (
            x as usize,
            y as usize,
            TILE.min(self.width - x) as usize,
            TILE.min(self.height - y) as usize,
        )
    }

    /// Start a new frame. Returns true when the frame's size differs from
    /// the grid's, in which case every stored hash is dropped.
    fn begin(&mut self, width: u32, height: u32) -> bool {
        self.pass = self.pass.wrapping_add(1);
        if self.pass == 0 {
            self.stamps.iter_mut().for_each(|s| *s = 0);
            self.pass = 1;
        }
        if width == self.width && height == self.height {
            return false;
        }
        self.width = width;
        self.height = height;
        self.cols = width.div_ceil(TILE);
        self.rows = height.div_ceil(TILE);
        let count = self.cols as usize * self.rows as usize;
        self.hashes = vec![0; count];
        self.stamps = vec![0; count];
        true
    }

    /// Hash one tile unless this pass already did. True when its hash changed.
    fn visit(&mut self, bgra: &[u8], col: u32, row: u32) -> Option<bool> {
        let index = row as usize * self.cols as usize + col as usize;
        if self.stamps[index] == self.pass {
            return None;
        }
        self.stamps[index] = self.pass;
        let (x, y, w, h) = self.tile_area(col, row);
        let hash = hash_tile(bgra, self.width as usize * 4, x, y, w, h);
        let changed = self.hashes[index] != hash;
        self.hashes[index] = hash;
        Some(changed)
    }

    /// Hash the tiles that touch `areas`. Returns (hashed, changed).
    fn hash_areas(&mut self, bgra: &[u8], areas: &[Area], changed: &mut Vec<Tile>) -> usize {
        let mut hashed = 0;
        for area in areas {
            let area = area.intersection(&Area::new(0, 0, self.width, self.height));
            if area.is_empty() {
                continue;
            }
            for row in area.y / TILE..=(area.bottom() - 1) / TILE {
                for col in area.x / TILE..=(area.right() - 1) / TILE {
                    if let Some(differs) = self.visit(bgra, col, row) {
                        hashed += 1;
                        if differs {
                            changed.push(Tile { row, col });
                        }
                    }
                }
            }
        }
        hashed
    }

    /// Hash every tile this pass has not hashed yet.
    fn hash_rest(&mut self, bgra: &[u8], changed: &mut Vec<Tile>) -> usize {
        let mut hashed = 0;
        for row in 0..self.rows {
            for col in 0..self.cols {
                if let Some(differs) = self.visit(bgra, col, row) {
                    hashed += 1;
                    if differs {
                        changed.push(Tile { row, col });
                    }
                }
            }
        }
        hashed
    }

    /// Hash the whole frame and return the tiles that differ from the frame
    /// before, top row first. On the first frame, and after a change of
    /// size, that is every tile.
    pub fn update(&mut self, bgra: &[u8], width: u32, height: u32) -> Result<Vec<Tile>> {
        check_size(width, height, bgra.len())?;
        self.begin(width, height);
        let mut changed = Vec::new();
        self.hash_rest(bgra, &mut changed);
        Ok(changed)
    }

    /// A key for the pixels under `area`, built from the stored hashes of the
    /// tiles that touch it. `None` when the area is empty or outside the grid.
    pub fn key(&self, area: Area) -> Option<u64> {
        let area = area.intersection(&Area::new(0, 0, self.width, self.height));
        if area.is_empty() {
            return None;
        }
        let mut key = key_seed(area);
        for row in area.y / TILE..=(area.bottom() - 1) / TILE {
            for col in area.x / TILE..=(area.right() - 1) / TILE {
                key = key_step(
                    key,
                    self.hashes[row as usize * self.cols as usize + col as usize],
                );
            }
        }
        Some(mix(key))
    }
}

fn key_seed(area: Area) -> u64 {
    mix((((area.x as u64) << 32) | area.y as u64) ^ 0xA076_1D64_78BD_642F)
        .wrapping_add(((area.w as u64) << 32) | area.h as u64)
}

fn key_step(key: u64, hash: u64) -> u64 {
    (key.rotate_left(23) ^ hash).wrapping_mul(0x9FB2_1C65_1E98_DF25)
}

/// The same key as [`TileGrid::key`], read straight from a picture. For
/// callers that keep no grid.
pub fn key_of(bgra: &[u8], width: u32, height: u32, area: Area) -> Result<Option<u64>> {
    check_size(width, height, bgra.len())?;
    let area = area.intersection(&Area::new(0, 0, width, height));
    if area.is_empty() {
        return Ok(None);
    }
    let mut key = key_seed(area);
    for row in area.y / TILE..=(area.bottom() - 1) / TILE {
        for col in area.x / TILE..=(area.right() - 1) / TILE {
            let (x, y) = (col * TILE, row * TILE);
            let hash = hash_tile(
                bgra,
                width as usize * 4,
                x as usize,
                y as usize,
                TILE.min(width - x) as usize,
                TILE.min(height - y) as usize,
            );
            key = key_step(key, hash);
        }
    }
    Ok(Some(mix(key)))
}

/// Merge tiles into rectangles: runs of neighbours in a row, and runs that
/// sit exactly under each other joined into one. The result is cut to the
/// picture and ordered top to bottom, left to right.
pub fn merge(tiles: &[Tile], width: u32, height: u32) -> Vec<Area> {
    let mut sorted: Vec<Tile> = tiles
        .iter()
        .copied()
        .filter(|t| t.col * TILE < width && t.row * TILE < height)
        .collect();
    sorted.sort_unstable();
    sorted.dedup();

    // (row, first column, last column, rows)
    let mut runs: Vec<(u32, u32, u32, u32)> = Vec::new();
    let mut i = 0;
    while i < sorted.len() {
        let Tile { row, col } = sorted[i];
        let mut last = col;
        while i + 1 < sorted.len() && sorted[i + 1].row == row && sorted[i + 1].col == last + 1 {
            last += 1;
            i += 1;
        }
        i += 1;
        // A run with the same columns that ends on the row above grows by one row.
        match runs
            .iter_mut()
            .rev()
            .find(|r| r.0 + r.3 == row && r.1 == col && r.2 == last)
        {
            Some(above) => above.3 += 1,
            None => runs.push((row, col, last, 1)),
        }
    }
    runs.sort_unstable();
    runs.into_iter()
        .map(|(row, first, last, rows)| {
            let x = first * TILE;
            let y = row * TILE;
            Area::new(
                x,
                y,
                ((last + 1) * TILE).min(width) - x,
                ((row + rows) * TILE).min(height) - y,
            )
        })
        .collect()
}

/// What one frame changed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Detection {
    /// The changed tiles merged into rectangles.
    pub changed: Vec<Area>,
    /// Tiles hashed for this answer.
    pub tiles_hashed: usize,
    /// True when every tile of the frame was hashed.
    pub swept: bool,
    /// Changed tiles the hint did not cover, found by a sweep.
    pub missed_by_hint: usize,
}

/// Finds what changed between frames, with the system's dirty list as a hint.
#[derive(Clone, Debug)]
pub struct ChangeDetector {
    grid: TileGrid,
    sweep_every_ms: u64,
    last_sweep_ms: Option<u64>,
    /// True while the latest frame has tiles that were not hashed.
    unswept: bool,
}

impl Default for ChangeDetector {
    fn default() -> Self {
        Self::new()
    }
}

impl ChangeDetector {
    pub fn new() -> Self {
        Self::with_sweep_ms(SWEEP_EVERY_MS)
    }

    /// A detector that sweeps the whole frame at least every `ms` milliseconds.
    pub fn with_sweep_ms(ms: u64) -> Self {
        Self {
            grid: TileGrid::new(),
            sweep_every_ms: ms,
            last_sweep_ms: None,
            unswept: false,
        }
    }

    /// The tile hashes of the latest frame.
    pub fn grid(&self) -> &TileGrid {
        &self.grid
    }

    fn sweep_is_due(&self, now_ms: u64) -> bool {
        match self.last_sweep_ms {
            Some(last) => now_ms.saturating_sub(last) >= self.sweep_every_ms,
            None => true,
        }
    }

    /// Take the next frame. `hint` is the system's dirty list as areas of
    /// this frame, or `None` when the system offered none. The hinted tiles
    /// are hashed first; the rest are hashed too when the last sweep is
    /// `sweep_every_ms` old, on the first frame and when the size changed.
    /// `now_ms` is any clock that only grows.
    pub fn feed(
        &mut self,
        bgra: &[u8],
        width: u32,
        height: u32,
        hint: Option<&[Area]>,
        now_ms: u64,
    ) -> Result<Detection> {
        check_size(width, height, bgra.len())?;
        let resized = self.grid.begin(width, height);
        let mut tiles = Vec::new();
        let mut detection = Detection::default();
        if let (Some(areas), false) = (hint, resized) {
            detection.tiles_hashed = self.grid.hash_areas(bgra, areas, &mut tiles);
            if !self.sweep_is_due(now_ms) {
                self.unswept = true;
                detection.changed = merge(&tiles, width, height);
                return Ok(detection);
            }
        }
        let hinted = tiles.len();
        detection.tiles_hashed += self.grid.hash_rest(bgra, &mut tiles);
        detection.missed_by_hint = if hint.is_some() && !resized {
            tiles.len() - hinted
        } else {
            0
        };
        detection.swept = true;
        detection.changed = if resized {
            vec![Area::new(0, 0, width, height)]
        } else {
            merge(&tiles, width, height)
        };
        self.last_sweep_ms = Some(now_ms);
        self.unswept = false;
        Ok(detection)
    }

    /// Milliseconds until the latest frame must be swept, or `None` when
    /// every tile of it has been hashed and there is nothing to do.
    pub fn sweep_due_in(&self, now_ms: u64) -> Option<u64> {
        if !self.unswept {
            return None;
        }
        let last = self.last_sweep_ms.unwrap_or(0);
        Some((last + self.sweep_every_ms).saturating_sub(now_ms))
    }

    /// Hash the tiles of the latest frame that [`ChangeDetector::feed`] left
    /// out. `bgra` must be the frame given to the last `feed`.
    pub fn sweep(
        &mut self,
        bgra: &[u8],
        width: u32,
        height: u32,
        now_ms: u64,
    ) -> Result<Detection> {
        check_size(width, height, bgra.len())?;
        if width != self.grid.width || height != self.grid.height {
            return self.feed(bgra, width, height, None, now_ms);
        }
        let mut tiles = Vec::new();
        let hashed = self.grid.hash_rest(bgra, &mut tiles);
        self.last_sweep_ms = Some(now_ms);
        self.unswept = false;
        Ok(Detection {
            changed: merge(&tiles, width, height),
            tiles_hashed: hashed,
            swept: true,
            missed_by_hint: tiles.len(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A picture of one colour.
    fn flat(width: u32, height: u32, bgr: [u8; 3]) -> Vec<u8> {
        let mut out = Vec::with_capacity((width * height * 4) as usize);
        for _ in 0..width * height {
            out.extend_from_slice(&[bgr[0], bgr[1], bgr[2], 255]);
        }
        out
    }

    fn fill(bgra: &mut [u8], width: u32, area: Area, bgr: [u8; 3]) {
        for y in area.y..area.bottom() {
            for x in area.x..area.right() {
                let at = ((y * width + x) * 4) as usize;
                bgra[at..at + 3].copy_from_slice(&bgr);
            }
        }
    }

    const GREY: [u8; 3] = [200, 200, 200];
    const RED: [u8; 3] = [0, 0, 220];

    #[test]
    fn the_first_frame_is_all_new_and_the_same_frame_again_is_no_change() {
        let (w, h) = (200, 100);
        let a = flat(w, h, GREY);
        let mut grid = TileGrid::new();
        assert_eq!(grid.update(&a, w, h).unwrap().len(), 7 * 4);
        assert_eq!(grid.len(), 28);
        assert!(grid.update(&a, w, h).unwrap().is_empty());
        assert!(grid.update(&a.clone(), w, h).unwrap().is_empty());
    }

    #[test]
    fn one_pixel_changes_one_tile() {
        let (w, h) = (200, 100);
        let mut a = flat(w, h, GREY);
        let mut grid = TileGrid::new();
        grid.update(&a, w, h).unwrap();
        fill(&mut a, w, Area::new(70, 40, 1, 1), RED);
        let changed = grid.update(&a, w, h).unwrap();
        assert_eq!(changed, vec![Tile { row: 1, col: 2 }]);
        assert_eq!(merge(&changed, w, h), vec![Area::new(64, 32, 32, 32)]);
    }

    #[test]
    fn the_last_tiles_of_a_row_and_a_column_are_cut_to_the_picture() {
        // 200 = 6 * 32 + 8 and 100 = 3 * 32 + 4: the edge tiles are partial.
        let (w, h) = (200, 100);
        let mut a = flat(w, h, GREY);
        let mut grid = TileGrid::new();
        grid.update(&a, w, h).unwrap();
        fill(&mut a, w, Area::new(199, 99, 1, 1), RED);
        let changed = grid.update(&a, w, h).unwrap();
        assert_eq!(changed, vec![Tile { row: 3, col: 6 }]);
        assert_eq!(merge(&changed, w, h), vec![Area::new(192, 96, 8, 4)]);
    }

    #[test]
    fn an_odd_width_is_hashed_to_its_last_pixel() {
        let (w, h) = (33, 5);
        let mut a = flat(w, h, GREY);
        let mut grid = TileGrid::new();
        grid.update(&a, w, h).unwrap();
        fill(&mut a, w, Area::new(32, 4, 1, 1), RED);
        assert_eq!(
            grid.update(&a, w, h).unwrap(),
            vec![Tile { row: 0, col: 1 }]
        );
    }

    #[test]
    fn a_moved_block_changes_where_it_was_and_where_it_is() {
        let (w, h) = (320, 160);
        let mut a = flat(w, h, GREY);
        fill(&mut a, w, Area::new(32, 32, 64, 32), RED);
        let mut grid = TileGrid::new();
        grid.update(&a, w, h).unwrap();
        // Move the block four tiles to the right and one down.
        fill(&mut a, w, Area::new(32, 32, 64, 32), GREY);
        fill(&mut a, w, Area::new(160, 64, 64, 32), RED);
        let changed = grid.update(&a, w, h).unwrap();
        assert_eq!(
            merge(&changed, w, h),
            vec![Area::new(32, 32, 64, 32), Area::new(160, 64, 64, 32)]
        );
    }

    #[test]
    fn runs_under_each_other_merge_and_others_do_not() {
        let t = |row, col| Tile { row, col };
        // A 2x2 block, and an L shape that cannot be one rectangle.
        let tiles = [
            t(0, 0),
            t(0, 1),
            t(1, 0),
            t(1, 1),
            t(3, 4),
            t(4, 4),
            t(4, 5),
        ];
        assert_eq!(
            merge(&tiles, 1000, 1000),
            vec![
                Area::new(0, 0, 64, 64),
                Area::new(128, 96, 32, 32),
                Area::new(128, 128, 64, 32)
            ]
        );
        assert!(merge(&[], 100, 100).is_empty());
        // Tiles outside the picture are dropped; repeats count once.
        assert_eq!(
            merge(&[t(0, 0), t(0, 0), t(9, 9)], 40, 40),
            vec![Area::new(0, 0, 32, 32)]
        );
    }

    #[test]
    fn a_change_of_size_reports_the_whole_frame() {
        let mut detector = ChangeDetector::new();
        let a = flat(100, 100, GREY);
        let first = detector.feed(&a, 100, 100, None, 0).unwrap();
        assert_eq!(first.changed, vec![Area::new(0, 0, 100, 100)]);
        assert!(first.swept);
        let b = flat(120, 90, GREY);
        let hint = [Area::new(0, 0, 10, 10)];
        let second = detector.feed(&b, 120, 90, Some(&hint), 10).unwrap();
        assert_eq!(second.changed, vec![Area::new(0, 0, 120, 90)]);
        assert_eq!(second.missed_by_hint, 0);
    }

    #[test]
    fn the_hinted_area_is_hashed_first_and_alone() {
        let (w, h) = (320, 160);
        let mut a = flat(w, h, GREY);
        let mut detector = ChangeDetector::new();
        detector.feed(&a, w, h, None, 0).unwrap();
        fill(&mut a, w, Area::new(40, 40, 8, 8), RED);
        let hint = [Area::new(36, 36, 20, 20)];
        let found = detector.feed(&a, w, h, Some(&hint), 100).unwrap();
        assert_eq!(found.changed, vec![Area::new(32, 32, 32, 32)]);
        assert_eq!(found.tiles_hashed, 1);
        assert!(!found.swept);
        assert_eq!(detector.sweep_due_in(100), Some(400));
    }

    #[test]
    fn a_change_the_hint_missed_is_found_by_the_sweep() {
        let (w, h) = (320, 160);
        let mut a = flat(w, h, GREY);
        let mut detector = ChangeDetector::new();
        detector.feed(&a, w, h, None, 0).unwrap();
        assert_eq!(detector.sweep_due_in(1), None);

        // The system reports the top-left corner; the picture also changed
        // at the bottom right.
        fill(&mut a, w, Area::new(4, 4, 4, 4), RED);
        fill(&mut a, w, Area::new(300, 140, 4, 4), RED);
        let hint = [Area::new(0, 0, 16, 16)];
        let found = detector.feed(&a, w, h, Some(&hint), 100).unwrap();
        assert_eq!(found.changed, vec![Area::new(0, 0, 32, 32)]);
        assert_eq!(found.missed_by_hint, 0);

        // Nothing new arrives. The sweep is due 500 ms after the last one.
        assert_eq!(detector.sweep_due_in(499), Some(1));
        assert_eq!(detector.sweep_due_in(500), Some(0));
        let swept = detector.sweep(&a, w, h, 500).unwrap();
        assert_eq!(swept.changed, vec![Area::new(288, 128, 32, 32)]);
        assert_eq!(swept.missed_by_hint, 1);
        assert_eq!(swept.tiles_hashed, 10 * 5 - 1);
        assert_eq!(detector.sweep_due_in(501), None);
    }

    #[test]
    fn a_frame_that_arrives_when_the_sweep_is_due_is_swept_at_once() {
        let (w, h) = (320, 160);
        let mut a = flat(w, h, GREY);
        let mut detector = ChangeDetector::new();
        detector.feed(&a, w, h, None, 0).unwrap();
        fill(&mut a, w, Area::new(300, 140, 4, 4), RED);
        let hint = [Area::new(0, 0, 16, 16)];
        let found = detector.feed(&a, w, h, Some(&hint), 700).unwrap();
        assert!(found.swept);
        assert_eq!(found.changed, vec![Area::new(288, 128, 32, 32)]);
        assert_eq!(found.missed_by_hint, 1);
        assert_eq!(detector.sweep_due_in(700), None);
    }

    #[test]
    fn an_empty_hint_hashes_nothing_until_the_sweep() {
        let (w, h) = (64, 64);
        let a = flat(w, h, GREY);
        let mut detector = ChangeDetector::new();
        detector.feed(&a, w, h, None, 0).unwrap();
        let found = detector.feed(&a, w, h, Some(&[]), 10).unwrap();
        assert_eq!(found, Detection::default());
        let swept = detector.sweep(&a, w, h, 510).unwrap();
        assert!(swept.changed.is_empty());
        assert_eq!(swept.tiles_hashed, 4);
    }

    #[test]
    fn keys_follow_the_pixels_under_an_area() {
        let (w, h) = (200, 100);
        let mut a = flat(w, h, GREY);
        let mut grid = TileGrid::new();
        grid.update(&a, w, h).unwrap();
        let area = Area::new(40, 40, 50, 20);
        let before = grid.key(area).unwrap();
        assert_eq!(key_of(&a, w, h, area).unwrap(), Some(before));
        // A change in a tile the area does not touch leaves the key alone.
        fill(&mut a, w, Area::new(180, 10, 2, 2), RED);
        grid.update(&a, w, h).unwrap();
        assert_eq!(grid.key(area), Some(before));
        // A change under the area gives a new key.
        fill(&mut a, w, Area::new(45, 45, 2, 2), RED);
        grid.update(&a, w, h).unwrap();
        let after = grid.key(area).unwrap();
        assert_ne!(after, before);
        assert_eq!(key_of(&a, w, h, area).unwrap(), Some(after));
        // The key also names the area itself.
        assert_ne!(grid.key(Area::new(40, 40, 50, 21)), Some(after));
        assert_eq!(grid.key(Area::new(500, 500, 5, 5)), None);
    }

    #[test]
    fn a_picture_of_the_wrong_size_is_an_error() {
        let mut grid = TileGrid::new();
        assert!(grid.update(&[0u8; 10], 4, 4).is_err());
        let mut detector = ChangeDetector::new();
        assert!(detector.feed(&[0u8; 10], 4, 4, None, 0).is_err());
        assert!(key_of(&[0u8; 10], 4, 4, Area::new(0, 0, 1, 1)).is_err());
    }
}
