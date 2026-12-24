//! JSON arguments into core types: window selectors, targets, steps and wait
//! conditions. Pure; no desktop needed.
//!
//! A mistake is an [`ArgError`]: it names the field and carries one correct
//! example, so the model that made the call can fix it in one try.

use deskhawk_core::menu::MAX_LEVELS;
use deskhawk_core::place::{Arrange, MAX_COORDINATE, NEEDS_MS};
use deskhawk_core::{
    LookTarget, MouseButton, Query, Rect, Step, Target, WaitUntil, WindowInfo, WindowSel,
    MAX_DRAG_MS, MAX_DRAG_VIA, MAX_HOLD_MS, MAX_PASTE_CHARS, MAX_PASTE_MS, MAX_STEPS,
    MAX_TYPE_CHARS, MAX_WAIT_MS, MIN_HOLD_MS,
};
use serde_json::{Map, Value};

use crate::format::plain;

/// Roles a backend may report; `role` arguments must be one of these.
pub const ROLES: &[&str] = &[
    "button",
    "checkbox",
    "combobox",
    "edit",
    "link",
    "image",
    "list",
    "listitem",
    "menu",
    "menubar",
    "menuitem",
    "progressbar",
    "radiobutton",
    "scrollbar",
    "slider",
    "spinner",
    "statusbar",
    "tab",
    "tabitem",
    "text",
    "toolbar",
    "tooltip",
    "tree",
    "treeitem",
    "group",
    "document",
    "pane",
    "window",
    "table",
    "header",
    "headeritem",
    "dataitem",
    "datagrid",
    "splitbutton",
    "titlebar",
    "separator",
    "thumb",
    "custom",
];

/// Longest `quiet_ms`. A quiet wait cannot be cut into slices shorter than
/// itself, so this also bounds how long a cancelled quiet wait may linger.
pub const MAX_QUIET_MS: u64 = 10_000;
/// `timeout_ms` of a `wait_for` step when none is given.
pub const DEFAULT_WAIT_FOR_MS: u64 = 5_000;

/// Why a `type` step longer than [`MAX_TYPE_CHARS`] is refused.
const TYPE_TOO_LONG: &str = "text is longer than 10000 characters; send it in several steps";
/// Why a `paste` step longer than [`MAX_PASTE_CHARS`] is refused.
const PASTE_TOO_LONG: &str = "text is longer than 100000 characters; send it in several steps";

/// Check steps that did not come through [`step`] (the engine's own door
/// takes them as core types): every `type` text must be at most
/// [`MAX_TYPE_CHARS`] characters, and every `paste` text at most
/// [`MAX_PASTE_CHARS`]. The error is the message to return.
pub fn check_type_lengths(steps: &[Step]) -> Result<(), String> {
    let too_long = steps.iter().any(|s| match s {
        Step::Type { text, .. } => text.chars().count() > MAX_TYPE_CHARS,
        _ => false,
    });
    if too_long {
        Err(format!("type: {TYPE_TOO_LONG}"))
    } else if steps
        .iter()
        .any(|s| matches!(s, Step::Paste { text, .. } if text.chars().count() > MAX_PASTE_CHARS))
    {
        Err(format!("paste: {PASTE_TOO_LONG}"))
    } else {
        Ok(())
    }
}

/// In a call that holds something down or pastes, its holds, its drags, its
/// pastes and its waits together stay within [`MAX_WAIT_MS`], each counted
/// with the longest it may take. In a call without a `hold`, a `drag` or a
/// `paste` every wait has that time for itself. The error is the message to
/// return.
///
/// A window or menu step makes them count together too. What it takes itself
/// is known only once it is done: see `place::fits_in_call` in the core. But
/// a `wait` always lasts its whole time, so one that comes after too much of
/// them would never start, and that is said before anything runs.
pub fn check_time(steps: &[Step]) -> Result<(), String> {
    let mut held = false;
    let mut most: u64 = 0;
    let mut waited: u64 = 0;
    for step in steps {
        let waits = matches!(step, Step::Wait { .. } | Step::WaitFor { .. });
        let longest = match step {
            Step::Hold { ms, .. } => (*ms).min(MAX_HOLD_MS),
            Step::Drag { .. } => MAX_DRAG_MS,
            Step::Paste { .. } => MAX_PASTE_MS,
            Step::Wait { ms } | Step::WaitFor { timeout_ms: ms, .. } => (*ms).min(MAX_WAIT_MS),
            Step::Arrange { .. } | Step::Menu { .. } if waited > MAX_WAIT_MS - NEEDS_MS => {
                return Err(format!(
                    "a window or menu step does not start later than {} ms after its act began, and the waits before this one take {waited}; send it, and those after it, in another call",
                    MAX_WAIT_MS - NEEDS_MS
                ));
            }
            Step::Arrange { .. } | Step::Menu { .. } => 0,
            _ => continue,
        };
        if matches!(step, Step::Wait { .. }) {
            waited += longest;
        }
        held |= !waits;
        most += longest;
    }
    if held && most > MAX_WAIT_MS {
        return Err(format!(
            "the holds, drags, pastes and waits of one act may take {MAX_WAIT_MS} ms together (a drag counts as {MAX_DRAG_MS}, a paste as {MAX_PASTE_MS}), not {most}; send them in several calls"
        ));
    }
    Ok(())
}

/// The name of every kind of step, which is also its field.
pub(crate) const VERBS: &[&str] = &[
    "click", "invoke", "set", "type", "key", "hover", "drag", "hold", "scroll", "toggle", "select",
    "expand", "collapse", "focus", "open", "wait", "wait_for", "paste", "resize", "move",
    "maximize", "minimize", "restore", "menu",
];

/// A malformed argument: which field, what is wrong, and one correct example.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ArgError {
    pub field: String,
    pub problem: String,
    pub example: String,
}

impl ArgError {
    pub fn new(
        field: impl Into<String>,
        problem: impl Into<String>,
        example: impl Into<String>,
    ) -> Self {
        Self {
            field: field.into(),
            problem: problem.into(),
            example: example.into(),
        }
    }

    pub fn message(&self) -> String {
        format!(
            "{}: {}. Example: {}",
            self.field, self.problem, self.example
        )
    }
}

type Parsed<T> = Result<T, ArgError>;

/// The JSON type of a value, for error messages. The value itself is never
/// echoed.
pub fn kind(v: &Value) -> &'static str {
    match v {
        Value::Null => "null",
        Value::Bool(_) => "a boolean",
        Value::Number(_) => "a number",
        Value::String(_) => "a string",
        Value::Array(_) => "an array",
        Value::Object(_) => "an object",
    }
}

/// An optional argument: absent and `null` are the same.
pub fn opt<'a>(map: &'a Map<String, Value>, key: &str) -> Option<&'a Value> {
    map.get(key).filter(|v| !v.is_null())
}

/// Whole numbers, also when written as `3.0`.
pub fn as_int(v: &Value) -> Option<i64> {
    if let Some(i) = v.as_i64() {
        return Some(i);
    }
    if v.as_u64().is_some() {
        return None; // above i64::MAX
    }
    let f = v.as_f64()?;
    (f.fract() == 0.0 && f.abs() < 9.0e15).then_some(f as i64)
}

pub fn int_in(v: &Value, field: &str, min: i64, max: i64, example: &str) -> Parsed<i64> {
    match as_int(v) {
        Some(n) if n >= min && n <= max => Ok(n),
        Some(n) => Err(ArgError::new(
            field,
            format!("must be between {min} and {max}, got {n}"),
            example,
        )),
        None => Err(ArgError::new(
            field,
            format!(
                "must be a whole number between {min} and {max}, got {}",
                kind(v)
            ),
            example,
        )),
    }
}

pub fn boolean(v: &Value, field: &str, example: &str) -> Parsed<bool> {
    v.as_bool().ok_or_else(|| {
        ArgError::new(
            field,
            format!("must be true or false, got {}", kind(v)),
            example,
        )
    })
}

pub fn string<'a>(v: &'a Value, field: &str, example: &str) -> Parsed<&'a str> {
    v.as_str()
        .ok_or_else(|| ArgError::new(field, format!("must be a string, got {}", kind(v)), example))
}

/// Refuse keys the form does not have, so a misspelt field is not silently
/// ignored.
pub fn only_keys(
    map: &Map<String, Value>,
    at: &str,
    what: &str,
    allowed: &[&str],
    example: &str,
) -> Parsed<()> {
    match map.keys().find(|k| !allowed.contains(&k.as_str())) {
        None => Ok(()),
        Some(key) => {
            // The caller chose the name, and the reply repeats it.
            let key = plain(key, 80);
            let field = if at.is_empty() {
                key
            } else {
                format!("{at}.{key}")
            };
            Err(ArgError::new(
                field,
                if allowed.is_empty() {
                    format!("is not a field of {what}; it takes none")
                } else {
                    format!("is not a field of {what}; it takes: {}", allowed.join(", "))
                },
                example,
            ))
        }
    }
}

