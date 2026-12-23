//! A desktop that shows where each step acts.
//!
//! [`PointerDesktop`] wraps another [`Desktop`] and, just before a step runs,
//! moves a [`Pointer`] to the centre of the element the step acts on. The
//! rectangles come from what the session has already read: `see`, `find`
//! and the marks of a frame. A step whose element was never read, or that
//! has no element (a key chord, a wait), moves nothing.
//!
//! The pointer is decoration. Its calls must return at once and can never
//! fail; every engine call is passed through unchanged. When more than one
//! step of a call has a known rectangle, the steps are sent to the engine
//! one at a time, so the pointer can reach each element before its step.

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use deskhawk_core::place::Display;
use deskhawk_core::{
    Change, Desktop, Effect, ElementColors, FindHit, Look, LookTarget, MarkedLook, Query, Rect,
    Result, SeeOptions, Snapshot, Status, Step, StepResult, Target, WaitResult, WaitUntil,
    WindowInfo, WindowSel,
};

/// Where the person is shown the pilot's pointer. Physical screen pixels.
pub trait Pointer: Send + Sync {
    /// Move the pointer to this point.
    fn point_to(&self, x: i32, y: i32);
    /// Show that the step at the pointer presses something.
    fn press(&self);
}

/// Most element rectangles kept. Past this the oldest reading is dropped.
const MAX_RECTS: usize = 4096;

/// A desktop that moves a pointer before each step, and counts the steps.
pub struct PointerDesktop {
    inner: Arc<dyn Desktop>,
    pointer: Option<Arc<dyn Pointer>>,
    rects: Mutex<HashMap<String, Rect>>,
    act_calls: AtomicUsize,
    steps_run: AtomicUsize,
}

impl PointerDesktop {
    /// Wrap `inner`. With no pointer it only counts.
    pub fn new(inner: Arc<dyn Desktop>, pointer: Option<Arc<dyn Pointer>>) -> Self {
        Self {
            inner,
            pointer,
            rects: Mutex::new(HashMap::new()),
            act_calls: AtomicUsize::new(0),
            steps_run: AtomicUsize::new(0),
        }
    }

    /// How many `act` calls the session made.
    pub fn act_calls(&self) -> usize {
        self.act_calls.load(Ordering::SeqCst)
    }

    /// How many steps those calls held.
    pub fn steps_run(&self) -> usize {
        self.steps_run.load(Ordering::SeqCst)
    }

    fn learn(&self, found: impl IntoIterator<Item = (String, Rect)>) {
        let mut rects = self.rects.lock().unwrap_or_else(|e| e.into_inner());
        for (r, rect) in found {
            if rects.len() >= MAX_RECTS && !rects.contains_key(&r) {
                rects.clear();
            }
            rects.insert(r, rect);
        }
    }

    fn rect_of(&self, r: &str) -> Option<Rect> {
        let rects = self.rects.lock().unwrap_or_else(|e| e.into_inner());
        rects.get(r).filter(|rect| !rect.is_empty()).copied()
    }

    /// The point a step acts on, when it is known.
    fn point_of(&self, step: &Step) -> Option<(i32, i32)> {
        let target = match step {
            Step::Click { target, .. } | Step::Scroll { target, .. } => match target {
                Target::Point { x, y } => return Some((*x, *y)),
                Target::Ref(r) => r.as_str(),
            },
            Step::Invoke { target }
            | Step::Set { target, .. }
            | Step::Toggle { target, .. }
            | Step::Select { target }
            | Step::Expand { target, .. } => target.as_str(),
            Step::Type {
                into: Some(target), ..
            } => target.as_str(),
            _ => return None,
        };
        self.rect_of(target).map(|rect| rect.center())
    }

    fn show(&self, step: &Step, at: Option<(i32, i32)>) {
        let (Some(pointer), Some((x, y))) = (&self.pointer, at) else {
            return;
        };
        pointer.point_to(x, y);
        if matches!(
            step,
            Step::Click { .. } | Step::Invoke { .. } | Step::Toggle { .. } | Step::Select { .. }
        ) {
            pointer.press();
        }
    }
}

/// A step that did not run because an earlier one failed.
fn skipped(index: usize) -> StepResult {
    StepResult {
        index,
        step: String::new(),
        effect: Effect::Skipped,
        route: "none".to_string(),
        detail: String::new(),
        error: None,
        changes: Vec::new(),
        ms: 0.0,
    }
}

impl Desktop for PointerDesktop {
    fn status(&self) -> Status {
        self.inner.status()
    }

