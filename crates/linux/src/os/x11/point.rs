//! The X windows at a point of the screen, and whether the pointer got there.
//!
//! Sources, read 2026-12-23: the manual pages of `XTranslateCoordinates`,
//! `XGrabPointer` and `XQueryPointer`, the X Resource Extension 1.2
//! (`XResQueryClientIds`), and the request signatures of `x11rb` 0.14.

use deskhawk_core::{Error, Rect, Result};
use x11rb::connection::Connection;
use x11rb::protocol::res::{ClientIdMask, ClientIdSpec, ConnectionExt as _};
use x11rb::protocol::xproto::ConnectionExt as _;

use super::{x_error, X};
use crate::plan::Ev;
use crate::under::Layer;
use crate::winlog::XWin;

/// Most windows within each other that are looked at.
const DEEPEST: usize = 32;

/// Where the pointer has to be for the `n`th event of a plan: where it was
/// moved to last, when a button goes down there.
fn aim(events: &[Ev], n: usize) -> Option<(i16, i16)> {
    let (before, now) = events.split_at_checked(n)?;
    let presses = matches!(now.first(), Some(Ev::Button { down: true, .. }));
    let moves = before.iter().rev().filter(|_| presses);
    moves.into_iter().find_map(|ev| match *ev {
        Ev::Move { x, y } => Some((x, y)),
        _ => None,
    })
}

impl X {
    /// Asked before the `n`th event of a plan: a button goes down only where
    /// the plan put the pointer. A program can hold the pointer inside its
    /// own window, and the click would go there. One that leaves it free and
    /// takes the clicks all the same cannot be told.
    pub(super) fn is_there(&self, events: &[Ev], n: usize) -> Result<()> {
        let Some(point) = aim(events, n) else {
            return Ok(());
        };
        let asked = self.conn.query_pointer(self.root).map_err(x_error)?;
        let is = asked.reply().map_err(x_error)?;
        if (is.root_x, is.root_y) == point {
            return Ok(());
        }
        // The caller adds what had gone out by then.
        Err(Error::refused(
            "the pointer is not at that point: another program may be holding it",
        ))
    }

    /// The windows that hold this point, each one inside of the one before.
    /// Of two that overlap the server names the upper one, and none that
    /// lets clicks through there.
    pub fn layers(&self, x: i32, y: i32) -> Result<Vec<Layer>> {
        let (Ok(x), Ok(y)) = (i16::try_from(x), i16::try_from(y)) else {
            return Ok(Vec::new());
        };
        let mut there = Vec::new();
        let mut inside = self.root;
        while there.len() < DEEPEST {
            let asked = self.conn.translate_coordinates(self.root, inside, x, y);
            let told = asked.map_err(x_error)?.reply().map_err(x_error)?;
            if told.child == x11rb::NONE {
                break;
            }
            there.push(told.child);
            inside = told.child;
        }
        let managed = self.managed();
        let layer = |xid: u32| {
            let managed = managed.contains(&xid);
            Layer {
                xid,
                pid: self.process_of(xid),
                managed,
                rect: if managed {
                    Rect::default()
                } else {
                    self.place_of(xid).unwrap_or_default()
                },
            }
        };
        Ok(there.into_iter().map(layer).collect())
    }

    /// Where a window is on the screen, without its border.
    fn place_of(&self, xid: u32) -> Option<Rect> {
        let size = self.conn.get_geometry(xid).ok()?;
        let corner = self.conn.translate_coordinates(xid, self.root, 0, 0).ok()?;
        // Both replies are taken, so none is left waiting on the connection.
        let (size, corner) = (size.reply().ok(), corner.reply().ok());
        let (size, corner) = (size?, corner?);
        Some(Rect::new(
            corner.dst_x.into(),
            corner.dst_y.into(),
            size.width.into(),
            size.height.into(),
        ))
    }

    /// The process that made this window, where the server knows: that of a
    /// program on this computer.
    fn process_of(&self, xid: u32) -> Option<u32> {
        let asked = ClientIdSpec {
            client: xid,
            mask: ClientIdMask::LOCAL_CLIENT_PID,
        };
        let told = self.conn.res_query_client_ids(&[asked]).ok()?;
        let pid = told.reply().ok()?.ids.first()?.value.first().copied();
        pid.filter(|pid| *pid != 0)
    }

    /// Tell which windows are of a program in no sandbox: those that name the
    /// process the X server knows for their connection. Where the server does
    /// not say, none is.
    pub(super) fn add_home(&self, wins: &mut [XWin]) {
        let mask = ClientIdMask::LOCAL_CLIENT_PID;
        let asked: Vec<ClientIdSpec> = wins
            .iter()
            .map(|w| ClientIdSpec {
                client: w.xid,
                mask,
            })
            .collect();
        let told = self.conn.res_query_client_ids(&asked);
        let Some(told) = told.ok().and_then(|told| told.reply().ok()) else {
            return;
        };
        let program = |id: u32| id & !self.numbers();
        for win in wins.iter_mut().filter(|w| w.pid != 0) {
            win.at_home = told.ids.iter().any(|id| {
                program(id.spec.client) == program(win.xid) && id.value.first() == Some(&win.pid)
            });
        }
    }

