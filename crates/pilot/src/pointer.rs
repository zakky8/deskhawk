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
use std::time::{Duration, Instant};

use deskhawk_core::place::Display;
use deskhawk_core::{
    Change, Desktop, Effect, ElementColors, FindHit, Found, Look, LookTarget, MarkedLook, Query,
    Rect, Result, SeeOptions, Snapshot, Status, Step, StepResult, Target, WaitResult, WaitUntil,
    WindowInfo, WindowSel,
};

/// Where the person is shown the pilot's pointer. Physical screen pixels.
pub trait Pointer: Send + Sync {
    /// Move the pointer to this point.
    fn point_to(&self, x: i32, y: i32);
    /// Show that the step at the pointer presses something.
    fn press(&self);
    /// Take the pointer off the screen, until it is moved again.
    fn hide(&self) {}
    /// Is there anything to show? Asked before each call to the engine and
    /// after it. A pointer that has nothing to show any more has hidden
    /// itself.
    fn shows(&self) -> bool {
        true
    }
}

/// Does the pilot draw a pointer of its own? Not when the engine host says it
/// shows one already (`on` or `record` in its status): the person would see
/// two. A host that says anything else, or nothing, as an older one, shows
/// none.
pub fn draws_own_pointer(host_presence: &str) -> bool {
    !matches!(host_presence, "on" | "record")
}

/// The pilot's pointer next to an engine host that may show one of its own.
/// The host can end and another one start during a session, so it is asked
/// again after every new connection, and the pilot's own pointer goes away as
/// soon as a host says that it shows one. What a host draws can stop working
/// too, so one that shows a pointer is asked again from time to time.
pub struct HostPointer<P> {
    pointer: P,
    /// How many connections to the host were opened so far.
    connections: Box<dyn Fn() -> u64 + Send + Sync>,
    /// What the host says about its presence; `None` when it did not answer.
    presence: Box<dyn Fn() -> Option<String> + Send + Sync>,
    known: Mutex<Option<Known>>,
    /// How long it counts that the host shows a pointer.
    holds: Duration,
}

/// The last answer of the host.
#[derive(Clone, Copy)]
struct Known {
    /// The connections there were when it was asked.
    connections: u64,
    /// Whether the pilot draws.
    draws: bool,
    asked: Instant,
}

impl<P: Pointer> HostPointer<P> {
    pub fn new(
        pointer: P,
        connections: impl Fn() -> u64 + Send + Sync + 'static,
        presence: impl Fn() -> Option<String> + Send + Sync + 'static,
    ) -> Self {
        Self {
            pointer,
            connections: Box::new(connections),
            presence: Box::new(presence),
            known: Mutex::new(None),
            holds: SHOWN_FOR,
        }
    }
}

impl<P: Pointer> Pointer for HostPointer<P> {
    fn point_to(&self, x: i32, y: i32) {
        self.pointer.point_to(x, y);
    }
    fn press(&self) {
        self.pointer.press();
    }
    fn hide(&self) {
        self.pointer.hide();
    }
    fn shows(&self) -> bool {
        let mut known = self.known.lock().unwrap_or_else(|e| e.into_inner());
        let drew = known.is_some_and(|known| known.draws);
        // The question can itself open a new connection, so the answer counts
        // for the connections there are after it, once those stay the same.
        for _ in 0..MOST_QUESTIONS {
            let now = (self.connections)();
            if known.is_some_and(|known| {
                known.connections == now && (known.draws || known.asked.elapsed() < self.holds)
            }) {
                break;
            }
            // No answer says nothing about the host: what was known before
            // holds for now, and the next call asks again. With nothing known
            // nothing is drawn, because the host may draw already.
            let Some(word) = (self.presence)() else {
                break;
            };
            *known = Some(Known {
                connections: now,
                draws: draws_own_pointer(&word),
                asked: Instant::now(),
            });
        }
        let draws = known.is_some_and(|known| known.draws);
        if drew && !draws {
            self.pointer.hide();
        }
        draws
    }
}

/// Most questions to the host at a time, when connections keep changing.
const MOST_QUESTIONS: usize = 3;

