//! The rows that show of a list which manages its cells itself.
//!
//! The lists of GTK 3 are of that kind (`GtkTreeView`: the file list of its
//! file chooser, the list view and the side pane of Thunar). Such a list has
//! a cell object made for each cell that is asked for, and it can hold a
//! million rows, so its children are never asked for. It does tell which cell
//! is at a point. That is enough to find the block of rows and columns that
//! shows, with a number of questions that has nothing to do with how long the
//! list is.
//!
//! What GTK 3.24.41 told on 2026-12-24: a cell in the block has its place on
//! the screen and one that is scrolled out of sight has none. A row that is
//! partly under the column headers has a place that goes on below them, so
//! each row is only taken when its own middle belongs to it.

use deskhawk_core::{Rect, Result};

use crate::system::Handle;

/// The most lists of one window whose rows are read.
pub const MAX_LISTS: usize = 8;
/// The most rows of one list, and the most columns.
pub const MAX_ROWS: usize = 100;
pub const MAX_COLUMNS: usize = 20;
/// The most cells of one window, in all of its lists.
pub const MAX_CELLS: usize = 400;
/// Points that are asked about lie this far apart, in pixels, or further
/// where that would be more than [`MAX_POINTS`] of them: from 4096 pixels on,
/// where a list with few rows can be missed and then counts as not read.
const STEP: i32 = 16;
const MAX_POINTS: i32 = 256;
/// This many rows, and columns, before the first one that was hit and after
/// the last can show as well: those lower than the points are apart.
const BESIDE: i32 = 2;

/// A row and a column, counted from 0.
pub type At = (i32, i32);

/// The questions that are put to one list. An `Err` ends the reading: the
/// time is over or the app does not answer.
pub trait List {
    /// How many rows and columns it has. `None` when it does not tell.
    fn size(&mut self) -> Result<Option<At>>;
    /// Which cell is at each of these points of the screen.
    fn cells_at(&mut self, points: &[(i32, i32)]) -> Result<Vec<Option<At>>>;
    /// These cells, and where on the screen each of them is.
    fn cells(&mut self, which: &[At]) -> Result<Vec<Option<(Handle, Rect)>>>;
}

/// What is read of one list.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Block {
    /// The cells, row by row.
    pub cells: Vec<Handle>,
    /// It holds cells that are not among them: those that are out of sight,
    /// and those beyond a bound.
    pub more: bool,
}

/// The cells that show in `area`, the part of the list that is in its window,
/// and at most `most` of them. Whole rows are left out before a part of one
/// is. `None` when the list does not tell what shows.
pub fn showing(list: &mut dyn List, area: Rect, most: usize) -> Result<Option<Block>> {
    let Some((rows, columns)) = list.size()? else {
        return Ok(None);
    };
    if rows == 0 {
        return Ok(Some(Block::default()));
    }
    if rows < 0 || columns <= 0 || area.is_empty() {
        return Ok(None);
    }

    // Down the middle for the rows, then along one of them for the columns.
    let (x, _) = area.center();
    let down: Vec<(i32, i32)> = along(area.y, area.h).map(|y| (x, y)).collect();
    let hits = list.cells_at(&down)?;
    let Some(y) = (0..down.len()).find(|i| hits.get(*i).is_some_and(Option::is_some)) else {
        return Ok(None);
    };
    let across: Vec<(i32, i32)> = along(area.x, area.w).map(|x| (x, down[y].1)).collect();
    let beside = list.cells_at(&across)?;
    let rows_there = around(hits.iter().flatten().map(|at| at.0), rows);
    let columns_there = around(beside.iter().flatten().map(|at| at.1), columns);

    let columns_there: Vec<i32> = columns_there.take(MAX_COLUMNS.min(most)).collect();
    let whole_rows = most / columns_there.len().max(1);
    let rows_there = rows_there.take(MAX_ROWS.min(whole_rows));
    let which: Vec<At> = rows_there
        .flat_map(|row| columns_there.iter().map(move |column| (row, *column)))
        .collect();

    // What has no place, or its middle out of sight, is not on the screen.
    let told = list.cells(&which)?;
    let shows = |(at, cell): (&At, Option<(Handle, Rect)>)| {
        let (handle, rect) = cell?;
        let middle = rect.center();
        (!rect.is_empty() && area.contains(middle.0, middle.1)).then_some((*at, handle, middle))
    };
    let there: Vec<(At, Handle, (i32, i32))> = which.iter().zip(told).filter_map(shows).collect();

    // The first cell of each row speaks for it: a point that belongs to
    // another row, or to the headers, is not where this row is.
    let mut first: Vec<(i32, (i32, i32))> = there.iter().map(|c| (c.0 .0, c.2)).collect();
    first.dedup_by_key(|(row, _)| *row);
    let middles: Vec<(i32, i32)> = first.iter().map(|(_, middle)| *middle).collect();
    let own = list.cells_at(&middles)?;
    let sure: Vec<i32> = first
        .iter()
        .zip(own)
        .filter_map(|((row, _), hit)| hit.filter(|at| at.0 == *row).map(|at| at.0))
        .collect();
    let cells: Vec<Handle> = there
        .into_iter()
        .filter(|(at, _, _)| sure.contains(&at.0))
        .map(|(_, handle, _)| handle)
        .collect();
    if cells.is_empty() {
        return Ok(None);
    }
    let more = (cells.len() as i64) < rows as i64 * columns as i64;
    Ok(Some(Block { cells, more }))
}

