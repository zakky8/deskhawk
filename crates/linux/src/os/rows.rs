//! Asks a program made with GTK 3 which rows of its lists show: the
//! questions of [`crate::rows`] over the accessibility bus.
//!
//! Sources: the D-Bus interface descriptions of AT-SPI 2.52, `Table.xml`
//! (`NRows`, `NColumns`, `NSelectedRows`, `GetAccessibleAt`), `TableCell.xml` (`Position`,
//! `Table`) and `Component.xml` (`GetAccessibleAtPoint`, `GetExtents`).

use std::time::{Duration, Instant};

use deskhawk_core::{Error, Rect, Result};

use super::bus::{self, A11y, Args, Call, ObjectRef, Speed};
use super::{reader, LinuxSystem, LIST_DEADLINE};
use crate::engine::lock;
use crate::roles::{self, ROLE_TABLE_CELL, STATE_MANAGES_DESCENDANTS, STATE_SELECTED};
use crate::rows::{self, At, Block, List};
use crate::session::intersect;
use crate::system::Handle;
use crate::tree::NULL_PATH;

/// The longest that the lists of one window are asked for. What is not known
/// by then counts as not read, and the rest of the window is read as ever.
const ROWS_TIME: Duration = Duration::from_millis(500);

struct Asked<'a> {
    a11y: &'a A11y,
    list: &'a Handle,
    /// The coordinate type of every place, as for the rest of the window.
    coord: u32,
    end: Instant,
}

impl Asked<'_> {
    fn batch(&self, calls: &[Call<'_>]) -> Result<Vec<Option<zbus::Message>>> {
        let replies = self.a11y.batch(Speed::Slow, calls, self.end)?;
        if self.a11y.penalised(&self.list.bus) {
            return Err(self.a11y.busy());
        }
        Ok(replies)
    }
}

/// The object an answer names, if it names one.
fn told(reply: &Option<zbus::Message>) -> Option<Handle> {
    let object = bus::handle_of(&bus::body::<ObjectRef>(reply)?);
    (object.path != NULL_PATH && !object.path.is_empty()).then_some(object)
}

impl List for Asked<'_> {
    fn size(&mut self) -> Result<Option<At>> {
        let counts = ["NRows", "NColumns"].map(|n| Call::get(self.list, bus::TABLE, n));
        let replies = self.batch(&counts)?;
        let mut counts = replies.iter().map(bus::property::<i32>);
        let (rows, columns) = (counts.next().flatten(), counts.next().flatten());
        Ok(rows.zip(columns))
    }

    fn cells_at(&mut self, points: &[(i32, i32)]) -> Result<Vec<Option<At>>> {
        let at = |(x, y): &(i32, i32)| {
            let point = Args::Point(*x, *y, self.coord);
            Call::method(self.list, bus::COMPONENT, "GetAccessibleAtPoint", point)
        };
        let calls: Vec<Call<'_>> = points.iter().map(at).collect();
        let hits: Vec<Option<Handle>> = self.batch(&calls)?.iter().map(told).collect();
        // Points beside each other are often in one cell, which is asked once.
        let mut found: Vec<&Handle> = hits.iter().flatten().collect();
        found.dedup();
        let position = |cell: &&'_ Handle| (*cell).clone();
        let found: Vec<Handle> = found.iter().map(position).collect();
        let calls: Vec<Call<'_>> = found
            .iter()
            .map(|cell| Call::get(cell, bus::TABLE_CELL, "Position"))
            .collect();
        let places: Vec<Option<At>> = self.batch(&calls)?.iter().map(bus::property).collect();
        let place = |hit: &Handle| places[found.iter().position(|cell| cell == hit)?];
        Ok(hits.iter().map(|hit| place(hit.as_ref()?)).collect())
    }

    fn cells(&mut self, which: &[At]) -> Result<Vec<Option<(Handle, Rect)>>> {
        let cell = |(row, column): &At| {
            let at = Args::Pair(*row, *column);
            Call::method(self.list, bus::TABLE, "GetAccessibleAt", at)
        };
        let calls: Vec<Call<'_>> = which.iter().map(cell).collect();
        let cells: Vec<Option<Handle>> = self.batch(&calls)?.iter().map(told).collect();
        let calls: Vec<Call<'_>> = cells
            .iter()
            .flatten()
            .map(|cell| Call::method(cell, bus::COMPONENT, "GetExtents", Args::U32(self.coord)))
            .collect();
        let replies = self.batch(&calls)?;
        let mut rects = replies.iter().map(reader::rect_of);
        let cells = cells.iter().map(|cell| {
            let cell = cell.as_ref()?;
            Some((cell.clone(), rects.next().flatten()?))
        });
        Ok(cells.collect())
    }
}

