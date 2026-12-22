//! A scripted `System` and the engine's tests over it. Test code only.
//!
//! These tests are how the engine, the actions, `find` and `look` are
//! checked without a Linux desktop: everything above the `System` trait is
//! the same code that runs over AT-SPI and X11.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use deskhawk_core::{
    ChangeKind, Desktop, Effect, Error, ErrorCode, LookTarget, MouseButton, Query, Rect, Result,
    RunState, Scope, SeeOptions, Step, Target, WaitUntil, WindowInfo, WindowSel,
};
use deskhawk_scene::scene::RawNode;

use crate::engine::Hub;
use crate::roles;
use crate::system::{Caps, ElementOp, Handle, ReadOut, System, WindowEvent};
use crate::{Key, LinuxConfig, LinuxDesktop};

const BUS: &str = ":1.1";

const CT_BUTTON: i32 = 50000;
const CT_COMBOBOX: i32 = 50003;
const CT_EDIT: i32 = 50004;
const CT_LISTITEM: i32 = 50007;
const CT_TEXT: i32 = 50020;
const CT_WINDOW: i32 = 50032;

type OnOp = Box<dyn Fn(&mut State, &str, &ElementOp) -> Result<()> + Send + Sync>;

#[derive(Default)]
struct State {
    caps: Caps,
    windows: Vec<WindowInfo>,
    trees: HashMap<u64, Vec<RawNode>>,
    paths: HashMap<u64, Vec<String>>,
    ops: Vec<(String, ElementOp)>,
    inputs: Vec<String>,
    opened: Vec<String>,
    tracked: Vec<u64>,
    focus_password: Option<bool>,
    reads: usize,
    read_error: Option<Error>,
    list_error: Option<Error>,
    /// A window that `open` makes appear.
    open_brings: Option<WindowInfo>,
}

struct Fake {
    state: Mutex<State>,
    hub: Arc<Hub>,
    on_op: OnOp,
}

fn full() -> Caps {
    Caps {
        events: true,
        guard: true,
        stop_key: true,
        input: true,
        look: true,
    }
}

/// What a Wayland session gives: accessibility, and nothing else.
fn wayland() -> Caps {
    Caps {
        events: true,
        ..Caps::default()
    }
}

fn window(id: u64, title: &str, focused: bool) -> WindowInfo {
    WindowInfo {
        id,
        title: title.to_string(),
        app: "app".to_string(),
        pid: 100,
        rect: Rect::new(0, 0, 400, 300),
        focused,
        minimized: false,
        accessible: true,
    }
}

fn node(ct: i32, name: &str, depth: u16) -> RawNode {
    RawNode {
        control_type: ct,
        name: name.to_string(),
        depth,
        enabled: true,
        rect: Rect::new(20, 20, 80, 30),
        ..RawNode::default()
    }
}

impl Fake {
    fn new(caps: Caps, on_op: OnOp) -> Arc<Fake> {
        let hub = Hub::new(10_000, 4096);
        Arc::new(Fake {
            state: Mutex::new(State {
                caps,
                ..State::default()
            }),
            hub,
            on_op,
        })
    }

    fn quiet(caps: Caps) -> Arc<Fake> {
        Fake::new(caps, Box::new(|_, _, _| Ok(())))
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap()
    }

    /// Add a window with a tree. Each node's path is its name.
    fn add(&self, info: WindowInfo, nodes: Vec<RawNode>) {
        let mut s = self.state();
        let id = info.id;
        let mut all = vec![RawNode {
            rect: info.rect,
            ..node(CT_WINDOW, &info.title, 0)
        }];
        all.extend(nodes);
        let paths: Vec<String> = all.iter().map(|n| format!("/w{id}/{}", n.name)).collect();
        for (n, p) in all.iter_mut().zip(&paths) {
            n.runtime_id = roles::runtime_id(BUS, p);
        }
        s.windows.push(info);
        s.trees.insert(id, all);
        s.paths.insert(id, paths);
    }

    fn desktop(self: &Arc<Self>) -> Arc<LinuxDesktop> {
        let cfg = LinuxConfig {
            settle_quiet_ms: 30,
            settle_deadline_ms: 400,
            ..LinuxConfig::default()
        };
        LinuxDesktop::with_system(cfg, Arc::clone(&self.hub), self.clone()).unwrap()
    }
}