/// Points from one end to the other, both ends among them.
fn along(from: i32, len: i32) -> impl Iterator<Item = i32> {
    let step = (len / MAX_POINTS).max(STEP);
    let between = (0..len).step_by(step as usize);
    between
        .chain([len - 1])
        .map(move |i| from.saturating_add(i))
}

/// All numbers from the smallest hit to the largest, and those [`BESIDE`].
fn around(hits: impl Iterator<Item = i32> + Clone, count: i32) -> std::ops::Range<i32> {
    let (Some(low), Some(high)) = (hits.clone().min(), hits.max()) else {
        return 0..0;
    };
    let low = low.saturating_sub(BESIDE).max(0);
    low..high.saturating_add(BESIDE + 1).min(count)
}

#[cfg(test)]
mod tests {
    use super::*;
    use deskhawk_core::Error;

    const ROW: i32 = 20;
    const COLUMN: i32 = 100;
    /// Where the list is on the screen, and how high its column headers are.
    const AREA: Rect = Rect {
        x: 50,
        y: 30,
        w: 300,
        h: 220,
    };

    /// A scripted list that is scrolled by some pixels.
    struct Fake {
        area: Rect,
        row: i32,
        rows: i32,
        columns: i32,
        headers: i32,
        down: i32,
        right: i32,
        /// Every question, by how many objects it was about.
        asked: Vec<usize>,
        /// The time is over after this many questions.
        ends: Option<usize>,
        /// The rows move by this many when the cells were told.
        moves: i32,
        /// It answers no point.
        silent: bool,
    }

    fn list(rows: i32, columns: i32) -> Fake {
        Fake {
            area: AREA,
            row: ROW,
            rows,
            columns,
            headers: 20,
            down: 0,
            right: 0,
            asked: Vec::new(),
            ends: None,
            moves: 0,
            silent: false,
        }
    }

    impl Fake {
        fn ask(&mut self, about: usize) -> Result<()> {
            self.asked.push(about);
            match self.ends {
                Some(ends) if self.asked.len() > ends => Err(Error::timeout("too late")),
                _ => Ok(()),
            }
        }

        fn rect(&self, (row, column): At) -> Rect {
            let (x, y) = (column * COLUMN - self.right, row * self.row - self.down);
            // The last column goes on to the edge.
            let last = column == self.columns - 1;
            let w = if last {
                COLUMN.max(self.area.w - x)
            } else {
                COLUMN
            };
            Rect::new(self.area.x + x, self.area.y + self.headers + y, w, self.row)
        }