/// `"focused"`, `"*"` (when `allow_all`), a number or a hex string such as
/// `"0x2a0f1c"` for an id, any other string for a title match.
pub fn window_sel(v: &Value, field: &str, allow_all: bool, example: &str) -> Parsed<WindowSel> {
    match v {
        Value::String(s) => {
            let t = s.trim();
            if t.is_empty() {
                return Err(ArgError::new(field, "must not be empty", example));
            }
            if t == "focused" {
                return Ok(WindowSel::Focused);
            }
            if t == "*" {
                return if allow_all {
                    Ok(WindowSel::All)
                } else {
                    Err(ArgError::new(
                        field,
                        "must name one window here, \"*\" is not allowed",
                        example,
                    ))
                };
            }
            let hex = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X"));
            if let Some(digits) = hex {
                if !digits.is_empty()
                    && digits.len() <= 16
                    && digits.bytes().all(|b| b.is_ascii_hexdigit())
                {
                    if let Ok(id) = u64::from_str_radix(digits, 16) {
                        return Ok(WindowSel::Id(id));
                    }
                }
            }
            Ok(WindowSel::Title(t.to_string()))
        }
        Value::Number(n) => match n
            .as_u64()
            .or_else(|| as_int(v).and_then(|i| u64::try_from(i).ok()))
        {
            Some(id) => Ok(WindowSel::Id(id)),
            None => Err(ArgError::new(
                field,
                "a window id must be a whole number that is not negative",
                example,
            )),
        },
        other => Err(ArgError::new(
            field,
            format!(
                "must be \"focused\", a window id such as \"0x2a0f1c\" or part of a title, got {}",
                kind(other)
            ),
            example,
        )),
    }
}

/// Does the selector pick this window? A title selector picks a window whose
/// title contains its text, case ignored.
pub fn picks(sel: &WindowSel, w: &WindowInfo) -> bool {
    match sel {
        WindowSel::Focused => w.focused,
        WindowSel::Id(id) => w.id == *id,
        WindowSel::Title(t) => title_has(&w.title, t),
        WindowSel::All => true,
    }
}

/// Does `title` contain `part`, case ignored?
pub fn title_has(title: &str, part: &str) -> bool {
    title.to_lowercase().contains(&part.to_lowercase())
}

/// Refs are letters followed by digits, such as `e12`.
pub fn is_ref(s: &str) -> bool {
    let letters = s.bytes().take_while(|b| b.is_ascii_alphabetic()).count();
    letters >= 1
        && letters < s.len()
        && s.len() <= 24
        && s.as_bytes()[letters..].iter().all(|b| b.is_ascii_digit())
}

pub fn element_ref(v: &Value, field: &str, example: &str) -> Parsed<String> {
    match v.as_str().map(str::trim) {
        Some(s) if is_ref(s) => Ok(s.to_string()),
        Some(_) => Err(ArgError::new(
            field,
            "is not a ref; refs look like \"e12\" and come from see or find",
            example,
        )),
        None => Err(ArgError::new(
            field,
            format!(
                "must be a ref string such as \"e12\" from see or find, got {}",
                kind(v)
            ),
            example,
        )),
    }
}

fn point(map: &Map<String, Value>, field: &str, example: &str) -> Parsed<Target> {
    only_keys(map, field, "a point", &["x", "y"], example)?;
    let coord = |key: &str| -> Parsed<i32> {
        let v = map.get(key).ok_or_else(|| {
            ArgError::new(
                format!("{field}.{key}"),
                "is missing; a point needs x and y",
                example,
            )
        })?;
        int_in(v, &format!("{field}.{key}"), -1_000_000, 1_000_000, example).map(|n| n as i32)
    };
    Ok(Target::Point {
        x: coord("x")?,
        y: coord("y")?,
    })
}

/// A ref string or a point `{"x":10,"y":20}`. Clients that only pass strings
/// may write the point as `"10,20"` or as the JSON object in a string.
pub fn target(v: &Value, field: &str, example: &str) -> Parsed<Target> {
    match v {
        Value::String(s) => {
            let t = s.trim();
            if is_ref(t) {
                return Ok(Target::Ref(t.to_string()));
            }
            if let Some((x, y)) = t.split_once(',') {
                if let (Ok(x), Ok(y)) = (x.trim().parse::<i32>(), y.trim().parse::<i32>()) {
                    return Ok(Target::Point { x, y });
                }
            }
            if t.starts_with('{') {
                if let Ok(Value::Object(map)) = serde_json::from_str::<Value>(t) {
                    return point(&map, field, example);
                }
            }
            Err(ArgError::new(
                field,
                "is not a ref; refs look like \"e12\" and come from see or find (or give a point {\"x\":10,\"y\":20})",
                example,
            ))
        }
        Value::Object(map) => point(map, field, example),
        other => Err(ArgError::new(
            field,
            format!(
                "must be a ref such as \"e12\" or a point {{\"x\":10,\"y\":20}}, got {}",
                kind(other)
            ),
            example,
        )),
    }
}

/// The points a drag passes on its way.
fn via(v: &Value, field: &str, example: &str) -> Parsed<Vec<(i32, i32)>> {
    let list = v.as_array().filter(|list| list.len() <= MAX_DRAG_VIA);
    let list = list.ok_or_else(|| {
        let got = v.as_array().map_or(kind(v).into(), |l| l.len().to_string());
        ArgError::new(
            field,
            format!("must be a list of at most {MAX_DRAG_VIA} points, got {got}"),
            example,
        )
    })?;
    let point = |(i, v): (usize, &Value)| {
        let field = format!("{field}[{i}]");
        match target(v, &field, example)? {
            Target::Point { x, y } => Ok((x, y)),
            Target::Ref(_) => Err(ArgError::new(field, "must be a point, not a ref", example)),
        }
    };
    list.iter().enumerate().map(point).collect()
}

/// A key or a chord. What it names is for the engine to read.
fn chord(v: &Value, field: &str, example: &str) -> Parsed<String> {
    let chord = string(v, field, example)?.trim();
    if chord.is_empty() {
        return Err(ArgError::new(field, "must name a key or chord", example));
    }
    Ok(chord.to_string())
}

pub fn role(v: &Value, field: &str, example: &str) -> Parsed<String> {
    let s = string(v, field, example)?.trim().to_ascii_lowercase();
    if ROLES.contains(&s.as_str()) {
        Ok(s)
    } else {
        Err(ArgError::new(
            field,
            "is not a known role; common roles: button, edit, checkbox, combobox, link, listitem, menuitem, tabitem, text",
            example,
        ))
    }
}

/// What `wait` and `wait_for` block on.
pub fn until(v: &Value, field: &str) -> Parsed<WaitUntil> {
    const ANY: &str = r#"{"element":"Save","role":"button"}"#;
    let map = v.as_object().ok_or_else(|| {
        ArgError::new(
            field,
            format!(
                "must be an object with one of change, quiet_ms, element, text or window, got {}",
                kind(v)
            ),
            ANY,
        )
    })?;
    let present: Vec<&str> = ["change", "quiet_ms", "element", "text"]
        .into_iter()
        .filter(|k| map.contains_key(*k))
        .collect();
    if present.len() > 1 {
        return Err(ArgError::new(
            field,
            format!(
                "has both {} and {}; give one condition",
                present[0], present[1]
            ),
            ANY,
        ));
    }
    match present.first().copied() {
        Some("change") => {
            const EX: &str = r#"{"change":true}"#;
            only_keys(map, field, "a change condition", &["change"], EX)?;
            if map["change"].as_bool() == Some(true) {
                Ok(WaitUntil::AnyChange)
            } else {
                Err(ArgError::new(format!("{field}.change"), "must be true", EX))
            }
        }
        Some("quiet_ms") => {
            const EX: &str = r#"{"quiet_ms":300}"#;
            only_keys(map, field, "a quiet condition", &["quiet_ms"], EX)?;
            let ms = int_in(
                &map["quiet_ms"],
                &format!("{field}.quiet_ms"),
                1,
                MAX_QUIET_MS as i64,
                EX,
            )?;
            Ok(WaitUntil::Quiet { ms: ms as u64 })
        }
        Some("element") => {
            const EX: &str = r#"{"element":"Save","role":"button","present":true}"#;
            only_keys(
                map,
                field,
                "an element condition",
                &["element", "role", "present", "window"],
                EX,
            )?;
            let text = string(&map["element"], &format!("{field}.element"), EX)?.to_string();
            let role = match opt(map, "role") {
                Some(r) => Some(role(r, &format!("{field}.role"), EX)?),
                None => None,
            };
            if text.trim().is_empty() && role.is_none() {
                return Err(ArgError::new(
                    format!("{field}.element"),
                    "must not be empty unless a role is given",
                    EX,
                ));
            }
            let present = match opt(map, "present") {
                Some(p) => boolean(p, &format!("{field}.present"), EX)?,
                None => true,
            };
            let window = match opt(map, "window") {
                Some(w) => window_sel(w, &format!("{field}.window"), true, EX)?,
                None => WindowSel::Focused,
            };
            Ok(WaitUntil::Element {
                query: Query { text, role, window },
                present,
            })
        }
        Some("text") => {
            const EX: &str = r#"{"text":"Saved"}"#;
            only_keys(map, field, "a text condition", &["text", "window"], EX)?;
            let contains = string(&map["text"], &format!("{field}.text"), EX)?.to_string();
            if contains.is_empty() {
                return Err(ArgError::new(
                    format!("{field}.text"),
                    "must not be empty",
                    EX,
                ));
            }
            let window = match opt(map, "window") {
                Some(w) => window_sel(w, &format!("{field}.window"), true, EX)?,
                None => WindowSel::Focused,
            };
            Ok(WaitUntil::Text { contains, window })
        }
        _ => {
            const EX: &str = r#"{"window":"Save As","present":true}"#;
            let Some(title) = map.get("window") else {
                return Err(ArgError::new(
                    field,
                    "needs one of change, quiet_ms, element, text or window",
                    ANY,
                ));
            };
            only_keys(map, field, "a window condition", &["window", "present"], EX)?;
            let title = title
                .as_str()
                .map(str::trim)
                .filter(|t| !t.is_empty())
                .ok_or_else(|| {
                    ArgError::new(
                        format!("{field}.window"),
                        "must be part of the window's title, as text",
                        EX,
                    )
                })?;
            let present = match opt(map, "present") {
                Some(p) => boolean(p, &format!("{field}.present"), EX)?,
                None => true,
            };
            Ok(WaitUntil::Window {
                title_contains: title.to_string(),
                present,
            })
        }
    }
}