impl State {
    fn node_mut(&mut self, window: u64, name: &str) -> &mut RawNode {
        self.trees
            .get_mut(&window)
            .unwrap()
            .iter_mut()
            .find(|n| n.name == name)
            .unwrap()
    }
}

impl System for Fake {
    fn caps(&self) -> Caps {
        self.state().caps
    }

    fn list_windows(&self) -> Result<Vec<WindowInfo>> {
        let s = self.state();
        match &s.list_error {
            Some(e) => Err(e.clone()),
            None => Ok(s.windows.clone()),
        }
    }

    fn read_window(&self, id: u64, _deadline: Duration) -> Result<ReadOut> {
        let mut s = self.state();
        s.reads += 1;
        if let Some(e) = &s.read_error {
            return Err(e.clone());
        }
        let Some(nodes) = s.trees.get(&id) else {
            return Err(Error::os("no such object"));
        };
        let handles = s.paths[&id]
            .iter()
            .map(|p| Handle::new(BUS, p.as_str()))
            .collect();
        Ok(ReadOut {
            nodes: nodes.clone(),
            handles,
            truncated: false,
            ms: 1.0,
        })
    }

    fn element_op(&self, handle: &Handle, op: &ElementOp) -> Result<()> {
        let mut s = self.state();
        s.ops.push((handle.path.clone(), op.clone()));
        (self.on_op)(&mut s, &handle.path, op)
    }

    fn element_rect(&self, window: u64, handle: &Handle) -> Result<Rect> {
        let s = self.state();
        let at = s
            .paths
            .get(&window)
            .and_then(|p| p.iter().position(|p| *p == handle.path))
            .ok_or_else(|| Error::os("no such object"))?;
        Ok(s.trees[&window][at].rect)
    }

    fn focus_is_password(&self) -> Option<bool> {
        self.state().focus_password
    }

    fn activate(&self, id: u64) -> Result<()> {
        let mut s = self.state();
        if !s.caps.input {
            return Err(Error::unsupported(
                "bringing a window to the front needs X11; the portal route is not built",
            ));
        }
        s.inputs.push(format!("activate {id}"));
        for w in &mut s.windows {
            w.focused = w.id == id;
        }
        drop(s);
        self.hub.windows_dirty();
        Ok(())
    }

    fn why_no_input(&self) -> String {
        crate::session::no_input_reason(crate::session::SessionKind::Wayland).to_string()
    }

    fn click(&self, x: i32, y: i32, button: MouseButton, count: u8) -> Result<()> {
        self.state()
            .inputs
            .push(format!("click {x},{y} {button:?} x{count}"));
        Ok(())
    }

    fn scroll(&self, x: i32, y: i32, dx: i32, dy: i32) -> Result<()> {
        self.state()
            .inputs
            .push(format!("scroll {x},{y} {dx},{dy}"));
        Ok(())
    }

    fn type_text(&self, text: &str) -> Result<()> {
        self.state()
            .inputs
            .push(format!("type {} chars", text.chars().count()));
        Ok(())
    }

    fn press(&self, keys: &[Key]) -> Result<()> {
        self.state()
            .inputs
            .push(format!("press {} keys", keys.len()));
        Ok(())
    }

    fn screen(&self) -> Result<Rect> {
        if !self.state().caps.look {
            return Err(Error::unsupported(crate::session::no_look_reason(
                crate::session::SessionKind::Wayland,
            )));
        }
        Ok(Rect::new(0, 0, 800, 600))
    }

    fn capture(&self, rect: Rect) -> Result<Vec<u8>> {
        Ok([0x20, 0x40, 0x80].repeat(rect.w as usize * rect.h as usize))
    }

    fn open(&self, target: &str) -> Result<()> {
        let mut s = self.state();
        s.opened.push(target.to_string());
        if let Some(w) = s.open_brings.take() {
            s.windows.push(w);
            drop(s);
            self.hub.windows_dirty();
        }
        Ok(())
    }

    fn track(&self, id: u64) {
        self.state().tracked.push(id);
    }

    fn untrack(&self, id: u64) {
        self.state().tracked.retain(|w| *w != id);
    }
}