        /// What a person sees of it, by row and column.
        fn seen(&self) -> Vec<At> {
            let all = (0..self.rows).flat_map(|r| (0..self.columns).map(move |c| (r, c)));
            let below = Rect::new(
                self.area.x,
                self.area.y + self.headers,
                self.area.w,
                self.area.h - self.headers,
            );
            all.filter(|at| {
                let middle = self.rect(*at).center();
                below.contains(middle.0, middle.1)
            })
            .collect()
        }
    }

    impl List for Fake {
        fn size(&mut self) -> Result<Option<At>> {
            self.ask(2)?;
            Ok(Some((self.rows, self.columns)))
        }

        fn cells_at(&mut self, points: &[(i32, i32)]) -> Result<Vec<Option<At>>> {
            self.ask(points.len())?;
            let at = |(x, y): &(i32, i32)| {
                let (x, y) = (x - self.area.x, y - self.area.y - self.headers);
                let column = ((x + self.right) / COLUMN).min(self.columns - 1);
                let cell = ((y + self.down) / self.row, column);
                (!self.silent && y >= 0 && cell.0 < self.rows).then_some(cell)
            };
            Ok(points.iter().map(at).collect())
        }

        fn cells(&mut self, which: &[At]) -> Result<Vec<Option<(Handle, Rect)>>> {
            self.ask(which.len())?;
            let cell = |at: &At| {
                let rect = self.rect(*at);
                let handle = Handle::new(":1.7", format!("/{}/{}", at.0, at.1));
                rect.meets(&self.area).then_some((handle, rect))
            };
            let told = which.iter().map(cell).collect();
            self.down += self.moves * self.row;
            Ok(told)
        }
    }

    fn at(cell: &Handle) -> At {
        let mut numbers = cell.path[1..].split('/').map(|n| n.parse().unwrap());
        (numbers.next().unwrap(), numbers.next().unwrap())
    }

    fn read(list: &mut Fake) -> Option<(Vec<At>, bool)> {
        let block = showing(list, AREA, MAX_CELLS).unwrap()?;
        Some((block.cells.iter().map(at).collect(), block.more))
    }

    #[test]
    fn a_short_list_is_read_whole_and_has_no_more() {
        let (cells, more) = read(&mut list(3, 3)).unwrap();
        assert_eq!(cells, list(3, 3).seen());
        assert_eq!((cells.len(), more), (9, false));
        // An empty one too: there is nothing that was not read.
        assert_eq!(read(&mut list(0, 3)), Some((Vec::new(), false)));
    }

    #[test]
    fn the_rows_and_columns_that_show_are_read_wherever_the_list_is_scrolled_to() {
        for down in [0, 1, 9, 10, 11, 19, 20, 4_321, 20 * 1000 - 200] {
            for right in [0, 49, 51, 250, 700] {
                for headers in [0, 20] {
                    let mut l = list(1000, 10);
                    (l.down, l.right, l.headers) = (down, right, headers);
                    let seen = l.seen();
                    let case = format!("{down} down, {right} right, headers {headers}");
                    assert_eq!(read(&mut l), Some((seen, true)), "{case}");
                }
            }
        }
    }

    #[test]
    fn low_rows_and_a_short_list_in_a_high_window_are_not_missed() {
        for (rows, row, high) in [(1, 20, 4000), (3, 17, 4000), (400, 8, 220), (9, 8, 1000)] {
            for down in [0, 3, 5, 8, 13] {
                let mut l = list(rows, 1);
                l.row = row;
                l.down = if rows > 100 { down } else { 0 };
                l.area.h = high;
                let (area, seen) = (l.area, l.seen());
                let block = showing(&mut l, area, MAX_CELLS).unwrap().unwrap();
                let cells: Vec<At> = block.cells.iter().map(at).collect();
                assert_eq!(cells, seen, "{rows} rows of {row}, {down} down");
            }
        }
    }

    #[test]
    fn how_much_is_asked_has_nothing_to_do_with_how_long_the_list_is() {
        let asked = |rows: i32| {
            let mut l = list(rows, 3);
            l.down = 100;
            assert!(read(&mut l).unwrap().1);
            l.asked
        };
        assert_eq!(asked(100), asked(100_000_000));
        assert!(asked(100).iter().sum::<usize>() < 100);
    }