    /// Which bits of an id number the windows of one connection.
    pub fn numbers(&self) -> u32 {
        self.conn.setup().resource_id_mask
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plan::{click_plan, hover_plan, press_plan, scroll_plan, Unit};
    use deskhawk_core::MouseButton;

    #[test]
    fn every_press_of_a_button_has_a_place_for_the_pointer() {
        let click = click_plan(30, 40, MouseButton::Left, 2).unwrap();
        let wheel = scroll_plan(30, 40, 1, -3).unwrap();
        let drag = press_plan(30, 40, MouseButton::Right).unwrap();
        for (plan, presses) in [(click, 2), (wheel, 4), (drag, 1)] {
            let asked: Vec<usize> = (0..plan.len())
                .filter(|n| aim(&plan, *n) == Some((30, 40)))
                .collect();
            let down = |n: &usize| matches!(plan[*n], Ev::Button { down: true, .. });
            assert_eq!(asked, (0..plan.len()).filter(down).collect::<Vec<_>>());
            assert_eq!(asked.len(), presses);
        }
        // Nothing goes down here, so the point beside it is not looked at.
        let hover = hover_plan((30, 40), (29, 40)).unwrap();
        assert!((0..=hover.len()).all(|n| aim(&hover, n).is_none()));
    }

    /// Only this test's own two windows are clicked.
    #[test]
    #[ignore = "needs an X11 session; shows two windows of its own and moves the pointer"]
    fn no_button_goes_down_while_another_program_holds_the_pointer() {
        use super::super::Button;
        use deskhawk_core::ErrorCode;
        use deskhawk_scene::held::Mouse as _;
        use std::time::{Duration, Instant};
        use x11rb::protocol::xproto::{
            CreateWindowAux, EventMask, GrabMode, GrabStatus, WindowClass,
        };
        use x11rb::protocol::Event;
        use x11rb::{COPY_DEPTH_FROM_PARENT, CURRENT_TIME, NONE};

        // Each on a connection of its own, as two programs are.
        let show = |at: i16| {
            let x = X::connect().expect("an X11 display");
            let window = x.conn.generate_id().unwrap();
            let look = CreateWindowAux::new()
                .override_redirect(1)
                .event_mask(EventMask::BUTTON_PRESS);
            x.conn
                .create_window(
                    COPY_DEPTH_FROM_PARENT,
                    window,
                    x.root,
                    at,
                    at,
                    100,
                    100,
                    0,
                    WindowClass::INPUT_OUTPUT,
                    0,
                    &look,
                )
                .unwrap();
            x.conn.map_window(window).unwrap();
            x.conn.flush().unwrap();
            (x, window)
        };
        let pressed = |x: &X| {
            x.conn.get_input_focus().unwrap().reply().unwrap();
            let events = std::iter::from_fn(|| x.conn.poll_for_event().unwrap());
            events
                .filter(|e| matches!(e, Event::ButtonPress(_)))
                .count()
        };
        let ((x, own), (other, holder)) = (show(300), show(20));
        let begun = Instant::now();
        let hold = || {
            let asked = other.conn.grab_pointer(
                true,
                holder,
                EventMask::BUTTON_PRESS,
                GrabMode::ASYNC,
                GrabMode::ASYNC,
                holder,
                NONE,
                CURRENT_TIME,
            );
            asked.unwrap().reply().unwrap().status == GrabStatus::SUCCESS
        };
        while !hold() {
            assert!(begun.elapsed() < Duration::from_secs(10), "no hold");
            std::thread::sleep(Duration::from_millis(20));
        }

        let button = Button {
            x: &x,
            button: MouseButton::Left,
        };
        let click = click_plan(350, 350, MouseButton::Left, 1).unwrap();
        let wheel = scroll_plan(350, 350, 0, 2).unwrap();
        let go_on = || Ok(());
        for (plan, unit) in [(&click, Unit::Clicks), (&wheel, Unit::Notches)] {
            let cut = x.send(plan, unit, &go_on).unwrap_err();
            assert_eq!((cut.why.code, cut.partly), (ErrorCode::Refused, false));
        }
        let e = button.press((350, 350)).unwrap_err();
        assert_eq!(e.code, ErrorCode::Refused);
        assert_eq!((pressed(&x), pressed(&other)), (0, 0));

        let let_go = || {
            other.conn.ungrab_pointer(CURRENT_TIME).unwrap();
            other.conn.get_input_focus().unwrap().reply().unwrap();
        };
        let_go();
        x.send(&click, Unit::Clicks, &go_on).unwrap();
        x.send(&wheel, Unit::Notches, &go_on).unwrap();
        assert_eq!((pressed(&x), pressed(&other)), (3, 0));

        // It takes the pointer after the first click of two: this is asked
        // before every event, and by the fifth that click is over.
        let events = std::cell::Cell::new(0);
        let takes_it = || {
            events.set(events.get() + 1);
            if events.get() == 5 {
                // The server has to have the click before the pointer goes.
                x.conn.get_input_focus().unwrap().reply().unwrap();
                assert!(hold());
            }
            Ok(())
        };
        let twice = click_plan(350, 350, MouseButton::Left, 2).unwrap();
        let cut = x.send(&twice, Unit::Clicks, &takes_it).unwrap_err();
        assert!(cut.partly, "{cut:?}");
        let said = "; 1 of 2 clicks had been sent";
        assert!(cut.why.message.ends_with(said), "{cut:?}");
        assert_eq!((pressed(&x), pressed(&other)), (1, 0));
        let_go();
        x.conn.destroy_window(own).unwrap();
        x.conn.flush().unwrap();
    }
}