fn see_all() -> SeeOptions {
    SeeOptions {
        scope: Scope::All,
        max: 0,
        offscreen: true,
    }
}

/// The ref of the element with this name in the focused window.
fn ref_of(d: &LinuxDesktop, name: &str) -> String {
    let snap = d.see(&WindowSel::Focused, &see_all()).unwrap();
    snap.elements
        .iter()
        .find(|e| e.name == name)
        .unwrap_or_else(|| panic!("no element named {name}"))
        .r
        .clone()
}

fn editor() -> Arc<Fake> {
    let fake = Fake::new(
        full(),
        Box::new(|s, path, op| {
            match (path, op) {
                // Pressing Save changes the status text.
                ("/w1/Save", ElementOp::Invoke) => {
                    s.node_mut(1, "Ready").value = Some("Saved".into())
                }
                ("/w1/Name", ElementOp::Set(text)) => {
                    s.node_mut(1, "Name").value = Some(text.clone())
                }
                ("/w1/Item", ElementOp::Select) => s.node_mut(1, "Item").selected = Some(true),
                _ => {}
            }
            Ok(())
        }),
    );
    fake.add(
        window(1, "Notes", true),
        vec![
            RawNode {
                can_invoke: true,
                ..node(CT_BUTTON, "Save", 1)
            },
            RawNode {
                can_set: true,
                value: Some(String::new()),
                ..node(CT_EDIT, "Name", 1)
            },
            RawNode {
                can_set: true,
                password: true,
                ..node(CT_EDIT, "Secret", 1)
            },
            RawNode {
                can_select: true,
                can_invoke: true,
                selected: Some(false),
                ..node(CT_LISTITEM, "Item", 1)
            },
            RawNode {
                rect: Rect::new(100, 100, 50, 20),
                ..node(CT_TEXT, "Plain", 1)
            },
            RawNode {
                value: Some("idle".into()),
                ..node(CT_TEXT, "Ready", 1)
            },
        ],
    );
    fake
}

#[test]
fn see_hands_out_refs_and_tracks_the_window() {
    let fake = editor();
    let d = fake.desktop();
    let snap = d.see(&WindowSel::Focused, &see_all()).unwrap();
    assert_eq!(snap.window.id, 1);
    assert_eq!(snap.total, 7);
    assert!(snap.has_tree);
    assert_eq!(snap.elements[0].role, "window");
    let save = snap.elements.iter().find(|e| e.name == "Save").unwrap();
    assert_eq!(
        (save.role.as_str(), save.actions.as_slice()),
        ("button", &["invoke".to_string()][..])
    );
    assert!(save.r.starts_with('e'));
    // The same element keeps its ref on the next read.
    assert_eq!(ref_of(&d, "Save"), save.r);

    let status = d.status();
    assert_eq!(status.platform, "linux");
    assert_eq!(status.state, RunState::Ready);
    assert_eq!(status.tracked_windows, 1);
    assert_eq!(
        status.capabilities,
        ["see", "find", "act", "wait", "look", "timeline", "events", "guard", "stop_key"]
    );
    assert_eq!(fake.state().tracked, vec![1]);
}

#[test]
fn a_wayland_session_leaves_out_what_it_cannot_do() {
    let fake = Fake::quiet(wayland());
    fake.add(window(1, "Notes", true), vec![]);
    let d = fake.desktop();
    assert_eq!(
        d.status().capabilities,
        ["see", "find", "act", "wait", "timeline", "events"]
    );
}

#[test]
fn invoke_takes_the_accessibility_route_and_is_confirmed() {
    let fake = editor();
    let d = fake.desktop();
    let save = ref_of(&d, "Save");
    let out = d.act(
        &[Step::Invoke {
            target: save.clone(),
        }],
        true,
    );
    assert_eq!(out.len(), 1);
    assert_eq!(out[0].effect, Effect::Confirmed, "{:?}", out[0]);
    assert_eq!(out[0].route, "pattern");
    assert_eq!(out[0].step, format!("invoke {save}"));
    assert!(out[0].changes.iter().any(|c| matches!(&c.kind, ChangeKind::ElementChanged { field, to, .. } if field == "value" && to == "Saved")));
    assert_eq!(
        fake.state().ops,
        vec![("/w1/Save".to_string(), ElementOp::Invoke)]
    );
    assert!(
        fake.state().inputs.is_empty(),
        "no real input for an accessibility action"
    );
}