    #[test]
    fn no_bound_is_passed_and_what_is_beyond_one_is_told() {
        // Everything of these lists is in the window, or 200 rows are.
        let high = Rect::new(AREA.x, AREA.y, 40 * COLUMN, 200 * ROW);
        let big = |rows: i32, columns: i32| Fake {
            area: high,
            ..list(rows, columns)
        };
        let block = |l: &mut Fake, most: usize| showing(l, high, most).unwrap().unwrap();
        let mut long = big(500, 1);
        let read = block(&mut long, MAX_CELLS);
        assert_eq!((read.cells.len(), read.more), (MAX_ROWS, true));
        let most = long.asked.iter().max().unwrap();
        assert!(*most <= MAX_POINTS as usize + 1, "{:?}", long.asked);

        let read = block(&mut big(2, 50), MAX_CELLS);
        assert_eq!((read.cells.len(), read.more), (2 * MAX_COLUMNS, true));

        // Whole rows only, as many as there are cells left for.
        let read = block(&mut big(500, 10), 35);
        assert_eq!((read.cells.len(), read.more), (30, true));
        assert_eq!(showing(&mut big(500, 10), high, 0), Ok(None));

        // As many as the bound is no more than the bound.
        let read = block(&mut big(MAX_ROWS as i32, 1), MAX_CELLS);
        assert_eq!((read.cells.len(), read.more), (MAX_ROWS, false));
    }

    #[test]
    fn a_row_whose_middle_is_under_the_headers_is_not_read() {
        let mut l = list(100, 1);
        l.down = 11;
        let (cells, _) = read(&mut l).unwrap();
        // Its place still goes on below them.
        assert!(l.rect((0, 0)).meets(&AREA));
        assert_eq!(cells[0], (1, 0));
        l.down = 9;
        assert_eq!(read(&mut l).unwrap().0[0], (0, 0));
    }

    #[test]
    fn rows_that_move_while_they_are_read_are_not_taken() {
        for moves in [1, -1, 7] {
            let mut l = list(100, 2);
            (l.down, l.moves) = (400, moves);
            assert_eq!(read(&mut l), None, "moved by {moves}");
        }
    }

    #[test]
    fn a_list_that_does_not_tell_what_shows_is_not_read() {
        let mut l = list(100, 2);
        l.silent = true;
        assert_eq!(read(&mut l), None);
        assert_eq!(read(&mut list(-1, 2)), None);
        assert_eq!(read(&mut list(5, 0)), None);
        let nowhere = showing(&mut list(5, 1), Rect::default(), MAX_CELLS);
        assert_eq!(nowhere, Ok(None));
        // The end of the time ends the reading at every question.
        for ends in 0..5 {
            let mut l = list(5, 1);
            l.ends = Some(ends);
            assert!(showing(&mut l, AREA, MAX_CELLS).is_err(), "{ends}");
        }
    }

    #[test]
    fn numbers_from_a_program_that_make_no_sense_do_no_harm() {
        struct Odd;
        impl List for Odd {
            fn size(&mut self) -> Result<Option<At>> {
                Ok(Some((i32::MAX, i32::MAX)))
            }
            fn cells_at(&mut self, points: &[(i32, i32)]) -> Result<Vec<Option<At>>> {
                let ends = [Some((i32::MIN, i32::MAX)), Some((i32::MAX, i32::MIN))];
                Ok(ends.into_iter().cycle().take(points.len()).collect())
            }
            fn cells(&mut self, which: &[At]) -> Result<Vec<Option<(Handle, Rect)>>> {
                assert!(which.len() <= MAX_CELLS);
                Ok(vec![None; which.len()])
            }
        }
        let far = Rect::new(i32::MAX - 5, i32::MIN, i32::MAX, i32::MAX);
        assert_eq!(showing(&mut Odd, far, MAX_CELLS), Ok(None));
        assert_eq!(showing(&mut Odd, AREA, MAX_CELLS), Ok(None));
    }
}
