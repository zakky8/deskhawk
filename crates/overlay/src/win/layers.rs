//! The windows on screen and what each of them shows. A window whose picture
//! is another one is painted, one that only moved or faded is only moved or
//! faded, and the rest are left alone.
//!
//! The system can refuse any of it. What it refused is tried again after a
//! while, and a window that keeps its old picture for too long is taken away:
//! nothing on screen is better than something that is no longer so.

use std::borrow::Cow;

use crate::layout::Rect;
use crate::motion;
use crate::sprite::Sprite;
use crate::Outcome;

/// What a window of the overlay is for, back to front.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Id {
    Outline(u8),
    /// Which line, and which piece of it.
    Trail(u8, u8),
    Sign,
    /// Which ring of a click.
    Pulse(u8),
    Scroll,
    Pointer,
    Pill,
    Keys,
    Badge,
    /// Over the capsule, which it overlaps.
    Mark,
}

/// Which picture a window shows. Two that are equal are the same pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Picture {
    /// The picture kept for this element, by its number.
    Kept(u64),
    /// Around what, how the step ended, and how far that has closed it, of 32.
    Outline(Rect, Option<Outcome>, u8),
    Mark {
        /// Counts the changes of the mark's state.
        change: u64,
        pose: Pose,
    },
    Trail {
        id: u64,
        from: (f64, f64),
        head: (f64, f64),
        to: (f64, f64),
    },
    Pulse {
        progress: f64,
        right: bool,
    },
    Scroll {
        turns: u8,
        progress: f64,
        still: bool,
    },
}

/// Two pictures of the mark's loop, and how far it is towards the second, of
/// 32. In between no difference is seen, so nothing is drawn.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Pose {
    pub first: u8,
    pub second: u8,
    pub share: u8,
}

/// One window's content at a moment.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Item {
    pub id: Id,
    pub area: Rect,
    pub opacity: u8,
    pub picture: Picture,
    pub dpi: u32,
    /// Which palette and sizes it was drawn with: see `Stage::look`.
    pub look: u64,
}

/// A window that shows one picture. It goes when it is dropped.
pub trait Window {
    /// The system leaves it out of screen capture.
    fn excluded(&self) -> bool;
    /// Show a picture of `area.w` by `area.h` pixels at a place on screen, at
    /// an opacity. The first call also shows the window. False when the
    /// system refused.
    fn show(&mut self, picture: &[u32], area: Rect, opacity: u8) -> bool;
    /// Move the picture that is there, or change its opacity.
    fn shift(&mut self, area: Rect, opacity: u8) -> bool;
    /// Tells it from the others.
    fn handle(&self) -> isize;
    /// Put the window right under another one, by its handle, or above all
    /// always-on-top windows. One that was not shown yet stays hidden.
    fn put(&self, under: Option<isize>);
}

/// Makes a window, hidden and empty. `None` when the system will not.
pub type Maker = Box<dyn FnMut() -> Option<Box<dyn Window>>>;

/// A window and what it shows now.
struct Shown {
    item: Item,
    window: Box<dyn Window>,
    /// How often in a row it did not take what it should show.
    refused: u32,
}

/// After this many refusals in a row a window is taken away.
const MOST_REFUSALS: u32 = 3;
/// How soon a window that still has its old picture is tried again.
const RETRY_FIRST_MS: f64 = 50.0;
const RETRY_LAST_MS: f64 = 2000.0;

pub struct Layers {
    make: Maker,
    /// In the order of their ids.
    windows: Vec<Shown>,
    /// When to try again what was refused, and how often that failed.
    retry: Option<f64>,
    failures: u32,
}

impl Default for Layers {
    fn default() -> Self {
        Layers::new(Box::new(|| None))
    }
}

impl Layers {
    pub fn new(make: Maker) -> Layers {
        Layers {
            make,
            windows: Vec::new(),
            retry: None,
            failures: 0,
        }
    }

    pub fn has(&self, id: Id) -> bool {
        self.windows.iter().any(|shown| shown.item.id == id)
    }

    /// Every window there is, is left out of screen capture.
    pub fn excluded(&self) -> bool {
        self.windows.iter().all(|shown| shown.window.excluded())
    }

    /// When the screen has to be brought up to date once more, because the
    /// system refused something.
    pub fn retry(&self) -> Option<f64> {
        self.retry
    }