#[test]
fn an_action_with_no_effect_reports_no_change() {
    let fake = editor();
    let d = fake.desktop();
    let item = ref_of(&d, "Plain");
    // "Plain" has no invoke action at all.
    let out = d.act(&[Step::Invoke { target: item }], true);
    assert_eq!(
        (out[0].effect, out[0].error),
        (Effect::Refused, Some(ErrorCode::Refused))
    );

    // Selecting twice: the second time nothing changes.
    let item = ref_of(&d, "Item");
    assert_eq!(
        d.act(
            &[Step::Select {
                target: item.clone()
            }],
            true
        )[0]
        .effect,
        Effect::Confirmed
    );
    assert_eq!(
        d.act(&[Step::Select { target: item }], true)[0].effect,
        Effect::NoChange
    );
}

#[test]
fn a_click_on_a_ref_is_the_mouse_whatever_the_element_offers() {
    let fake = editor();
    let d = fake.desktop();
    // "Item" can be selected; a click still goes out as a click.
    let item = ref_of(&d, "Item");
    let out = d.act(
        &[Step::Click {
            target: Target::Ref(item),
            button: MouseButton::Left,
            count: 1,
        }],
        true,
    );
    assert_eq!((out[0].route.as_str(), out[0].error), ("input", None));
    let s = fake.state();
    assert_eq!(s.inputs, ["activate 1", "click 60,35 Left x1"]);
    assert_eq!(s.ops, [("/w1/Item".to_string(), ElementOp::IntoView)]);
}

#[test]
fn real_input_aims_at_the_centre_of_the_element() {
    let fake = editor();
    let d = fake.desktop();
    let plain = ref_of(&d, "Plain");
    let out = d.act(
        &[Step::Click {
            target: Target::Ref(plain),
            button: MouseButton::Right,
            count: 2,
        }],
        true,
    );
    assert_eq!(out[0].route, "input", "{:?}", out[0]);
    assert_eq!(out[0].effect, Effect::NoChange);
    let s = fake.state();
    assert_eq!(
        s.inputs,
        vec![
            "activate 1".to_string(),
            "click 125,110 Right x2".to_string()
        ]
    );
    // The element was asked to scroll into view first.
    assert_eq!(s.ops, vec![("/w1/Plain".to_string(), ElementOp::IntoView)]);
}

#[test]
fn keys_text_and_wheel_go_out_as_input() {
    let fake = editor();
    fake.state().focus_password = Some(false);
    let d = fake.desktop();
    let name = ref_of(&d, "Name");
    let out = d.act(
        &[
            Step::Key {
                chord: "ctrl+s".into(),
            },
            Step::Type {
                text: "hello".into(),
                into: Some(name),
            },
            Step::Type {
                text: "more".into(),
                into: None,
            },
            Step::Scroll {
                target: Target::Point { x: 30, y: 30 },
                dx: 0,
                dy: 2,
            },
        ],
        false,
    );
    assert!(out.iter().all(|r| r.route == "input"), "{out:?}");
    assert_eq!(out[1].step.split(" into ").next(), Some("type \"hello\""));
    assert_eq!(out[2].step, "type \"more\"");
    let s = fake.state();
    assert_eq!(
        s.inputs,
        vec![
            "press 2 keys",
            "activate 1",
            "type 5 chars",
            "type 4 chars",
            "scroll 30,30 0,2"
        ]
    );
    assert!(s.ops.contains(&("/w1/Name".to_string(), ElementOp::Focus)));
}

#[test]
fn a_bad_chord_is_refused_before_anything_is_sent() {
    let fake = editor();
    let d = fake.desktop();
    let out = d.act(
        &[Step::Key {
            chord: "ctrl+nosuchkey".into(),
        }],
        true,
    );
    assert_eq!(
        (out[0].effect, out[0].error),
        (Effect::Refused, Some(ErrorCode::Invalid))
    );
    assert!(fake.state().inputs.is_empty());
}