/// The cells that show of these lists of one window, whose frame object is
/// `frame`. A window can hold a part of another program, and a list of that
/// is not asked. Fails only when the app stopped answering.
pub(super) fn of_lists(
    a11y: &A11y,
    frame: &Handle,
    lists: &[Handle],
    coord: u32,
    end: Instant,
) -> Result<Vec<Option<Block>>> {
    let end = end.min(Instant::now() + ROWS_TIME);
    let mut out: Vec<Option<Block>> = vec![None; lists.len()];
    let own = lists.iter().zip(&mut out);
    let own = own.filter(|(list, _)| list.bus == frame.bus);
    let (lists, blocks): (Vec<&Handle>, Vec<_>) = own.take(rows::MAX_LISTS).unzip();
    let place = |object| Call::method(object, bus::COMPONENT, "GetExtents", Args::U32(coord));
    let objects = [frame].into_iter().chain(lists.iter().copied());
    let calls: Vec<Call<'_>> = objects.map(place).collect();
    let places = a11y.batch(Speed::Slow, &calls, end)?;
    let places: Vec<Rect> = places
        .iter()
        .map(|reply| reader::rect_of(reply).unwrap_or_default())
        .collect();
    let mut left = rows::MAX_CELLS;
    for ((list, place), block) in lists.into_iter().zip(&places[1..]).zip(blocks) {
        let mut asked = Asked {
            a11y,
            list,
            coord,
            end,
        };
        match rows::showing(&mut asked, intersect(*place, places[0]), left) {
            Ok(found) => *block = found,
            Err(e) if a11y.penalised(&frame.bus) => return Err(e),
            // The time for the rows is over, not that for the window.
            Err(_) => break,
        }
        left = left.saturating_sub(block.as_ref().map_or(0, |block| block.cells.len()));
    }
    Ok(out)
}

impl LinuxSystem {
    /// The list a cell belongs to, and its row and column there. `None` for
    /// anything that is no cell of a list that manages its cells itself.
    fn list_of(&self, object: &Handle, end: Instant) -> Result<Option<(Handle, At)>> {
        let call = Call::method(object, bus::ACCESSIBLE, "GetRole", Args::None);
        let role = self.a11y.call(Speed::Fast, &call)?;
        if bus::body::<u32>(&Some(role)) != Some(ROLE_TABLE_CELL) {
            return Ok(None);
        }
        let of_cell = ["Position", "Table"].map(|n| Call::get(object, bus::TABLE_CELL, n));
        let replies = self.a11y.batch(Speed::Fast, &of_cell, end)?;
        let position = replies.first().and_then(bus::property::<At>);
        let list = replies.get(1).and_then(bus::property::<ObjectRef>);
        let (Some(position), Some(list)) = (position, list) else {
            return Ok(None);
        };
        let list = bus::handle_of(&list);
        let manages = self.states(&list)? & STATE_MANAGES_DESCENDANTS != 0;
        Ok(manages.then_some((list, position)))
    }

    /// Is this a row that its program acts on when it is activated? A list of
    /// GTK 3 activates the row it is asked to, and many a program then takes
    /// the rows that are selected instead: the file chooser of GTK 3 opened
    /// the file selected before (seen on 2026-12-24, GTK 3.24.41). So only
    /// the one selected row is activated. Anything that is no cell of such a
    /// list passes.
    pub(super) fn is_what_opens(&self, object: &Handle) -> Result<()> {
        if !self.is_gtk3(&object.bus)? {
            return Ok(());
        }
        let Some((list, _)) = self.list_of(object, Instant::now() + LIST_DEADLINE)? else {
            return Ok(());
        };
        let count = Call::get(&list, bus::TABLE, "NSelectedRows");
        let count = self.a11y.call(Speed::Fast, &count)?;
        let one = bus::property::<i32>(&Some(count)) == Some(1);
        if one && self.states(object)? & STATE_SELECTED != 0 {
            return Ok(());
        }
        Err(Error::refused(
            "the app can act on the rows that are selected, and this one is not, or not alone; click it first",
        ))
    }

    /// Would a click at this point go to this object, as far as a list of
    /// GTK 3 is concerned? Its rows move under their places when it is
    /// scrolled or sorted, and its column headers lie over the first ones. So
    /// the list says once more which cell is there. Anything that is no cell
    /// of such a list passes.
    pub(super) fn is_cell_at(
        &self,
        window: u64,
        object: &Handle,
        (x, y): (i32, i32),
    ) -> Result<()> {
        let end = Instant::now() + LIST_DEADLINE;
        let Some((list, position)) = self.list_of(object, end)? else {
            return Ok(());
        };
        let shift = lock(&self.meta).get(&window).map_or((0, 0), |m| m.shift);
        let point = (x.saturating_sub(shift.0), y.saturating_sub(shift.1));
        let mut asked = Asked {
            a11y: &self.a11y,
            list: &list,
            coord: self.coord(),
            end,
        };
        if asked.cells_at(&[point])? == [Some(position)] {
            return Ok(());
        }
        Err(Error::refused(
            "its list shows something else at that place now",
        ))
    }

    pub(super) fn is_gtk3(&self, bus: &str) -> Result<bool> {
        let (name, version) = self.toolkit(bus)?;
        Ok(roles::made_with_gtk3(&name, &version))
    }
}