/// One step object into a [`Step`]. `index` counts from 0 and only shapes the
/// field path in errors.
pub fn step(v: &Value, index: usize) -> Parsed<Step> {
    let at = format!("steps[{index}]");
    let map = v.as_object().ok_or_else(|| {
        ArgError::new(
            &at,
            format!("must be an object with one action, got {}", kind(v)),
            r#"{"invoke":"e3"}"#,
        )
    })?;
    let verbs: Vec<&str> = VERBS
        .iter()
        .copied()
        .filter(|k| map.contains_key(*k))
        .collect();
    let verb = match verbs.as_slice() {
        [one] => *one,
        [] => {
            return Err(ArgError::new(
                &at,
                format!("has no action; give one of: {}", VERBS.join(", ")),
                r#"{"invoke":"e3"}"#,
            ))
        }
        [a, b, ..] => {
            return Err(ArgError::new(
                &at,
                format!("has two actions ({a} and {b}); use one action per step"),
                r#"{"invoke":"e3"}"#,
            ))
        }
    };
    let field = format!("{at}.{verb}");
    let val = &map[verb];
    let keys = |allowed: &[&str], example: &str| {
        only_keys(map, &at, &format!("a {verb} step"), allowed, example)
    };
    match verb {
        "click" => {
            const EX: &str = r#"{"click":"e12"}"#;
            keys(&["click", "button", "count", "with"], EX)?;
            let target = target(val, &field, EX)?;
            let button = match opt(map, "button") {
                None => MouseButton::Left,
                Some(b) => match b.as_str() {
                    Some("left") => MouseButton::Left,
                    Some("right") => MouseButton::Right,
                    Some("middle") => MouseButton::Middle,
                    _ => {
                        return Err(ArgError::new(
                            format!("{at}.button"),
                            "must be \"left\", \"right\" or \"middle\"",
                            r#"{"click":"e12","button":"right"}"#,
                        ))
                    }
                },
            };
            let count = match opt(map, "count") {
                None => 1,
                Some(c) => int_in(
                    c,
                    &format!("{at}.count"),
                    1,
                    3,
                    r#"{"click":"e12","count":2}"#,
                )? as u8,
            };
            let with = match opt(map, "with") {
                None => String::new(),
                Some(w) => chord(w, &format!("{at}.with"), r#"{"click":"e12","with":"ctrl"}"#)?,
            };
            Ok(Step::Click {
                target,
                button,
                count,
                with,
            })
        }
        "hover" => {
            const EX: &str = r#"{"hover":"e12"}"#;
            keys(&["hover"], EX)?;
            Ok(Step::Hover {
                target: target(val, &field, EX)?,
            })
        }
        "drag" => {
            const EX: &str = r#"{"drag":"e3","to":"e9"}"#;
            keys(&["drag", "to", "via", "button"], EX)?;
            let from = target(val, &field, EX)?;
            let to = map.get("to").ok_or_else(|| {
                ArgError::new(
                    format!("{at}.to"),
                    "is missing; a drag needs the ref or the point where it ends",
                    EX,
                )
            })?;
            let to = target(to, &format!("{at}.to"), EX)?;
            let via = match opt(map, "via") {
                None => Vec::new(),
                Some(v) => via(
                    v,
                    &format!("{at}.via"),
                    r#"{"drag":"e3","to":"e9","via":[{"x":10,"y":20}]}"#,
                )?,
            };
            let button = match opt(map, "button").map(Value::as_str) {
                None | Some(Some("left")) => MouseButton::Left,
                Some(Some("right")) => MouseButton::Right,
                _ => {
                    return Err(ArgError::new(
                        format!("{at}.button"),
                        "must be \"left\" or \"right\"",
                        r#"{"drag":"e3","to":"e9","button":"right"}"#,
                    ))
                }
            };
            Ok(Step::Drag {
                from,
                to,
                via,
                button,
            })
        }
        "invoke" => {
            const EX: &str = r#"{"invoke":"e3"}"#;
            keys(&["invoke"], EX)?;
            Ok(Step::Invoke {
                target: element_ref(val, &field, EX)?,
            })
        }
        "set" => {
            const EX: &str = r#"{"set":"e5","text":"hello"}"#;
            keys(&["set", "text"], EX)?;
            let target = element_ref(val, &field, EX)?;
            let text = map.get("text").ok_or_else(|| {
                ArgError::new(
                    format!("{at}.text"),
                    "is missing; set needs the new text",
                    EX,
                )
            })?;
            Ok(Step::Set {
                target,
                text: string(text, &format!("{at}.text"), EX)?.to_string(),
            })
        }
        "type" => {
            const EX: &str = r#"{"type":"hello","into":"e5"}"#;
            keys(&["type", "into"], EX)?;
            let text = string(val, &field, EX)?;
            if text.is_empty() {
                return Err(ArgError::new(&field, "must not be empty", EX));
            }
            if text.chars().count() > MAX_TYPE_CHARS {
                return Err(ArgError::new(&field, TYPE_TOO_LONG, EX));
            }
            let into = match opt(map, "into") {
                Some(r) => Some(element_ref(r, &format!("{at}.into"), EX)?),
                None => None,
            };
            Ok(Step::Type {
                text: text.to_string(),
                into,
            })
        }
        "key" => {
            const EX: &str = r#"{"key":"ctrl+s"}"#;
            keys(&["key"], EX)?;
            Ok(Step::Key {
                chord: chord(val, &field, EX)?,
            })
        }
        "hold" => {
            const EX: &str = r#"{"hold":"space","ms":800}"#;
            keys(&["hold", "ms"], EX)?;
            let chord = chord(val, &field, EX)?;
            let ms = map.get("ms").ok_or_else(|| {
                ArgError::new(
                    format!("{at}.ms"),
                    "is missing; hold needs the time in milliseconds",
                    EX,
                )
            })?;
            let (min, max) = (MIN_HOLD_MS as i64, MAX_HOLD_MS as i64);
            let ms = int_in(ms, &format!("{at}.ms"), min, max, EX)? as u64;
            Ok(Step::Hold { chord, ms })
        }
        "scroll" => {
            const EX: &str = r#"{"scroll":"e9","dy":3}"#;
            keys(&["scroll", "dx", "dy"], EX)?;
            let target = target(val, &field, EX)?;
            let notches = |key: &str| -> Parsed<i32> {
                match opt(map, key) {
                    None => Ok(0),
                    Some(n) => int_in(n, &format!("{at}.{key}"), -100, 100, EX).map(|n| n as i32),
                }
            };
            let (dx, dy) = (notches("dx")?, notches("dy")?);
            if dx == 0 && dy == 0 {
                return Err(ArgError::new(
                    format!("{at}.dy"),
                    "scroll needs dy or dx in wheel notches; positive dy scrolls down",
                    EX,
                ));
            }
            Ok(Step::Scroll { target, dx, dy })
        }
        "toggle" => {
            const EX: &str = r#"{"toggle":"e4","to":true}"#;
            keys(&["toggle", "to"], EX)?;
            let target = element_ref(val, &field, EX)?;
            let to = match opt(map, "to") {
                Some(b) => Some(boolean(b, &format!("{at}.to"), EX)?),
                None => None,
            };
            Ok(Step::Toggle { target, to })
        }
        "select" => {
            const EX: &str = r#"{"select":"e7"}"#;
            keys(&["select"], EX)?;
            Ok(Step::Select {
                target: element_ref(val, &field, EX)?,
            })
        }
        "expand" => {
            const EX: &str = r#"{"expand":"e8"}"#;
            keys(&["expand"], EX)?;
            Ok(Step::Expand {
                target: element_ref(val, &field, EX)?,
                open: true,
            })
        }
        "collapse" => {
            const EX: &str = r#"{"collapse":"e8"}"#;
            keys(&["collapse"], EX)?;
            Ok(Step::Expand {
                target: element_ref(val, &field, EX)?,
                open: false,
            })
        }
        "focus" => {
            const EX: &str = r#"{"focus":"Save As"}"#;
            keys(&["focus"], EX)?;
            Ok(Step::Focus {
                window: window_sel(val, &field, false, EX)?,
            })
        }
        "resize" => {
            const EX: &str = r#"{"resize":"Save As","w":800,"h":600}"#;
            keys(&["resize", "w", "h"], EX)?;
            let window = window_sel(val, &field, false, EX)?;
            let size = |key: &str| number_of(map, &at, key, 1, "resize needs w and h", EX);
            let to = Arrange::Resize {
                w: size("w")?,
                h: size("h")?,
            };
            Ok(Step::Arrange { window, to })
        }
        "move" => {
            const EX: &str = r#"{"move":"Save As","x":100,"y":50}"#;
            keys(&["move", "x", "y"], EX)?;
            let window = window_sel(val, &field, false, EX)?;
            let corner =
                |key: &str| number_of(map, &at, key, -MAX_COORDINATE, "move needs x and y", EX);
            let to = Arrange::Move {
                x: corner("x")?,
                y: corner("y")?,
            };
            Ok(Step::Arrange { window, to })
        }
        "maximize" => {
            const EX: &str = r#"{"maximize":"Save As"}"#;
            keys(&["maximize"], EX)?;
            Ok(Step::Arrange {
                window: window_sel(val, &field, false, EX)?,
                to: Arrange::Maximize,
            })
        }
        "minimize" => {
            const EX: &str = r#"{"minimize":"Save As"}"#;
            keys(&["minimize"], EX)?;
            Ok(Step::Arrange {
                window: window_sel(val, &field, false, EX)?,
                to: Arrange::Minimize,
            })
        }
        "restore" => {
            const EX: &str = r#"{"restore":"Save As"}"#;
            keys(&["restore"], EX)?;
            Ok(Step::Arrange {
                window: window_sel(val, &field, false, EX)?,
                to: Arrange::Restore,
            })
        }
        "menu" => {
            const EX: &str = r#"{"menu":"Notepad","path":["File","Save As..."]}"#;
            keys(&["menu", "path"], EX)?;
            let window = window_sel(val, &field, false, EX)?;
            let path = menu_path(map.get("path"), &format!("{at}.path"), EX)?;
            Ok(Step::Menu { window, path })
        }
        "open" => {
            const EX: &str = r#"{"open":"notepad"}"#;
            keys(&["open"], EX)?;
            let what = string(val, &field, EX)?.trim();
            if what.is_empty() || what.chars().any(char::is_control) {
                return Err(ArgError::new(
                    &field,
                    "must name an app, a file or a URL, with no control characters",
                    EX,
                ));
            }
            Ok(Step::Open {
                target: what.to_string(),
            })
        }
        "wait" => {
            const EX: &str = r#"{"wait":500}"#;
            keys(&["wait"], EX)?;
            let ms = int_in(val, &field, 0, MAX_WAIT_MS as i64, EX)?;
            Ok(Step::Wait { ms: ms as u64 })
        }
        "paste" => {
            const EX: &str = r#"{"paste":"a long text","into":"e5"}"#;
            keys(&["paste", "into"], EX)?;
            let text = string(val, &field, EX)?;
            if text.is_empty() {
                return Err(ArgError::new(&field, "must not be empty", EX));
            }
            if text.chars().count() > MAX_PASTE_CHARS {
                return Err(ArgError::new(&field, PASTE_TOO_LONG, EX));
            }
            let into = match opt(map, "into") {
                Some(r) => Some(element_ref(r, &format!("{at}.into"), EX)?),
                None => None,
            };
            Ok(Step::Paste {
                text: text.to_string(),
                into,
            })
        }
        _ => {
            const EX: &str = r#"{"wait_for":{"text":"Saved"},"timeout_ms":5000}"#;
            keys(&["wait_for", "timeout_ms"], EX)?;
            let cond = until(val, &field)?;
            let timeout_ms = match opt(map, "timeout_ms") {
                None => DEFAULT_WAIT_FOR_MS,
                Some(t) => {
                    int_in(t, &format!("{at}.timeout_ms"), 0, MAX_WAIT_MS as i64, EX)? as u64
                }
            };
            Ok(Step::WaitFor {
                until: cond,
                timeout_ms,
            })
        }
    }
}

/// A number a window step cannot do without, from `min` to
/// [`MAX_COORDINATE`].
fn number_of(
    map: &Map<String, Value>,
    at: &str,
    key: &str,
    min: i32,
    needs: &str,
    example: &str,
) -> Parsed<i32> {
    let field = format!("{at}.{key}");
    let Some(v) = opt(map, key) else {
        return Err(ArgError::new(
            field,
            format!("is missing; {needs}"),
            example,
        ));
    };
    int_in(v, &field, min.into(), MAX_COORDINATE.into(), example).map(|n| n as i32)
}

/// The `path` of a `menu` step: 1 to [`MAX_LEVELS`] names.
fn menu_path(v: Option<&Value>, field: &str, example: &str) -> Parsed<Vec<String>> {
    let wrong = |problem: String| ArgError::new(field, problem, example);
    let list = match v {
        Some(Value::Array(list)) => list,
        Some(other) => {
            let got = kind(other);
            return Err(wrong(format!(
                "must be an array of names from the menu bar down, got {got}"
            )));
        }
        None => {
            return Err(wrong(
                "is missing; menu needs the names from the menu bar down".into(),
            ))
        }
    };
    if list.is_empty() || list.len() > MAX_LEVELS {
        return Err(wrong(format!(
            "must hold 1 to {MAX_LEVELS} names, got {}",
            list.len()
        )));
    }
    let mut path = Vec::with_capacity(list.len());
    for (i, name) in list.iter().enumerate() {
        let name = string(name, &format!("{field}[{i}]"), example)?.trim();
        if name.is_empty() {
            return Err(ArgError::new(
                format!("{field}[{i}]"),
                "must not be empty",
                example,
            ));
        }
        path.push(name.to_string());
    }
    Ok(path)
}

/// The `steps` argument of `act`: an array of 1 to [`MAX_STEPS`] step objects.
pub fn steps(v: Option<&Value>) -> Parsed<Vec<Step>> {
    const EX: &str = r#"{"steps":[{"invoke":"e3"},{"set":"e5","text":"hello"}]}"#;
    let Some(v) = v.filter(|v| !v.is_null()) else {
        return Err(ArgError::new(
            "steps",
            "is missing; act needs a list of steps",
            EX,
        ));
    };
    let list = v.as_array().ok_or_else(|| {
        ArgError::new(
            "steps",
            format!("must be an array of step objects, got {}", kind(v)),
            EX,
        )
    })?;
    if list.is_empty() || list.len() > MAX_STEPS {
        return Err(ArgError::new(
            "steps",
            format!("must hold 1 to {MAX_STEPS} steps, got {}", list.len()),
            EX,
        ));
    }
    let steps: Parsed<Vec<Step>> = list.iter().enumerate().map(|(i, s)| step(s, i)).collect();
    let steps = steps?;
    check_time(&steps).map_err(|why| ArgError::new("steps", why, EX))?;
    Ok(steps)
}

/// The `target` argument of `look`: a ref, `{"window":..}`, `{"region":..}`
/// or `"screen"`. `{"screen":2}` is the monitor with that number.
pub fn look_target(v: &Value, field: &str) -> Parsed<LookTarget> {
    const EX: &str = r#"{"target":{"window":"focused"}}"#;
    match v {
        Value::String(s) => {
            let t = s.trim();
            if t == "screen" {
                Ok(LookTarget::Screen)
            } else if is_ref(t) {
                Ok(LookTarget::Element(t.to_string()))
            } else {
                Err(ArgError::new(
                    field,
                    "as a string must be \"screen\", \"displays\" or a ref such as \"e12\"; for a window use {\"window\":\"its title\"}, for one monitor {\"screen\":2}",
                    EX,
                ))
            }
        }
        Value::Object(map) => {
            if let Some(w) = map.get("window") {
                only_keys(map, field, "a window target", &["window"], EX)?;
                Ok(LookTarget::Window(window_sel(
                    w,
                    &format!("{field}.window"),
                    false,
                    EX,
                )?))
            } else if let Some(r) = map.get("region") {
                const RX: &str = r#"{"target":{"region":{"x":0,"y":0,"w":400,"h":300}}}"#;
                only_keys(map, field, "a region target", &["region"], RX)?;
                let at = format!("{field}.region");
                let m = r.as_object().ok_or_else(|| {
                    ArgError::new(
                        &at,
                        format!("must be an object with x, y, w and h, got {}", kind(r)),
                        RX,
                    )
                })?;
                only_keys(m, &at, "a region", &["x", "y", "w", "h"], RX)?;
                let num = |key: &str, min: i64| -> Parsed<i32> {
                    let v = m.get(key).ok_or_else(|| {
                        ArgError::new(
                            format!("{at}.{key}"),
                            "is missing; a region needs x, y, w and h",
                            RX,
                        )
                    })?;
                    int_in(v, &format!("{at}.{key}"), min, 1_000_000, RX).map(|n| n as i32)
                };
                Ok(LookTarget::Region(Rect::new(
                    num("x", -1_000_000)?,
                    num("y", -1_000_000)?,
                    num("w", 1)?,
                    num("h", 1)?,
                )))
            } else if let Some(n) = map.get("screen") {
                const SX: &str = r#"{"target":{"screen":2}}"#;
                only_keys(map, field, "a screen target", &["screen"], SX)?;
                // Which numbers there are is for the engine to say, so 0 is
                // not a mistake here.
                let most = i64::from(u32::MAX);
                let n = int_in(n, &format!("{field}.screen"), 0, most, SX)?;
                Ok(LookTarget::Display(n as u32))
            } else {
                Err(ArgError::new(
                    field,
                    "as an object needs window, region or screen",
                    EX,
                ))
            }
        }
        other => Err(ArgError::new(
            field,
            format!(
                "must be a ref, \"screen\", \"displays\", {{\"screen\":2}}, {{\"window\":..}} or {{\"region\":..}}, got {}",
                kind(other)
            ),
            EX,
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn ok(v: Value) -> Step {
        step(&v, 0).unwrap_or_else(|e| panic!("{}", e.message()))
    }

    fn bad(v: Value) -> ArgError {
        match step(&v, 2) {
            Ok(s) => panic!("expected an error, got {s:?}"),
            Err(e) => {
                assert!(!e.example.is_empty(), "no example for {}", e.field);
                e
            }
        }
    }

    fn r(s: &str) -> Target {
        Target::Ref(s.into())
    }

    // ------------------------------------------------------------ every form

    #[test]
    fn click_forms() {
        assert_eq!(
            ok(json!({"click": "e12"})),
            Step::Click {
                target: r("e12"),
                button: MouseButton::Left,
                count: 1,
                with: String::new(),
            }
        );
        assert_eq!(
            ok(json!({"click": {"x": 10, "y": 20}})),
            Step::Click {
                target: Target::Point { x: 10, y: 20 },
                button: MouseButton::Left,
                count: 1,
                with: String::new(),
            }
        );
        assert_eq!(
            ok(json!({"click": "e12", "button": "right", "count": 2})),
            Step::Click {
                target: r("e12"),
                button: MouseButton::Right,
                count: 2,
                with: String::new(),
            }
        );
        assert_eq!(
            ok(json!({"click": "e1", "button": "middle", "count": 3.0})),
            Step::Click {
                target: r("e1"),
                button: MouseButton::Middle,
                count: 3,
                with: String::new(),
            }
        );
        // Points from clients that only pass strings.
        assert_eq!(
            ok(json!({"click": "10, -20"})),
            Step::Click {
                target: Target::Point { x: 10, y: -20 },
                button: MouseButton::Left,
                count: 1,
                with: String::new(),
            }
        );
        assert_eq!(
            ok(json!({"click": "{\"x\":5,\"y\":6}"})),
            Step::Click {
                target: Target::Point { x: 5, y: 6 },
                button: MouseButton::Left,
                count: 1,
                with: String::new(),
            }
        );
    }

    #[test]
    fn pointer_and_hold_forms() {
        let point = |x, y| Target::Point { x, y };
        assert_eq!(
            ok(json!({"click": "e12", "with": "ctrl+shift"})),
            Step::Click {
                target: r("e12"),
                button: MouseButton::Left,
                count: 1,
                with: "ctrl+shift".into()
            }
        );
        assert_eq!(
            ok(json!({"hover": "e12"})),
            Step::Hover { target: r("e12") }
        );
        assert_eq!(
            ok(json!({"hover": {"x": 10, "y": 20}})),
            Step::Hover {
                target: point(10, 20)
            }
        );
        assert_eq!(
            ok(json!({"drag": "e3", "to": "e9"})),
            Step::Drag {
                from: r("e3"),
                to: r("e9"),
                via: Vec::new(),
                button: MouseButton::Left
            }
        );
        assert_eq!(
            ok(json!({
                "drag": {"x": 1, "y": 2}, "to": "30,40",
                "via": [{"x": 10, "y": 20}, "-5,6"], "button": "right"
            })),
            Step::Drag {
                from: point(1, 2),
                to: point(30, 40),
                via: vec![(10, 20), (-5, 6)],
                button: MouseButton::Right
            }
        );
        assert_eq!(
            ok(json!({"hold": " ctrl+space ", "ms": 800})),
            Step::Hold {
                chord: "ctrl+space".into(),
                ms: 800
            }
        );
    }

    #[test]
    fn pattern_forms() {
        assert_eq!(
            ok(json!({"invoke": "e3"})),
            Step::Invoke {
                target: "e3".into()
            }
        );
        assert_eq!(
            ok(json!({"set": "e5", "text": "hello"})),
            Step::Set {
                target: "e5".into(),
                text: "hello".into()
            }
        );
        assert_eq!(
            ok(json!({"set": "e5", "text": ""})),
            Step::Set {
                target: "e5".into(),
                text: String::new()
            }
        );
        assert_eq!(
            ok(json!({"toggle": "e4"})),
            Step::Toggle {
                target: "e4".into(),
                to: None
            }
        );
        assert_eq!(
            ok(json!({"toggle": "e4", "to": true})),
            Step::Toggle {
                target: "e4".into(),
                to: Some(true)
            }
        );
        assert_eq!(
            ok(json!({"select": "e7"})),
            Step::Select {
                target: "e7".into()
            }
        );
        assert_eq!(
            ok(json!({"expand": "e8"})),
            Step::Expand {
                target: "e8".into(),
                open: true
            }
        );
        assert_eq!(
            ok(json!({"collapse": "e8"})),
            Step::Expand {
                target: "e8".into(),
                open: false
            }
        );
    }

    #[test]
    fn input_forms() {
        assert_eq!(
            ok(json!({"type": "hello", "into": "e5"})),
            Step::Type {
                text: "hello".into(),
                into: Some("e5".into())
            }
        );
        assert_eq!(
            ok(json!({"type": "hello"})),
            Step::Type {
                text: "hello".into(),
                into: None
            }
        );
        assert_eq!(
            ok(json!({"type": "a\nb", "into": null})),
            Step::Type {
                text: "a\nb".into(),
                into: None
            }
        );
        assert_eq!(
            ok(json!({"key": "ctrl+s"})),
            Step::Key {
                chord: "ctrl+s".into()
            }
        );
        assert_eq!(
            ok(json!({"scroll": "e9", "dy": 3, "dx": 0})),
            Step::Scroll {
                target: r("e9"),
                dx: 0,
                dy: 3
            }
        );
        assert_eq!(
            ok(json!({"scroll": {"x": 100, "y": 200}, "dx": -2})),
            Step::Scroll {
                target: Target::Point { x: 100, y: 200 },
                dx: -2,
                dy: 0
            }
        );
    }

    #[test]
    fn paste_forms() {
        assert_eq!(
            ok(json!({"paste": "a\nb", "into": "e5"})),
            Step::Paste {
                text: "a\nb".into(),
                into: Some("e5".into())
            }
        );
        assert_eq!(
            ok(json!({"paste": " then ", "into": null})),
            Step::Paste {
                text: " then ".into(),
                into: None
            }
        );
    }

    #[test]
    fn window_and_shell_forms() {
        assert_eq!(
            ok(json!({"focus": "focused"})),
            Step::Focus {
                window: WindowSel::Focused
            }
        );
        assert_eq!(
            ok(json!({"focus": "0x2a0f1c"})),
            Step::Focus {
                window: WindowSel::Id(0x2a0f1c)
            }
        );
        assert_eq!(
            ok(json!({"focus": 2756380})),
            Step::Focus {
                window: WindowSel::Id(2756380)
            }
        );
        assert_eq!(
            ok(json!({"focus": "Save As"})),
            Step::Focus {
                window: WindowSel::Title("Save As".into())
            }
        );
        assert_eq!(
            ok(json!({"open": "notepad"})),
            Step::Open {
                target: "notepad".into()
            }
        );
        assert_eq!(
            ok(json!({"open": " https://example.com/a?b=1 "})),
            Step::Open {
                target: "https://example.com/a?b=1".into()
            }
        );
    }

    #[test]
    fn wait_forms() {
        assert_eq!(ok(json!({"wait": 500})), Step::Wait { ms: 500 });
        assert_eq!(
            ok(json!({"wait_for": {"change": true}, "timeout_ms": 5000})),
            Step::WaitFor {
                until: WaitUntil::AnyChange,
                timeout_ms: 5000
            }
        );
        assert_eq!(
            ok(json!({"wait_for": {"quiet_ms": 300}})),
            Step::WaitFor {
                until: WaitUntil::Quiet { ms: 300 },
                timeout_ms: DEFAULT_WAIT_FOR_MS
            }
        );
    }

    #[test]
    fn until_forms() {
        let u = |v: Value| until(&v, "until").unwrap_or_else(|e| panic!("{}", e.message()));
        assert_eq!(u(json!({"change": true})), WaitUntil::AnyChange);
        assert_eq!(u(json!({"quiet_ms": 300})), WaitUntil::Quiet { ms: 300 });
        assert_eq!(
            u(json!({"element": "Save", "role": "button", "present": true, "window": "Save As"})),
            WaitUntil::Element {
                query: Query {
                    text: "Save".into(),
                    role: Some("button".into()),
                    window: WindowSel::Title("Save As".into())
                },
                present: true
            }
        );
        assert_eq!(
            u(json!({"element": "Save", "present": false})),
            WaitUntil::Element {
                query: Query {
                    text: "Save".into(),
                    role: None,
                    window: WindowSel::Focused
                },
                present: false
            }
        );
        assert_eq!(
            u(json!({"element": "", "role": "Button", "window": "*"})),
            WaitUntil::Element {
                query: Query {
                    text: String::new(),
                    role: Some("button".into()),
                    window: WindowSel::All
                },
                present: true
            }
        );
        assert_eq!(
            u(json!({"text": "Saved", "window": "0x10"})),
            WaitUntil::Text {
                contains: "Saved".into(),
                window: WindowSel::Id(16)
            }
        );
        assert_eq!(
            u(json!({"text": "Saved"})),
            WaitUntil::Text {
                contains: "Saved".into(),
                window: WindowSel::Focused
            }
        );
        assert_eq!(
            u(json!({"window": "Save As", "present": true})),
            WaitUntil::Window {
                title_contains: "Save As".into(),
                present: true
            }
        );
        assert_eq!(
            u(json!({"window": "Save As", "present": false})),
            WaitUntil::Window {
                title_contains: "Save As".into(),
                present: false
            }
        );
    }

    #[test]
    fn window_selector_forms() {
        let w = |v: Value, all: bool| window_sel(&v, "window", all, "x");
        assert_eq!(w(json!("focused"), false), Ok(WindowSel::Focused));
        assert_eq!(w(json!("*"), true), Ok(WindowSel::All));
        assert_eq!(w(json!("0x2A0F1C"), false), Ok(WindowSel::Id(0x2a0f1c)));
        assert_eq!(w(json!("0X10"), false), Ok(WindowSel::Id(16)));
        assert_eq!(w(json!(42), false), Ok(WindowSel::Id(42)));
        assert_eq!(w(json!(42.0), false), Ok(WindowSel::Id(42)));
        // Any other string is a title, also one that only looks like an id.
        assert_eq!(w(json!("2048"), false), Ok(WindowSel::Title("2048".into())));
        assert_eq!(
            w(json!("0xZZ dump"), false),
            Ok(WindowSel::Title("0xZZ dump".into()))
        );
        assert_eq!(
            w(json!(" Save As "), false),
            Ok(WindowSel::Title("Save As".into()))
        );
        assert_eq!(w(json!("*"), false).unwrap_err().field, "window");
        assert_eq!(w(json!(""), true).unwrap_err().field, "window");
        assert_eq!(w(json!(-1), true).unwrap_err().field, "window");
        assert_eq!(w(json!(1.5), true).unwrap_err().field, "window");
        assert_eq!(w(json!(true), true).unwrap_err().field, "window");
    }

    #[test]
    fn look_target_forms() {
        let t = |v: Value| look_target(&v, "target");
        assert_eq!(t(json!("screen")), Ok(LookTarget::Screen));
        assert_eq!(t(json!("e12")), Ok(LookTarget::Element("e12".into())));
        assert_eq!(
            t(json!({"window": "Save As"})),
            Ok(LookTarget::Window(WindowSel::Title("Save As".into())))
        );
        assert_eq!(
            t(json!({"region": {"x": -10, "y": 0, "w": 400, "h": 300}})),
            Ok(LookTarget::Region(Rect::new(-10, 0, 400, 300)))
        );
        assert_eq!(t(json!("Save As")).unwrap_err().field, "target");
        assert_eq!(
            t(json!({"window": "*"})).unwrap_err().field,
            "target.window"
        );
        assert_eq!(
            t(json!({"region": {"x": 0, "y": 0, "w": 0, "h": 3}}))
                .unwrap_err()
                .field,
            "target.region.w"
        );
        assert_eq!(
            t(json!({"region": {"x": 0, "y": 0, "w": 4}}))
                .unwrap_err()
                .field,
            "target.region.h"
        );
        assert_eq!(t(json!({"area": 1})).unwrap_err().field, "target");
        assert_eq!(t(json!(7)).unwrap_err().field, "target");
        assert_eq!(t(json!({"screen": 2})), Ok(LookTarget::Display(2)));
        assert_eq!(t(json!({"screen": 0})), Ok(LookTarget::Display(0)));
        for bad in [json!(-1), json!("2"), json!(1.5), json!(null)] {
            let error = t(json!({ "screen": bad })).unwrap_err();
            assert_eq!(error.field, "target.screen");
        }
        // Who gets it wrong is told all the forms there are.
        for wrong in [json!("monitor 2"), json!(7)] {
            let problem = t(wrong).unwrap_err().problem;
            for form in ["\"screen\"", "\"displays\"", "{\"screen\":2}"] {
                assert!(problem.contains(form), "{form} is not in: {problem}");
            }
        }
        // One target at a time.
        let both = t(json!({"screen": 2, "window": "Save As"})).unwrap_err();
        assert_eq!(both.field, "target.screen");
        let more = t(json!({"screen": 2, "scale": 1})).unwrap_err();
        assert_eq!(more.field, "target.scale");
    }

    #[test]
    fn window_and_menu_steps() {
        let arrange = |window: WindowSel, to: Arrange| Step::Arrange { window, to };
        let titled = || WindowSel::Title("Save As".into());
        assert_eq!(
            ok(json!({"resize": "Save As", "w": 800, "h": 600})),
            arrange(titled(), Arrange::Resize { w: 800, h: 600 })
        );
        // A monitor left of the main one has negative X.
        assert_eq!(
            ok(json!({"move": "0x2a0f1c", "x": -1500, "y": 0})),
            arrange(WindowSel::Id(0x2a0f1c), Arrange::Move { x: -1500, y: 0 })
        );
        for (verb, to) in [
            ("maximize", Arrange::Maximize),
            ("minimize", Arrange::Minimize),
            ("restore", Arrange::Restore),
        ] {
            assert_eq!(ok(json!({ verb: "Save As" })), arrange(titled(), to));
            assert_eq!(
                ok(json!({ verb: "focused" })),
                arrange(WindowSel::Focused, to)
            );
        }
        assert_eq!(
            ok(json!({"menu": "Save As", "path": ["File", " Save As... "]})),
            Step::Menu {
                window: titled(),
                path: vec!["File".into(), "Save As...".into()],
            }
        );
    }

    #[test]
    fn a_window_or_menu_step_with_a_mistake_names_the_field() {
        for (step, field) in [
            (json!({"resize": "Save As", "w": 800}), "h"),
            (json!({"resize": "Save As", "w": 0, "h": 600}), "w"),
            (json!({"resize": "Save As", "w": 800, "h": 1_000_001}), "h"),
            (json!({"resize": "*", "w": 800, "h": 600}), "resize"),
            (json!({"move": "Save As", "x": 100}), "y"),
            (json!({"move": "Save As", "x": "100", "y": 5}), "x"),
            (json!({"move": "Save As", "x": -1_000_001, "y": 5}), "x"),
            (json!({"move": "*", "x": 100, "y": 5}), "move"),
            (json!({"maximize": "*"}), "maximize"),
            (json!({"minimize": "*"}), "minimize"),
            (json!({"minimize": ""}), "minimize"),
            (json!({"restore": "*"}), "restore"),
            (json!({"restore": true}), "restore"),
            (json!({"menu": "Save As"}), "path"),
            (json!({"menu": "Save As", "path": "File"}), "path"),
            (json!({"menu": "Save As", "path": []}), "path"),
            (
                json!({"menu": "Save As", "path": ["1", "2", "3", "4", "5", "6"]}),
                "path",
            ),
            (json!({"menu": "Save As", "path": ["File", " "]}), "path[1]"),
            (json!({"menu": "Save As", "path": [3]}), "path[0]"),
            (json!({"menu": "*", "path": ["File"]}), "menu"),
        ] {
            assert_eq!(
                bad(step.clone()).field,
                format!("steps[2].{field}"),
                "{step}"
            );
        }
        // A key that belongs to another step.
        for step in [
            json!({"maximize": "Save As", "w": 800}),
            json!({"move": "Save As", "x": 1, "y": 2, "w": 3}),
            json!({"menu": "Save As", "path": ["File"], "text": "x"}),
        ] {
            bad(step);
        }
    }

    // ------------------------------------------------------- every mistake

    #[test]
    fn a_step_must_be_an_object_with_exactly_one_action() {
        assert_eq!(bad(json!("click e1")).field, "steps[2]");
        assert_eq!(bad(json!({})).field, "steps[2]");
        assert!(bad(json!({"press": "e1"})).problem.contains("no action"));
        let two = bad(json!({"click": "e1", "invoke": "e1"}));
        assert_eq!(two.field, "steps[2]");
        assert!(two.problem.contains("click and invoke"));
    }

    #[test]
    fn a_field_the_step_does_not_have_is_named() {
        let e = bad(json!({"invoke": "e3", "count": 2}));
        assert_eq!(e.field, "steps[2].count");
        assert!(e.problem.contains("invoke step"));
        assert_eq!(
            bad(json!({"click": "e3", "double": true})).field,
            "steps[2].double"
        );
        assert_eq!(
            bad(json!({"click": {"x": 1, "y": 2, "z": 3}})).field,
            "steps[2].click.z"
        );
    }

    #[test]
    fn a_ref_must_look_like_a_ref() {
        let e = bad(json!({"invoke": "Save"}));
        assert_eq!(e.field, "steps[2].invoke");
        assert!(e.problem.contains("come from see or find"));
        assert_eq!(e.example, r#"{"invoke":"e3"}"#);
        assert_eq!(bad(json!({"invoke": 3})).field, "steps[2].invoke");
        assert_eq!(bad(json!({"invoke": "e"})).field, "steps[2].invoke");
        assert_eq!(bad(json!({"invoke": "12"})).field, "steps[2].invoke");
        assert_eq!(bad(json!({"invoke": "e1 e2"})).field, "steps[2].invoke");
        assert_eq!(bad(json!({"select": null})).field, "steps[2].select");
        assert_eq!(bad(json!({"toggle": ["e1"]})).field, "steps[2].toggle");
        assert_eq!(
            bad(json!({"expand": {"x": 1, "y": 2}})).field,
            "steps[2].expand"
        );
        assert_eq!(bad(json!({"collapse": ""})).field, "steps[2].collapse");
        assert_eq!(
            bad(json!({"type": "x", "into": "the box"})).field,
            "steps[2].into"
        );
        assert_eq!(bad(json!({"click": "Save"})).field, "steps[2].click");
    }

    #[test]
    fn click_mistakes() {
        assert_eq!(bad(json!({"click": {"x": 1}})).field, "steps[2].click.y");
        assert_eq!(
            bad(json!({"click": {"x": 1.5, "y": 2}})).field,
            "steps[2].click.x"
        );
        assert_eq!(bad(json!({"click": true})).field, "steps[2].click");
        assert_eq!(
            bad(json!({"click": "e1", "button": "primary"})).field,
            "steps[2].button"
        );
        assert_eq!(
            bad(json!({"click": "e1", "count": 0})).field,
            "steps[2].count"
        );
        assert_eq!(
            bad(json!({"click": "e1", "count": 4})).field,
            "steps[2].count"
        );
        assert_eq!(
            bad(json!({"click": "e1", "count": "2"})).field,
            "steps[2].count"
        );
    }

    #[test]
    fn pointer_and_hold_mistakes() {
        for (step, field) in [
            (json!({"click": "e1", "with": ""}), "with"),
            (json!({"click": "e1", "with": ["ctrl"]}), "with"),
            (json!({"hover": "Save"}), "hover"),
            (json!({"hover": "e1", "ms": 500}), "ms"),
            (json!({"drag": "e1"}), "to"),
            (json!({"drag": "e1", "to": "the bin"}), "to"),
            (json!({"drag": ["e1", "e2"], "to": "e2"}), "drag"),
            (json!({"drag": "e1", "to": "e2", "via": "10,20"}), "via"),
            (json!({"drag": "e1", "to": "e2", "via": ["e3"]}), "via[0]"),
            (
                json!({"drag": "e1", "to": "e2", "button": "middle"}),
                "button",
            ),
            (json!({"drag": "e1", "to": "e2", "with": "ctrl"}), "with"),
            (json!({"hold": "", "ms": 500}), "hold"),
            (json!({"hold": "space"}), "ms"),
            (json!({"hold": "space", "ms": "long"}), "ms"),
        ] {
            assert_eq!(bad(step).field, format!("steps[2].{field}"));
        }
        // As many points as a drag may pass, and as short and as long as a
        // hold may be; no more and no less.
        let through = |n: usize| json!({"drag": "e1", "to": "e2", "via": vec!["1,2"; n]});
        ok(through(MAX_DRAG_VIA));
        assert_eq!(bad(through(MAX_DRAG_VIA + 1)).field, "steps[2].via");
        let lasting = |ms: u64| json!({"hold": "space", "ms": ms});
        for ms in [10, 10_000] {
            ok(lasting(ms));
        }
        for ms in [9, 10_001] {
            assert_eq!(bad(lasting(ms)).field, "steps[2].ms");
        }
    }

    #[test]
    fn a_call_that_holds_something_down_ends_within_45_seconds() {
        let hold = |ms: u64| json!({"hold": "space", "ms": ms});
        let drag = || json!({"drag": "e1", "to": "e2"});
        let taken = |list: Vec<Value>| steps(Some(&Value::Array(list)));
        let four = || vec![hold(10_000); 4];
        // 40 s of holds and one drag are 45 s.
        assert!(taken([four(), vec![drag()]].concat()).is_ok());
        for more in [
            hold(10),
            json!({"wait": 1}),
            json!({"wait_for": {"text": "x"}, "timeout_ms": 1}),
        ] {
            let e = taken([four(), vec![drag(), more]].concat()).unwrap_err();
            assert_eq!(e.field, "steps");
            assert!(e.problem.contains("not 450"), "{}", e.problem);
            assert!(e.problem.contains("several calls"), "{}", e.problem);
        }
        // Clicks and typing count for nothing, and waits alone each have
        // their own time, as ever.
        assert!(taken([four(), vec![drag(), json!({"click": "e1"})]].concat()).is_ok());
        assert!(taken(vec![json!({"wait": 45_000}); 32]).is_ok());
        // Core types from the engine's own door are counted the same way.
        let core = |ms: u64| Step::Hold {
            chord: "a".into(),
            ms,
        };
        assert_eq!(check_time(&vec![core(1000); 32]), Ok(()));
        assert!(check_time(&vec![core(u64::MAX); 5]).is_err());
        assert_eq!(check_time(&[]), Ok(()));
    }

    #[test]
    fn the_waits_beside_a_window_or_menu_step_end_within_45_seconds_together() {
        let taken = |list: Vec<Value>| steps(Some(&Value::Array(list)));
        let wait = |ms: u64| json!({"wait": ms});
        for step in [
            json!({"maximize": "Editor"}),
            json!({"menu": "Editor", "path": ["File", "New"]}),
        ] {
            assert!(taken(vec![wait(19_000), step.clone(), wait(26_000)]).is_ok());
            let e = taken(vec![wait(19_000), step, wait(26_001)]).unwrap_err();
            assert_eq!(e.field, "steps");
            assert!(e.problem.contains("not 45001"), "{}", e.problem);
            assert!(e.problem.contains("several calls"), "{}", e.problem);
        }
    }

    #[test]
    fn a_window_or_menu_step_that_comes_too_late_for_sure_is_refused_before_the_waits() {
        let taken = |list: Vec<Value>| steps(Some(&Value::Array(list)));
        let wait = |ms: u64| json!({"wait": ms});
        for step in [
            json!({"maximize": "Editor"}),
            json!({"menu": "Editor", "path": ["File", "New"]}),
        ] {
            assert!(taken(vec![wait(20_000), step.clone()]).is_ok());
            assert!(taken(vec![step.clone(), wait(45_000)]).is_ok());
            for list in [
                vec![wait(20_001), step.clone()],
                vec![
                    wait(10_000),
                    json!({"click": "e1"}),
                    wait(10_001),
                    step.clone(),
                ],
                vec![step.clone(), wait(30_000), step.clone()],
            ] {
                let e = taken(list).unwrap_err();
                assert_eq!(e.field, "steps");
                assert!(e.problem.contains("another call"), "{}", e.problem);
            }
            // These can all be over sooner than they may take.
            let short = json!({"wait_for": {"text": "x"}, "timeout_ms": 30_000});
            assert!(taken(vec![short, step.clone()]).is_ok());
            let hold = || json!({"hold": "space", "ms": 10_000});
            assert!(taken(vec![hold(), hold(), hold(), step]).is_ok());
        }
    }

    #[test]
    fn text_mistakes() {
        assert_eq!(bad(json!({"set": "e5"})).field, "steps[2].text");
        assert_eq!(bad(json!({"set": "e5", "text": 5})).field, "steps[2].text");
        assert_eq!(bad(json!({"type": ""})).field, "steps[2].type");
        assert_eq!(bad(json!({"type": 12})).field, "steps[2].type");
        assert_eq!(bad(json!({"key": ""})).field, "steps[2].key");
        assert_eq!(bad(json!({"key": ["ctrl", "s"]})).field, "steps[2].key");
        assert_eq!(
            bad(json!({"toggle": "e4", "to": "on"})).field,
            "steps[2].to"
        );
    }

    #[test]
    fn a_type_text_is_at_most_10000_characters() {
        assert_eq!(MAX_TYPE_CHARS, 10_000);
        assert!(TYPE_TOO_LONG.contains(&MAX_TYPE_CHARS.to_string()));
        // Characters are counted, not bytes.
        let longest = "\u{e9}".repeat(MAX_TYPE_CHARS);
        assert_eq!(
            ok(json!({"type": longest.clone()})),
            Step::Type {
                text: longest.clone(),
                into: None
            }
        );
        let e = bad(json!({"type": format!("{longest}x"), "into": "e5"}));
        assert_eq!(e.field, "steps[2].type");
        assert!(
            e.message().starts_with(
                "steps[2].type: text is longer than 10000 characters; send it in several steps."
            ),
            "{}",
            e.message()
        );
        // The same limit for steps that come as core types.
        let typed = |n: usize| Step::Type {
            text: "a".repeat(n),
            into: None,
        };
        assert_eq!(
            check_type_lengths(&[Step::Wait { ms: 1 }, typed(MAX_TYPE_CHARS)]),
            Ok(())
        );
        assert_eq!(
            check_type_lengths(&[typed(1), typed(MAX_TYPE_CHARS + 1)]),
            Err("type: text is longer than 10000 characters; send it in several steps".into())
        );
        assert_eq!(check_type_lengths(&[]), Ok(()));
    }

    #[test]
    fn a_paste_text_is_at_most_100000_characters() {
        assert_eq!(bad(json!({"paste": ""})).field, "steps[2].paste");
        assert_eq!(bad(json!({"paste": ["a"]})).field, "steps[2].paste");
        assert_eq!(
            bad(json!({"paste": "x", "into": "Name"})).field,
            "steps[2].into"
        );
        assert_eq!(
            bad(json!({"paste": "x", "text": "y"})).field,
            "steps[2].text"
        );
        assert!(PASTE_TOO_LONG.contains(&MAX_PASTE_CHARS.to_string()));
        let longest = "\u{4F60}".repeat(MAX_PASTE_CHARS);
        ok(json!({"paste": longest.clone()}));
        let e = bad(json!({"paste": format!("{longest}x")}));
        assert_eq!(
            (e.field.as_str(), e.problem.as_str()),
            ("steps[2].paste", PASTE_TOO_LONG)
        );
        // The same limit for steps that come as core types.
        let pasted = |n: usize| Step::Paste {
            text: "a".repeat(n),
            into: None,
        };
        assert_eq!(check_type_lengths(&[pasted(MAX_PASTE_CHARS)]), Ok(()));
        assert_eq!(
            check_type_lengths(&[pasted(1), pasted(MAX_PASTE_CHARS + 1)]),
            Err("paste: text is longer than 100000 characters; send it in several steps".into())
        );
    }

    #[test]
    fn a_call_that_pastes_ends_within_45_seconds() {
        let paste = || json!({"paste": "x"});
        let taken = |list: Vec<Value>| steps(Some(&Value::Array(list)));
        // Five pastes are 45 s, and so are four with 9 s of waits.
        assert!(taken(vec![paste(); 5]).is_ok());
        assert!(taken([vec![paste(); 4], vec![json!({"wait": 9_000})]].concat()).is_ok());
        for more in [
            paste(),
            json!({"wait": 1}),
            json!({"wait_for": {"text": "x"}, "timeout_ms": 1}),
        ] {
            let e = taken([vec![paste(); 5], vec![more]].concat()).unwrap_err();
            assert_eq!(e.field, "steps");
            assert!(e.problem.contains("several calls"), "{}", e.problem);
        }
        // Clicks count for nothing, and waits alone each have their own
        // time, as ever.
        assert!(taken([vec![paste(); 5], vec![json!({"click": "e1"})]].concat()).is_ok());
        assert!(taken(vec![json!({"wait": 45_000}); 32]).is_ok());
        // Core types from the engine's own door are counted the same way.
        let core = Step::Paste {
            text: "x".into(),
            into: None,
        };
        assert_eq!(check_time(&vec![core.clone(); 5]), Ok(()));
        assert!(check_time(&vec![core; 6]).unwrap_err().contains("54000"));
        assert_eq!(check_time(&[]), Ok(()));
    }

    #[test]
    fn scroll_mistakes() {
        assert_eq!(bad(json!({"scroll": "e9"})).field, "steps[2].dy");
        assert_eq!(
            bad(json!({"scroll": "e9", "dy": 0, "dx": 0})).field,
            "steps[2].dy"
        );
        assert_eq!(
            bad(json!({"scroll": "e9", "dy": "down"})).field,
            "steps[2].dy"
        );
        assert_eq!(
            bad(json!({"scroll": "e9", "dx": 1000})).field,
            "steps[2].dx"
        );
    }

    #[test]
    fn window_shell_and_wait_mistakes() {
        assert_eq!(bad(json!({"focus": "*"})).field, "steps[2].focus");
        assert_eq!(bad(json!({"focus": ""})).field, "steps[2].focus");
        assert_eq!(
            bad(json!({"focus": {"title": "x"}})).field,
            "steps[2].focus"
        );
        assert_eq!(bad(json!({"open": ""})).field, "steps[2].open");
        assert_eq!(bad(json!({"open": "a\nb"})).field, "steps[2].open");
        assert_eq!(
            bad(json!({"open": ["notepad", "file.txt"]})).field,
            "steps[2].open"
        );
        assert_eq!(bad(json!({"wait": -1})).field, "steps[2].wait");
        assert_eq!(bad(json!({"wait": 45_001})).field, "steps[2].wait");
        assert_eq!(bad(json!({"wait": "500"})).field, "steps[2].wait");
        assert_eq!(
            bad(json!({"wait_for": {"change": true}, "timeout_ms": 99_999})).field,
            "steps[2].timeout_ms"
        );
        assert_eq!(bad(json!({"wait_for": "Saved"})).field, "steps[2].wait_for");
        assert_eq!(
            bad(json!({"wait_for": {"text": ""}})).field,
            "steps[2].wait_for.text"
        );
    }

    #[test]
    fn until_mistakes() {
        let e = |v: Value| until(&v, "until").unwrap_err();
        assert_eq!(e(json!("change")).field, "until");
        assert_eq!(e(json!({})).field, "until");
        assert_eq!(e(json!({"change": false})).field, "until.change");
        assert_eq!(e(json!({"change": true, "quiet_ms": 5})).field, "until");
        assert_eq!(e(json!({"change": true, "extra": 1})).field, "until.extra");
        assert_eq!(e(json!({"quiet_ms": 0})).field, "until.quiet_ms");
        assert_eq!(e(json!({"quiet_ms": 10_001})).field, "until.quiet_ms");
        assert_eq!(e(json!({"element": 5})).field, "until.element");
        assert_eq!(e(json!({"element": ""})).field, "until.element");
        assert_eq!(
            e(json!({"element": "Save", "role": "knob"})).field,
            "until.role"
        );
        assert_eq!(
            e(json!({"element": "Save", "present": "yes"})).field,
            "until.present"
        );
        assert_eq!(
            e(json!({"element": "Save", "window": 1.5})).field,
            "until.window"
        );
        assert_eq!(
            e(json!({"text": "Saved", "present": true})).field,
            "until.present"
        );
        assert_eq!(e(json!({"window": 5})).field, "until.window");
        assert_eq!(e(json!({"window": "  "})).field, "until.window");
        assert_eq!(
            e(json!({"window": "Save As", "present": 1})).field,
            "until.present"
        );
        assert_eq!(
            e(json!({"window": "Save As", "role": "button"})).field,
            "until.role"
        );
    }

    #[test]
    fn the_steps_list() {
        let good = steps(Some(&json!([{"invoke": "e1"}, {"wait": 5}]))).unwrap();
        assert_eq!(good.len(), 2);
        assert_eq!(steps(None).unwrap_err().field, "steps");
        assert_eq!(steps(Some(&Value::Null)).unwrap_err().field, "steps");
        assert_eq!(
            steps(Some(&json!({"invoke": "e1"}))).unwrap_err().field,
            "steps"
        );
        assert_eq!(steps(Some(&json!([]))).unwrap_err().field, "steps");
        let many: Vec<Value> = (0..33).map(|_| json!({"wait": 1})).collect();
        assert!(steps(Some(&Value::Array(many)))
            .unwrap_err()
            .problem
            .contains("1 to 32"));
        let full: Vec<Value> = (0..32).map(|_| json!({"wait": 1})).collect();
        assert_eq!(steps(Some(&Value::Array(full))).unwrap().len(), 32);
        // The index of the broken step is in the field.
        let e = steps(Some(&json!([{"invoke": "e1"}, {"invoke": "Save"}]))).unwrap_err();
        assert_eq!(e.field, "steps[1].invoke");
    }

    #[test]
    fn the_message_names_the_field_and_shows_an_example() {
        let e = bad(json!({"click": "e1", "count": 9}));
        assert_eq!(
            e.message(),
            "steps[2].count: must be between 1 and 3, got 9. Example: {\"click\":\"e12\",\"count\":2}"
        );
    }

    #[test]
    fn every_example_is_itself_valid() {
        for example in [
            r#"{"click":"e12"}"#,
            r#"{"click":"e12","button":"right"}"#,
            r#"{"click":"e12","count":2}"#,
            r#"{"click":"e12","with":"ctrl"}"#,
            r#"{"hover":"e12"}"#,
            r#"{"drag":"e3","to":"e9"}"#,
            r#"{"drag":"e3","to":"e9","via":[{"x":10,"y":20}]}"#,
            r#"{"drag":"e3","to":"e9","button":"right"}"#,
            r#"{"hold":"space","ms":800}"#,
            r#"{"invoke":"e3"}"#,
            r#"{"set":"e5","text":"hello"}"#,
            r#"{"type":"hello","into":"e5"}"#,
            r#"{"key":"ctrl+s"}"#,
            r#"{"scroll":"e9","dy":3}"#,
            r#"{"toggle":"e4","to":true}"#,
            r#"{"select":"e7"}"#,
            r#"{"expand":"e8"}"#,
            r#"{"collapse":"e8"}"#,
            r#"{"focus":"Save As"}"#,
            r#"{"resize":"Save As","w":800,"h":600}"#,
            r#"{"move":"Save As","x":100,"y":50}"#,
            r#"{"maximize":"Save As"}"#,
            r#"{"minimize":"Save As"}"#,
            r#"{"restore":"Save As"}"#,
            r#"{"menu":"Notepad","path":["File","Save As..."]}"#,
            r#"{"open":"notepad"}"#,
            r#"{"wait":500}"#,
            r#"{"wait_for":{"text":"Saved"},"timeout_ms":5000}"#,
            r#"{"paste":"a long text","into":"e5"}"#,
        ] {
            let v: Value = serde_json::from_str(example).unwrap();
            step(&v, 0).unwrap_or_else(|e| panic!("{example}: {}", e.message()));
        }
        for example in [
            r#"{"change":true}"#,
            r#"{"quiet_ms":300}"#,
            r#"{"element":"Save","role":"button"}"#,
            r#"{"element":"Save","role":"button","present":true}"#,
            r#"{"text":"Saved"}"#,
            r#"{"window":"Save As","present":true}"#,
        ] {
            let v: Value = serde_json::from_str(example).unwrap();
            until(&v, "until").unwrap_or_else(|e| panic!("{example}: {}", e.message()));
        }
    }

    #[test]
    fn refs() {
        for good in ["e1", "e12", "e999999", "m3", "ab12"] {
            assert!(is_ref(good), "{good}");
        }
        for not in [
            "",
            "e",
            "12",
            "e1x",
            "e 1",
            "é1",
            "Save",
            "e-1",
            "e1234567890123456789012345",
        ] {
            assert!(!is_ref(not), "{not}");
        }
    }
}