    fn windows(&self) -> Result<Vec<WindowInfo>> {
        self.inner.windows()
    }

    fn owner_of(&self, window: u64) -> Option<u64> {
        self.inner.owner_of(window)
    }

    fn front(&self) -> Option<u64> {
        self.inner.front()
    }

    fn window_at_point(&self, x: i32, y: i32) -> Result<Option<u64>> {
        self.inner.window_at_point(x, y)
    }

    fn displays(&self) -> Result<Vec<Display>> {
        self.inner.displays()
    }

    fn see(&self, window: &WindowSel, opts: &SeeOptions) -> Result<Snapshot> {
        let snapshot = self.inner.see(window, opts)?;
        self.learn(snapshot.elements.iter().map(|e| (e.r.clone(), e.rect)));
        Ok(snapshot)
    }

    fn find(&self, query: &Query, max: usize) -> Result<Vec<FindHit>> {
        let hits = self.inner.find(query, max)?;
        self.learn(hits.iter().map(|h| (h.element.r.clone(), h.element.rect)));
        Ok(hits)
    }

    fn act(&self, steps: &[Step], stop_on_error: bool) -> Vec<StepResult> {
        self.act_calls.fetch_add(1, Ordering::SeqCst);
        self.steps_run.fetch_add(steps.len(), Ordering::SeqCst);
        let points: Vec<Option<(i32, i32)>> = match self.pointer {
            Some(_) => steps.iter().map(|s| self.point_of(s)).collect(),
            None => vec![None; steps.len()],
        };
        // One engine call unless a later step has somewhere to point.
        if points.iter().skip(1).all(Option::is_none) {
            if let (Some(step), Some(at)) = (steps.first(), points.first()) {
                self.show(step, *at);
            }
            return self.inner.act(steps, stop_on_error);
        }
        let mut results = Vec::with_capacity(steps.len());
        let mut failed = false;
        for (index, (step, at)) in steps.iter().zip(points).enumerate() {
            if failed && stop_on_error {
                results.push(skipped(index));
                continue;
            }
            self.show(step, at);
            let mut result = match self
                .inner
                .act(std::slice::from_ref(step), stop_on_error)
                .pop()
            {
                Some(result) => result,
                None => skipped(index),
            };
            result.index = index;
            failed |= matches!(result.effect, Effect::Refused | Effect::Failed);
            results.push(result);
        }
        results
    }

    fn changes_since(&self, since: u64) -> (Vec<Change>, u64) {
        self.inner.changes_since(since)
    }

    fn wait(&self, since: u64, until: &WaitUntil, timeout_ms: u64) -> Result<WaitResult> {
        self.inner.wait(since, until, timeout_ms)
    }

    fn look(&self, target: &LookTarget, max_px: u32) -> Result<Look> {
        self.inner.look(target, max_px)
    }

    fn colors(&self, window: &WindowSel, refs: &[String]) -> Result<Vec<ElementColors>> {
        self.inner.colors(window, refs)
    }

    fn look_marked(&self, target: &LookTarget, max_px: u32) -> Result<MarkedLook> {
        let marked = self.inner.look_marked(target, max_px)?;
        self.learn(marked.marks.iter().map(|m| (m.r.clone(), m.rect)));
        Ok(marked)
    }