    /// Bring the screen to `items`, which are in the order of their ids.
    /// `missing` says that something is not among them because its picture could
    /// not be made, so that the screen is to be brought up to date again.
    /// `draw` gives the pixels of one. `made` hears of each new window before
    /// it is shown.
    pub fn render<'a>(
        &mut self,
        items: Vec<Item>,
        now: f64,
        raise: bool,
        missing: bool,
        draw: &dyn Fn(&Item) -> Option<Cow<'a, Sprite>>,
        made: &dyn Fn(&dyn Window),
    ) {
        let mut failed = missing;
        let mut outdated = false;
        self.windows
            .retain(|shown| items.iter().any(|item| item.id == shown.item.id));
        for item in items {
            let place = self
                .windows
                .partition_point(|shown| shown.item.id < item.id);
            if self.windows.get(place).map(|shown| shown.item.id) != Some(item.id) {
                let Some(window) = (self.make)() else {
                    failed = true;
                    continue;
                };
                made(&*window);
                // It has to be behind those that belong above it before it is
                // seen: the display can show any moment in between.
                window.put(self.windows.get(place).map(|over| over.window.handle()));
                let nothing = Item {
                    area: Rect::default(),
                    ..item
                };
                self.windows.insert(
                    place,
                    Shown {
                        item: nothing,
                        window,
                        refused: 0,
                    },
                );
            }
            let shown = &mut self.windows[place];
            let before = shown.item;
            if before == item {
                shown.refused = 0;
                continue;
            }
            let same = (before.picture, before.look) == (item.picture, item.look)
                && (before.area.w, before.area.h, before.dpi)
                    == (item.area.w, item.area.h, item.dpi)
                && !matches!(item.picture, Picture::Outline(..) | Picture::Trail { .. }
                    if before.area != item.area);
            let done = if same {
                shown.window.shift(item.area, item.opacity)
            } else {
                draw(&item)
                    .is_some_and(|sprite| shown.window.show(&sprite.px, item.area, item.opacity))
            };
            if done {
                shown.item = item;
                shown.refused = 0;
                continue;
            }
            failed = true;
            shown.refused += 1;
            if shown.refused >= MOST_REFUSALS {
                self.windows.remove(place);
            } else {
                outdated = true;
            }
        }
        if raise {
            // From the front, so that none is over one that belongs above it,
            // not even in between.
            let mut over = None;
            for shown in self.windows.iter().rev() {
                shown.window.put(over);
                over = Some(shown.window.handle());
            }
        }
        self.plan_retry(failed, outdated, now);
    }

    fn plan_retry(&mut self, failed: bool, outdated: bool, now: f64) {
        if !failed {
            self.retry = None;
            self.failures = 0;
            return;
        }
        // Frames drawn for another reason in between do not count.
        if self.retry.is_none_or(|at| at <= now) {
            let wait = RETRY_FIRST_MS * f64::from(1u32 << self.failures.min(10));
            self.retry = Some(now + wait.min(RETRY_LAST_MS));
            self.failures = self.failures.saturating_add(1);
        }
        if outdated {
            self.retry = motion::sooner(self.retry, Some(now + RETRY_FIRST_MS));
        }
    }
}

#[cfg(test)]
pub mod tests {
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;

    use super::*;

    /// What a test tells its windows to do, and what they did.
    #[derive(Default)]
    pub struct Script {
        pub refuse_making: Cell<bool>,
        pub refuse_pictures: Cell<bool>,
        pub capturable: Cell<bool>,
        pub made: Cell<u32>,
        pub open: Cell<u32>,
        /// The windows by their handles, from the front to the back.
        pub order: RefCell<Vec<isize>>,
        /// How often one was put somewhere.
        pub raised: Cell<u32>,
        /// Called when a window was put somewhere.
        pub on_put: RefCell<Option<Box<dyn Fn()>>>,
        /// Called when a picture is shown.
        pub on_show: RefCell<Option<Box<dyn Fn()>>>,
    }

    struct Paper(Rc<Script>, bool, isize);

    impl Window for Paper {
        fn excluded(&self) -> bool {
            self.1
        }
        fn show(&mut self, _: &[u32], _: Rect, _: u8) -> bool {
            if let Some(call) = &*self.0.on_show.borrow() {
                call();
            }
            !self.0.refuse_pictures.get()
        }
        fn shift(&mut self, _: Rect, _: u8) -> bool {
            !self.0.refuse_pictures.get()
        }
        fn handle(&self) -> isize {
            self.2
        }
        fn put(&self, under: Option<isize>) {
            self.0.raised.set(self.0.raised.get() + 1);
            let mut order = self.0.order.borrow_mut();
            order.retain(|it| *it != self.2);
            let over = |it| order.iter().position(|there| *there == it);
            let place = under.and_then(over).map_or(0, |over| over + 1);
            order.insert(place, self.2);
            drop(order);
            if let Some(call) = &*self.0.on_put.borrow() {
                call();
            }
        }
    }

    impl Drop for Paper {
        fn drop(&mut self) {
            self.0.open.set(self.0.open.get() - 1);
            self.0.order.borrow_mut().retain(|it| *it != self.2);
        }
    }

    /// Windows that are not on screen.
    pub fn paper(script: &Rc<Script>) -> Maker {
        let script = Rc::clone(script);
        Box::new(move || {
            if script.refuse_making.get() {
                return None;
            }
            script.made.set(script.made.get() + 1);
            script.open.set(script.open.get() + 1);
            Some(Box::new(Paper(
                Rc::clone(&script),
                !script.capturable.get(),
                script.made.get() as isize,
            )))
        })
    }

    fn item(id: Id, picture: u64) -> Item {
        Item {
            id,
            area: Rect::new(0, 0, 2, 2),
            opacity: 255,
            picture: Picture::Kept(picture),
            dpi: 96,
            look: 0,
        }
    }

    fn render(layers: &mut Layers, items: &[Item], now: f64) {
        render_without(layers, items, now, false);
    }