#[test]
fn on_wayland_real_input_is_unsupported_and_names_the_portal() {
    let fake = Fake::new(
        wayland(),
        Box::new(|s, path, op| {
            if (path, op) == ("/w1/Save", &ElementOp::Invoke) {
                s.node_mut(1, "Ready").value = Some("Saved".into());
            }
            Ok(())
        }),
    );
    fake.add(
        window(1, "Notes", true),
        vec![
            RawNode {
                can_invoke: true,
                ..node(CT_BUTTON, "Save", 1)
            },
            node(CT_TEXT, "Plain", 1),
            node(CT_TEXT, "Ready", 1),
        ],
    );
    let d = fake.desktop();
    let plain = ref_of(&d, "Plain");
    let save = ref_of(&d, "Save");
    let out = d.act(
        &[
            Step::Click {
                target: Target::Point { x: 5, y: 5 },
                button: MouseButton::Left,
                count: 1,
            },
            Step::Click {
                target: Target::Ref(plain.clone()),
                button: MouseButton::Left,
                count: 1,
            },
            Step::Type {
                text: "hi".into(),
                into: None,
            },
            Step::Type {
                text: "hi".into(),
                into: Some(plain.clone()),
            },
            Step::Key {
                chord: "enter".into(),
            },
            Step::Scroll {
                target: Target::Ref(plain),
                dx: 0,
                dy: 1,
            },
            Step::Focus {
                window: WindowSel::Id(1),
            },
            // The accessibility routes still work.
            Step::Invoke {
                target: save.clone(),
            },
            Step::Click {
                target: Target::Ref(save),
                button: MouseButton::Left,
                count: 1,
            },
        ],
        false,
    );
    for r in &out[..7] {
        assert_eq!(
            (r.effect, r.error),
            (Effect::Refused, Some(ErrorCode::Unsupported)),
            "{r:?}"
        );
        assert_eq!(r.route, "none");
        assert!(
            r.detail.contains("portal") && r.detail.contains("not built"),
            "{}",
            r.detail
        );
    }
    assert_eq!(
        (out[7].effect, out[7].route.as_str()),
        (Effect::Confirmed, "pattern")
    );
    assert_eq!(out[8].route, "pattern");
    assert!(fake.state().inputs.is_empty());
}

#[test]
fn a_set_is_judged_by_its_own_control_not_by_what_else_changed() {
    // The list ignores the text, and a price changes in the meantime.
    let fake = Fake::new(
        full(),
        Box::new(|s, _, _| {
            s.node_mut(1, "Price").value = Some("2".into());
            Ok(())
        }),
    );
    fake.add(
        window(1, "Shop", true),
        vec![
            RawNode {
                can_set: true,
                value: Some("Small".into()),
                ..node(CT_COMBOBOX, "Size", 1)
            },
            RawNode {
                value: Some("1".into()),
                ..node(CT_TEXT, "Price", 1)
            },
        ],
    );
    let d = fake.desktop();
    let out = d.act(
        &[Step::Set {
            target: ref_of(&d, "Size"),
            text: "Large".into(),
        }],
        true,
    );
    assert!(!out[0].changes.is_empty(), "the price changed: {out:?}");
    assert_eq!(out[0].effect, Effect::NoChange);
    assert_eq!(
        out[0].detail,
        "the value is still \"Small\"; expand it and select an item, or click it and type"
    );
}

#[test]
fn text_for_a_password_field_never_shows_in_a_result() {
    let fake = editor();
    let d = fake.desktop();
    let secret = ref_of(&d, "Secret");
    let name = ref_of(&d, "Name");
    let out = d.act(
        &[
            Step::Set {
                target: secret.clone(),
                text: "hunter2".into(),
            },
            Step::Type {
                text: "hunter2".into(),
                into: Some(secret.clone()),
            },
            // Nobody can say what has focus: the text is hidden to be safe.
            Step::Type {
                text: "hunter2".into(),
                into: None,
            },
            Step::Set {
                target: name.clone(),
                text: "Ada".into(),
            },
        ],
        false,
    );
    assert_eq!(out[0].step, format!("set {secret} <7 chars>"));
    assert_eq!(out[1].step, format!("type <7 chars> into {secret}"));
    assert_eq!(out[2].step, "type <7 chars>");
    assert_eq!(out[3].step, format!("set {name} \"Ada\""));
    // A password's value is not read, so the effect cannot be seen.
    assert_eq!(out[0].effect, Effect::Unverified);
    assert_eq!(out[3].effect, Effect::Confirmed);
    assert!(!format!("{out:?}").contains("hunter2"));
    // The model never held a value for it either.
    let snap = d.see(&WindowSel::Focused, &see_all()).unwrap();
    let field = snap.elements.iter().find(|e| e.name == "Secret").unwrap();
    assert!(field.password);
    assert_eq!(field.value, None);
}