/// How long the pilot goes by an answer that the host shows a pointer.
const SHOWN_FOR: Duration = Duration::from_secs(2);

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

    /// The call may have reached another host, over a new connection, that
    /// shows a pointer itself. Asking hides this one then, so that the two are
    /// not on the screen together until the next call.
    fn look_again<'a>(&self, pointer: Option<&'a dyn Pointer>) -> Option<&'a dyn Pointer> {
        pointer.filter(|pointer| pointer.shows())
    }

    fn show(&self, pointer: Option<&dyn Pointer>, step: &Step, at: Option<(i32, i32)>) {
        let (Some(pointer), Some((x, y))) = (pointer, at) else {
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
        window: None,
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
        self.search(query, max).map(|found| found.hits)
    }

    fn search(&self, query: &Query, max: usize) -> Result<Found> {
        let found = self.inner.search(query, max)?;
        let hits = found.hits.iter();
        self.learn(hits.map(|h| (h.element.r.clone(), h.element.rect)));
        Ok(found)
    }

    fn act(&self, steps: &[Step], stop_on_error: bool) -> Vec<StepResult> {
        self.act_calls.fetch_add(1, Ordering::SeqCst);
        self.steps_run.fetch_add(steps.len(), Ordering::SeqCst);
        let mut pointer = self.pointer.as_deref().filter(|pointer| pointer.shows());
        let points: Vec<Option<(i32, i32)>> = match pointer {
            Some(_) => steps.iter().map(|s| self.point_of(s)).collect(),
            None => vec![None; steps.len()],
        };
        // One engine call unless a later step has somewhere to point.
        if points.iter().skip(1).all(Option::is_none) {
            if let (Some(step), Some(at)) = (steps.first(), points.first()) {
                self.show(pointer, step, *at);
            }
            let results = self.inner.act(steps, stop_on_error);
            self.look_again(pointer);
            return results;
        }
        let mut results = Vec::with_capacity(steps.len());
        let mut failed = false;
        for (index, (step, at)) in steps.iter().zip(points).enumerate() {
            if failed && stop_on_error {
                results.push(skipped(index));
                continue;
            }
            self.show(pointer, step, at);
            let result = self.inner.act(std::slice::from_ref(step), stop_on_error);
            pointer = self.look_again(pointer);
            let mut result = result.into_iter().next().unwrap_or_else(|| skipped(index));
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
    use std::sync::atomic::{AtomicBool, AtomicU64};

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
        fn hide(&self) {
            self.moves.lock().unwrap().push("hide".into());
        }
    }

    /// An engine host as the pointer asks it: how many connections there were,
    /// what it says, and how often it was asked.
    #[derive(Default)]
    struct Host {
        connections: AtomicU64,
        says: Mutex<Option<&'static str>>,
        asked: AtomicUsize,
        /// A question opens a new connection, once.
        reconnects: AtomicBool,
    }

    impl Host {
        /// Another host answers now, over a new connection.
        fn becomes(&self, says: Option<&'static str>) {
            *self.says.lock().unwrap() = says;
            self.connections.fetch_add(1, Ordering::SeqCst);
        }
        fn asked(&self) -> usize {
            self.asked.load(Ordering::SeqCst)
        }
    }

    struct Same(Arc<Seen>);
    impl Pointer for Same {
        fn point_to(&self, x: i32, y: i32) {
            self.0.point_to(x, y);
        }
        fn press(&self) {
            self.0.press();
        }
        fn hide(&self) {
            self.0.hide();
        }
    }

    fn beside(host: &Arc<Host>) -> (Arc<Seen>, Arc<dyn Pointer>) {
        let seen = Arc::new(Seen::default());
        let (count, says) = (host.clone(), host.clone());
        let pointer = HostPointer::new(
            Same(seen.clone()),
            move || count.connections.load(Ordering::SeqCst),
            move || {
                says.asked.fetch_add(1, Ordering::SeqCst);
                if says.reconnects.swap(false, Ordering::SeqCst) {
                    says.connections.fetch_add(1, Ordering::SeqCst);
                }
                says.says.lock().unwrap().map(str::to_string)
            },
        );
        (seen, Arc::new(pointer))
    }

    fn press_add(desktop: &PointerDesktop, times: usize) {
        let add = Step::Invoke {
            target: ADD_REF.into(),
        };
        desktop.act(&vec![add; times], true);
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
    fn the_host_is_asked_again_after_every_new_connection() {
        let host = Arc::new(Host::default());
        host.becomes(Some("on"));
        let (seen, pointer) = beside(&host);
        let fake = Arc::new(FakeDesktop::new());
        let desktop = PointerDesktop::new(fake.clone(), Some(pointer));
        desktop
            .see(&WindowSel::Focused, &SeeOptions::default())
            .unwrap();
        // The host shows one: nothing is drawn, and the call stays whole.
        press_add(&desktop, 2);
        press_add(&desktop, 2);
        assert!(seen.moves.lock().unwrap().is_empty());
        assert_eq!(fake.act_calls(), 2);
        assert_eq!(host.asked(), 1, "asked once");
        // Another host, reached over a new connection, shows none.
        host.becomes(Some("off"));
        press_add(&desktop, 1);
        press_add(&desktop, 1);
        assert_eq!(seen.moves.lock().unwrap().len(), 4);
        assert_eq!(host.asked(), 2, "and once again");
    }

    #[test]
    fn the_pointer_goes_away_when_a_host_starts_to_show_one() {
        let host = Arc::new(Host::default());
        host.becomes(Some("off"));
        let (seen, pointer) = beside(&host);
        assert!(pointer.shows());
        pointer.point_to(1, 2);
        host.becomes(Some("on"));
        assert!(!pointer.shows());
        assert!(!pointer.shows());
        assert_eq!(*seen.moves.lock().unwrap(), ["to 1,2", "hide"], "once");
    }

    #[test]
    fn no_answer_is_never_kept() {
        let host = Arc::new(Host::default());
        host.becomes(None);
        let (seen, pointer) = beside(&host);
        // Nothing is known yet: nothing is drawn, and it is asked every time.
        assert!(!pointer.shows());
        assert!(!pointer.shows());
        assert_eq!(host.asked(), 2);
        *host.says.lock().unwrap() = Some("off");
        assert!(pointer.shows());
        // A host that does not answer after a new connection changes nothing.
        host.becomes(None);
        assert!(pointer.shows());
        assert!(seen.moves.lock().unwrap().is_empty());
        *host.says.lock().unwrap() = Some("on");
        assert!(!pointer.shows());
        assert_eq!(*seen.moves.lock().unwrap(), ["hide"]);
    }

    #[test]
    fn the_pilot_draws_when_the_drawing_of_the_host_has_stopped() {
        use deskhawk::remote::presence_in;
        let well = serde_json::json!({ "presence": "on" });
        let stopped = serde_json::json!({ "presence": "on", "presence_alive": false });
        assert!(!draws_own_pointer(presence_in(&well)));
        assert!(draws_own_pointer(presence_in(&stopped)));
        assert_eq!(presence_in(&serde_json::json!({})), "", "an older host");

        // It stops during a session, over the same connection.
        let status = Arc::new(Mutex::new(well));
        let asked = status.clone();
        let mut pointer = HostPointer::new(
            Same(Arc::default()),
            || 1,
            move || Some(presence_in(&asked.lock().unwrap()).to_string()),
        );
        assert!(!pointer.shows());
        *status.lock().unwrap() = stopped;
        assert!(!pointer.shows(), "not asked at every call");
        pointer.holds = Duration::ZERO;
        assert!(pointer.shows());
    }

    #[test]
    fn a_question_that_opened_a_connection_is_asked_over_it_again() {
        let host = Arc::new(Host::default());
        host.becomes(Some("on"));
        host.reconnects.store(true, Ordering::SeqCst);
        let (_, pointer) = beside(&host);
        assert!(!pointer.shows());
        assert_eq!(host.asked(), 2);
        assert!(!pointer.shows());
        assert_eq!(host.asked(), 2, "known for the new connection");
    }

    /// An engine that is another one after the first call.
    struct Restarts {
        inner: FakeDesktop,
        host: Arc<Host>,
    }

    impl Desktop for Restarts {
        fn status(&self) -> Status {
            self.inner.status()
        }
        fn windows(&self) -> Result<Vec<WindowInfo>> {
            self.inner.windows()
        }
        fn see(&self, window: &WindowSel, opts: &SeeOptions) -> Result<Snapshot> {
            self.inner.see(window, opts)
        }
        fn find(&self, query: &Query, max: usize) -> Result<Vec<FindHit>> {
            self.inner.find(query, max)
        }
        fn search(&self, query: &Query, max: usize) -> Result<deskhawk_core::Found> {
            self.inner.search(query, max)
        }
        fn act(&self, steps: &[Step], stop_on_error: bool) -> Vec<StepResult> {
            if self.inner.act_calls() == 0 {
                self.host.becomes(Some("on"));
            }
            self.inner.act(steps, stop_on_error)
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
        fn stop(&self, reason: &str) {
            self.inner.stop(reason)
        }
    }

    #[test]
    fn a_host_that_changes_inside_a_call_is_asked_before_the_next_step() {
        for steps in [1, 3] {
            let host = Arc::new(Host::default());
            host.becomes(Some("off"));
            let (seen, pointer) = beside(&host);
            let engine = Restarts {
                inner: FakeDesktop::new(),
                host: host.clone(),
            };
            let desktop = PointerDesktop::new(Arc::new(engine), Some(pointer));
            desktop
                .see(&WindowSel::Focused, &SeeOptions::default())
                .unwrap();
            press_add(&desktop, steps);
            let to = center(&desktop, ADD_REF);
            let expected = [to.as_str(), "press", "hide"];
            assert_eq!(*seen.moves.lock().unwrap(), expected, "{steps} steps");
        }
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
    fn the_pilot_has_no_pointer_where_the_host_shows_one() {
        for word in ["on", "record"] {
            assert!(!draws_own_pointer(word), "{word}");
        }
        for word in ["off", "unavailable", "", "a later word"] {
            assert!(draws_own_pointer(word), "{word:?}");
        }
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