    fn render_without(layers: &mut Layers, items: &[Item], now: f64, missing: bool) {
        let draw = |_: &Item| {
            Some(Cow::Owned(Sprite {
                w: 2,
                h: 2,
                px: vec![0; 4],
                body: Rect::new(0, 0, 2, 2),
                hot: (0, 0),
            }))
        };
        layers.render(items.to_vec(), now, false, missing, &draw, &|_| {});
    }

    #[test]
    fn no_window_is_ever_over_one_that_belongs_above_it() {
        let script = Rc::new(Script::default());
        let mut layers = Layers::new(paper(&script));
        // The one made second belongs to the back, the last one in between.
        let all = [
            item(Id::Outline(0), 1),
            item(Id::Sign, 2),
            item(Id::Pointer, 3),
            item(Id::Badge, 4),
        ];
        let (two, four) = ([all[2], all[3]], all);
        render(&mut layers, &two, 0.0);
        render(&mut layers, &[all[0], all[2], all[3]], 0.0);
        assert_eq!(*script.order.borrow(), [2, 1, 3], "the badge is in front");
        *script.on_show.borrow_mut() = Some({
            let script = Rc::downgrade(&script);
            Box::new(move || {
                let script = script.upgrade().expect("a script");
                assert_eq!(*script.order.borrow(), [2, 1, 4, 3], "before it is seen");
            })
        });
        render(&mut layers, &four, 0.0);

        // When all of them are put in front again, each step keeps the order.
        *script.on_put.borrow_mut() = Some({
            let script = Rc::downgrade(&script);
            Box::new(move || {
                let script = script.upgrade().expect("a script");
                assert_eq!(*script.order.borrow(), [2, 1, 4, 3]);
            })
        });
        let before = script.raised.get();
        layers.render(four.to_vec(), 1.0, true, false, &|_| None, &|_| {});
        assert_eq!(script.raised.get(), before + 4);
        *script.on_put.borrow_mut() = None;
    }

    #[test]
    fn what_was_refused_is_tried_again_and_old_content_goes() {
        let script = Rc::new(Script::default());
        let mut layers = Layers::new(paper(&script));
        render(&mut layers, &[item(Id::Badge, 1)], 0.0);
        assert_eq!((layers.retry(), script.open.get()), (None, 1));

        script.refuse_pictures.set(true);
        let new = [item(Id::Badge, 2)];
        let mut now = 100.0;
        render(&mut layers, &new, now);
        assert_eq!(script.open.get(), 1, "one refusal is no reason to give up");
        for _ in 0..2 {
            let at = layers.retry().expect("another try");
            assert!(at > now && at <= now + RETRY_FIRST_MS);
            now = at;
            render(&mut layers, &new, now);
        }
        assert_eq!(script.open.get(), 0, "the old picture is gone");

        // It goes on trying, ever more seldom but not without end.
        let mut longest: f64 = 0.0;
        for _ in 0..40 {
            let at = layers.retry().expect("another try");
            assert!(at > now && at <= now + RETRY_LAST_MS);
            longest = longest.max(at - now);
            now = at;
            render(&mut layers, &new, now);
        }
        assert_eq!(longest, RETRY_LAST_MS);

        script.refuse_pictures.set(false);
        render(&mut layers, &new, now);
        assert_eq!((layers.retry(), script.open.get()), (None, 1));
        let made = script.made.get();
        render(&mut layers, &new, now);
        assert_eq!(script.made.get(), made);

        // Nothing to show: nothing to try.
        script.refuse_making.set(true);
        render(&mut layers, &[item(Id::Pill, 1)], now);
        assert!(layers.retry().is_some());
        render(&mut layers, &[], now);
        assert_eq!((layers.retry(), script.open.get()), (None, 0));
    }

    #[test]
    fn a_picture_that_could_not_be_made_is_tried_again() {
        let script = Rc::new(Script::default());
        let mut layers = Layers::new(paper(&script));
        let there = [item(Id::Pointer, 1)];
        let mut now = 0.0;
        for i in 0..20 {
            render_without(&mut layers, &there, now, true);
            let at = layers.retry().expect("another try");
            assert!(at > now && at <= now + RETRY_LAST_MS);
            assert!(i < 8 || at == now + RETRY_LAST_MS, "ever more seldom");
            now = at;
        }
        assert_eq!(script.open.get(), 1, "the others are left alone");
        render(&mut layers, &there, now);
        assert_eq!(layers.retry(), None);
    }

    #[test]
    fn one_window_that_can_be_captured_counts_until_it_goes() {
        let script = Rc::new(Script::default());
        let mut layers = Layers::new(paper(&script));
        assert!(layers.excluded());
        script.capturable.set(true);
        render(&mut layers, &[item(Id::Badge, 1)], 0.0);
        script.capturable.set(false);
        let both = [item(Id::Badge, 1), item(Id::Pointer, 2)];
        render(&mut layers, &both, 1.0);
        assert!(!layers.excluded(), "the one made last is not all of them");
        render(&mut layers, &both[1..], 2.0);
        assert!(layers.excluded());
    }
}