#[test]
fn stop_refuses_every_step_and_keeps_its_first_reason() {
    let fake = editor();
    let d = fake.desktop();
    let save = ref_of(&d, "Save");
    d.stop("the person said stop");
    d.stop("again");
    let out = d.act(
        &[Step::Invoke { target: save }, Step::Wait { ms: 10 }],
        false,
    );
    for r in &out {
        assert_eq!(
            (r.effect, r.error),
            (Effect::Refused, Some(ErrorCode::Stopped))
        );
    }
    let status = d.status();
    assert_eq!(status.state, RunState::Stopped);
    assert_eq!(status.reason.as_deref(), Some("the person said stop"));
    assert!(fake.state().ops.is_empty());
}

#[test]
fn the_persons_own_input_pauses_input_steps_but_not_reading() {
    let fake = editor();
    let d = fake.desktop();
    fake.hub.guard.note_user_input();
    assert_eq!(d.status().state, RunState::Paused);
    assert!(d.see(&WindowSel::Focused, &see_all()).is_ok());
    let started = std::time::Instant::now();
    let out = d.act(
        &[Step::Key {
            chord: "enter".into(),
        }],
        true,
    );
    assert_eq!(
        (out[0].effect, out[0].error),
        (Effect::Refused, Some(ErrorCode::Paused))
    );
    assert!(
        started.elapsed() >= Duration::from_millis(2500),
        "the step waits a while for the person to finish"
    );
    assert!(fake.state().inputs.is_empty());
}

#[test]
fn after_a_failed_step_the_rest_are_skipped_when_asked() {
    let fake = editor();
    let d = fake.desktop();
    let save = ref_of(&d, "Save");
    let out = d.act(
        &[
            Step::Invoke {
                target: "e9999".into(),
            },
            Step::Invoke {
                target: save.clone(),
            },
        ],
        true,
    );
    assert_eq!(
        (out[0].effect, out[0].error),
        (Effect::Failed, Some(ErrorCode::NotFound))
    );
    assert_eq!(out[1].effect, Effect::Skipped);
    let out = d.act(
        &[
            Step::Invoke {
                target: "nonsense".into(),
            },
            Step::Invoke { target: save },
        ],
        false,
    );
    assert_eq!(
        (out[0].effect, out[0].error),
        (Effect::Refused, Some(ErrorCode::Invalid))
    );
    assert_eq!(out[1].effect, Effect::Confirmed);

    let many: Vec<Step> = (0..40).map(|_| Step::Wait { ms: 1 }).collect();
    let out = d.act(&many, false);
    assert!(out.iter().all(|r| r.error == Some(ErrorCode::Invalid)));
}

#[test]
fn a_ref_goes_stale_when_its_element_or_window_goes() {
    let fake = editor();
    let d = fake.desktop();
    let save = ref_of(&d, "Save");
    {
        let mut s = fake.state();
        let at = s.trees[&1].iter().position(|n| n.name == "Save").unwrap();
        s.trees.get_mut(&1).unwrap().remove(at);
        s.paths.get_mut(&1).unwrap().remove(at);
    }
    fake.hub.mark(1);
    let _ = d.see(&WindowSel::Focused, &see_all()).unwrap();
    let out = d.act(&[Step::Invoke { target: save }], true);
    assert_eq!(
        (out[0].effect, out[0].error),
        (Effect::Failed, Some(ErrorCode::StaleRef))
    );

    // The window closes: every ref of it is stale and the timeline says so.
    let name = ref_of(&d, "Name");
    let seq = d.status().seq;
    fake.state().windows.clear();
    fake.hub.windows_dirty();
    let waited = d
        .wait(
            seq,
            &WaitUntil::Window {
                title_contains: "Notes".into(),
                present: false,
            },
            2000,
        )
        .unwrap();
    assert!(waited.met);
    assert!(d
        .changes_since(seq)
        .0
        .iter()
        .any(|c| matches!(c.kind, ChangeKind::WindowClosed { .. })));
    let out = d.act(&[Step::Invoke { target: name }], true);
    assert_eq!(out[0].error, Some(ErrorCode::StaleRef));
}