    fn stop(&self, reason: &str) {
        self.inner.stop(reason)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake::{FakeDesktop, ADD_REF, DONE_REF, NAME_REF};

    #[derive(Default)]
    struct Seen {
        moves: Mutex<Vec<String>>,
    }

    impl Pointer for Seen {
        fn point_to(&self, x: i32, y: i32) {
            self.moves.lock().unwrap().push(format!("to {x},{y}"));
        }
        fn press(&self) {
            self.moves.lock().unwrap().push("press".into());
        }
    }

    fn setup() -> (Arc<FakeDesktop>, Arc<Seen>, PointerDesktop) {
        let fake = Arc::new(FakeDesktop::new());
        let seen = Arc::new(Seen::default());
        let pointer: Arc<dyn Pointer> = seen.clone();
        let desktop = PointerDesktop::new(fake.clone(), Some(pointer));
        (fake, seen, desktop)
    }

    fn center(desktop: &PointerDesktop, r: &str) -> String {
        let rect = desktop.rect_of(r).expect("a known rectangle");
        let (x, y) = rect.center();
        format!("to {x},{y}")
    }

    #[test]
    fn nothing_moves_for_an_element_never_read() {
        let (fake, seen, desktop) = setup();
        let results = desktop.act(
            &[Step::Invoke {
                target: ADD_REF.into(),
            }],
            true,
        );
        assert_eq!(results[0].effect, Effect::Confirmed);
        assert!(seen.moves.lock().unwrap().is_empty());
        assert_eq!(fake.act_calls(), 1);
        assert_eq!((desktop.act_calls(), desktop.steps_run()), (1, 1));
    }

    #[test]
    fn the_pointer_reaches_each_element_before_its_step() {
        let (fake, seen, desktop) = setup();
        desktop
            .see(&WindowSel::Focused, &SeeOptions::default())
            .unwrap();
        let steps = [
            Step::Invoke {
                target: ADD_REF.into(),
            },
            Step::Key {
                chord: "tab".into(),
            },
            Step::Toggle {
                target: DONE_REF.into(),
                to: Some(true),
            },
        ];
        let results = desktop.act(&steps, true);
        assert_eq!(
            results.iter().map(|r| r.index).collect::<Vec<_>>(),
            [0, 1, 2]
        );
        assert!(
            results.iter().all(|r| r.effect != Effect::Skipped),
            "{results:?}"
        );
        assert_eq!(
            *seen.moves.lock().unwrap(),
            [
                center(&desktop, ADD_REF),
                "press".into(),
                center(&desktop, DONE_REF),
                "press".into()
            ]
        );
        // two elements to point at: one engine call per step
        assert_eq!(fake.act_calls(), 3);
        assert_eq!((desktop.act_calls(), desktop.steps_run()), (1, 3));
    }

    #[test]
    fn a_single_known_step_keeps_the_call_whole() {
        let (fake, seen, desktop) = setup();
        desktop
            .see(&WindowSel::Focused, &SeeOptions::default())
            .unwrap();
        let steps = [
            Step::Set {
                target: NAME_REF.into(),
                text: "x".into(),
            },
            Step::Key {
                chord: "enter".into(),
            },
        ];
        desktop.act(&steps, true);
        assert_eq!(fake.act_calls(), 1);
        assert_eq!(*seen.moves.lock().unwrap(), [center(&desktop, NAME_REF)]);
    }

    #[test]
    fn a_failure_skips_the_rest_as_the_engine_would() {
        let (fake, _seen, desktop) = setup();
        desktop
            .see(&WindowSel::Focused, &SeeOptions::default())
            .unwrap();
        let steps = [
            Step::Invoke {
                target: "e999".into(),
            },
            Step::Invoke {
                target: ADD_REF.into(),
            },
            Step::Toggle {
                target: DONE_REF.into(),
                to: None,
            },
        ];
        // e999 is unknown, so only the later steps have rectangles: split.
        let results = desktop.act(&steps, true);
        assert_eq!(results.len(), 3);
        assert!(
            matches!(results[0].effect, Effect::Failed | Effect::Refused),
            "{results:?}"
        );
        assert_eq!(results[1].effect, Effect::Skipped);
        assert_eq!(results[2].effect, Effect::Skipped);
        assert_eq!(results[2].index, 2);
        assert_eq!(fake.item_count(), 0, "nothing ran after the failure");
    }

    #[test]
    fn the_owner_of_a_window_comes_from_the_engine() {
        let (fake, _, desktop) = setup();
        let main = desktop.windows().unwrap()[0].id;
        assert_eq!(desktop.owner_of(main), None);
        fake.open_dialog("Save As");
        let dialog = desktop.windows().unwrap()[0].id;
        assert_eq!(desktop.owner_of(dialog), Some(main));
    }

    #[test]
    fn the_front_window_comes_from_the_engine() {
        let (fake, _, desktop) = setup();
        let main = desktop.windows().unwrap()[0].id;
        assert_eq!(desktop.front(), Some(main));
        fake.cover(0x99);
        assert_eq!(desktop.front(), Some(0x99), "listed or not");
    }

    #[test]
    fn without_a_pointer_every_call_passes_through_whole() {
        let fake = Arc::new(FakeDesktop::new());
        let desktop = PointerDesktop::new(fake.clone(), None);
        desktop
            .see(&WindowSel::Focused, &SeeOptions::default())
            .unwrap();
        let steps = [
            Step::Invoke {
                target: ADD_REF.into(),
            },
            Step::Toggle {
                target: DONE_REF.into(),
                to: None,
            },
        ];
        assert_eq!(desktop.act(&steps, true).len(), 2);
        assert_eq!(fake.act_calls(), 1);
    }
}