#[test]
fn a_signal_makes_the_engine_read_again_and_the_diff_enters_the_timeline() {
    let fake = editor();
    let d = fake.desktop();
    let _ = d.see(&WindowSel::Focused, &see_all()).unwrap();
    let seq = d.status().seq;
    let reads = fake.state().reads;
    fake.state().node_mut(1, "Ready").value = Some("working".into());
    // An event carries no content: it only says "window 1 changed".
    fake.hub.mark(1);
    let waited = d.wait(seq, &WaitUntil::AnyChange, 2000).unwrap();
    assert!(waited.met);
    assert!(waited
        .changes
        .iter()
        .any(|c| matches!(&c.kind, ChangeKind::ElementChanged { to, .. } if to == "working")));
    assert!(fake.state().reads > reads);
}

#[test]
fn a_change_with_no_event_is_found_while_somebody_waits() {
    let fake = editor();
    let d = fake.desktop();
    let _ = d.see(&WindowSel::Focused, &see_all()).unwrap();
    let late = Arc::clone(&fake);
    let worker = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(150));
        late.state().node_mut(1, "Ready").value = Some("done at last".into());
    });
    let until = WaitUntil::Text {
        contains: "DONE AT".into(),
        window: WindowSel::Focused,
    };
    let waited = d.wait(d.status().seq, &until, 5000).unwrap();
    worker.join().unwrap();
    assert!(waited.met);
    let bad = d.wait(
        0,
        &WaitUntil::Text {
            contains: String::new(),
            window: WindowSel::Focused,
        },
        10,
    );
    assert_eq!(bad.unwrap_err().code, ErrorCode::Invalid);
}

#[test]
fn window_events_and_lists_feed_the_timeline() {
    let fake = editor();
    fake.add(window(2, "Terminal", false), vec![]);
    let d = fake.desktop();
    let seq = d.status().seq;

    // An event about a known window enters at once.
    fake.hub.window_event(2, WindowEvent::Activated);
    let (changes, _) = d.changes_since(seq);
    assert!(
        matches!(&changes[0].kind, ChangeKind::WindowFocused { title, .. } if title == "Terminal")
    );

    // A new window is found by the list that the event asks for.
    let seq = d.status().seq;
    fake.state().windows.push(window(3, "Save As", false));
    fake.hub.windows_dirty();
    let waited = d
        .wait(
            seq,
            &WaitUntil::Window {
                title_contains: "save as".into(),
                present: true,
            },
            2000,
        )
        .unwrap();
    assert!(waited.met);
    let waited = d.wait(seq, &WaitUntil::AnyChange, 2000).unwrap();
    assert!(waited
        .changes
        .iter()
        .any(|c| matches!(&c.kind, ChangeKind::WindowOpened { title, .. } if title == "Save As")));
    assert_eq!(d.windows().unwrap().len(), 3);
}

#[test]
fn open_goes_to_the_opener_and_waits_for_a_window() {
    let fake = editor();
    fake.state().open_brings = Some(window(5, "example.org", false));
    let d = fake.desktop();
    let out = d.act(
        &[Step::Open {
            target: "https://example.org".into(),
        }],
        true,
    );
    assert_eq!(
        (out[0].effect, out[0].route.as_str()),
        (Effect::Confirmed, "shell"),
        "{:?}",
        out[0]
    );
    assert_eq!(fake.state().opened, vec!["https://example.org"]);
    assert!(out[0]
        .changes
        .iter()
        .any(|c| matches!(c.kind, ChangeKind::WindowOpened { .. })));
}

#[test]
fn open_refuses_scripts_network_paths_and_other_schemes_before_the_opener() {
    let fake = editor();
    let d = fake.desktop();
    for target in [
        "/home/me/app.desktop",
        "file:///tmp/run.sh",
        "//server/share",
        "smb://server/share",
    ] {
        let out = d.act(
            &[Step::Open {
                target: target.into(),
            }],
            true,
        );
        assert_eq!(
            (out[0].effect, out[0].error),
            (Effect::Refused, Some(ErrorCode::Refused)),
            "{target}: {:?}",
            out[0]
        );
    }
    let out = d.act(
        &[Step::Open {
            target: "--help".into(),
        }],
        true,
    );
    assert_eq!(
        (out[0].effect, out[0].error),
        (Effect::Refused, Some(ErrorCode::Invalid)),
        "{:?}",
        out[0]
    );
    assert!(fake.state().opened.is_empty());
}

#[test]
fn find_searches_every_window() {
    let fake = editor();
    fake.add(
        window(2, "Other", false),
        vec![RawNode {
            can_invoke: true,
            ..node(CT_BUTTON, "Save all", 1)
        }],
    );
    let d = fake.desktop();
    let hits = d
        .find(
            &Query {
                text: "save".into(),
                role: Some("button".into()),
                window: WindowSel::All,
            },
            10,
        )
        .unwrap();
    assert_eq!(
        hits.iter()
            .map(|h| (h.window.id, h.element.name.as_str()))
            .collect::<Vec<_>>(),
        vec![(1, "Save"), (2, "Save all")]
    );
    let one = d
        .find(
            &Query {
                text: "save".into(),
                role: None,
                window: WindowSel::Title("other".into()),
            },
            10,
        )
        .unwrap();
    assert_eq!(one.len(), 1);
    let missing = d.find(
        &Query {
            text: "x".into(),
            role: None,
            window: WindowSel::Title("nope".into()),
        },
        10,
    );
    assert_eq!(missing.unwrap_err().code, ErrorCode::NotFound);
}

#[test]
fn look_captures_where_the_session_allows_it() {
    let fake = editor();
    let d = fake.desktop();
    let look = d
        .look(&LookTarget::Region(Rect::new(-10, 10, 60, 40)), 0)
        .unwrap();
    assert_eq!(look.rect, Rect::new(0, 10, 50, 40));
    assert_eq!((look.width, look.height), (50, 40));
    assert_eq!(&look.png[1..4], b"PNG");
    assert_eq!(look.colors[0].hex, "#204080");
    assert_eq!(
        d.look(&LookTarget::Window(WindowSel::Focused), 100)
            .unwrap()
            .width,
        100
    );
    let save = ref_of(&d, "Save");
    assert_eq!(
        d.look(&LookTarget::Element(save), 0).unwrap().rect,
        Rect::new(20, 20, 80, 30)
    );
    assert_eq!(
        d.look(&LookTarget::Region(Rect::new(5000, 0, 10, 10)), 0)
            .unwrap_err()
            .code,
        ErrorCode::Invalid
    );

    let wl = Fake::quiet(wayland());
    wl.add(window(1, "Notes", true), vec![]);
    let err = wl.desktop().look(&LookTarget::Screen, 0).unwrap_err();
    assert_eq!(err.code, ErrorCode::Unsupported);
    assert!(err.message.contains("portal"));
}

#[test]
fn errors_from_the_system_reach_the_caller_as_they_are() {
    let fake = editor();
    let d = fake.desktop();
    fake.state().read_error = Some(Error::timeout("the app did not answer within 1500 ms"));
    assert_eq!(
        d.see(&WindowSel::Focused, &see_all()).unwrap_err().code,
        ErrorCode::Timeout
    );
    fake.state().read_error = None;

    // The accessibility switch is off: every call that needs it says so.
    fake.state().list_error = Some(Error::new(ErrorCode::NoAccess, "turn accessibility on"));
    fake.hub.windows_dirty();
    assert_eq!(d.windows().unwrap_err().code, ErrorCode::NoAccess);
    assert_eq!(
        d.see(&WindowSel::Focused, &see_all()).unwrap_err().code,
        ErrorCode::NoAccess
    );
    assert_eq!(
        d.find(
            &Query {
                text: "x".into(),
                role: None,
                window: WindowSel::All
            },
            5
        )
        .unwrap_err()
        .code,
        ErrorCode::NoAccess
    );
    // It comes back without a restart once the switch is on.
    fake.state().list_error = None;
    assert!(d.see(&WindowSel::Focused, &see_all()).is_ok());
}
