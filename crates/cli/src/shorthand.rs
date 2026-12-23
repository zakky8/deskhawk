//! The command line's shorthand for `act` steps and `wait` conditions.
//!
//! No JSON is needed, because Windows PowerShell 5.1 drops double quotes
//! inside arguments to native programs. Steps are separated by the word
//! `then`. Every verb takes a fixed number of arguments, so a text argument
//! that happens to be `then`, or that starts with `--`, is taken as text.
//!
//! ```text
//! click <ref | X,Y> [--right | --middle] [--double | --triple] [--with <modifiers>]
//! hover <ref | X,Y>       drag <ref | X,Y> to <ref | X,Y> [via X,Y]... [--right]
//! invoke <ref>            set <ref> <text>        type <text> [--into <ref>]
//! key <chord>             hold <chord> <ms>       scroll <ref | X,Y> <dy> [<dx>]
//! toggle <ref> [on | off] select <ref>            expand <ref>    collapse <ref>
//! focus <window>          open <target>           wait <ms>
//! wait-for <condition> [--timeout MS]
//! paste <text> [--into <ref>]
//! resize <window> <W>x<H> move <window> <X,Y>
//! maximize <window>       minimize <window>       restore <window>
//! menu <window> <name> [<name> ...]
//!
//! condition: change | quiet <ms> | element <text> [--role R] [--gone] [--window SEL]
//!          | text <text> [--window SEL] | window <title> [--gone]
//! ```
//!
//! The result is the same JSON the `act` and `wait` tools take, checked here
//! with the same code the tools use, so a mistake is a usage error before
//! anything is sent.
//!
//! `menu` is the one verb that takes a list: its first name is taken as text
//! whatever it is, and more names follow up to a `then` or an option. A
//! later name that is `then` itself or starts with `--` needs JSON.

use serde_json::{json, Map, Value};

use crate::steps;

pub const VERBS: &str = "click, invoke, set, type, key, hover, drag, hold, scroll, toggle, select, expand, collapse, focus, open, wait, wait-for, paste, resize, move, maximize, minimize, restore, menu";
pub const CONDITIONS: &str = "change, quiet, element, text, window";

/// Options of the command itself, which may stand before the first step and
/// after the arguments of any step.
pub struct Outer<'a> {
    /// Options that take a value, such as `--client`.
    pub valued: &'a [&'a str],
    /// Options that take none, such as `--keep-going`.
    pub flags: &'a [&'a str],
}

/// An option of the command found among the steps, with its value if it
/// takes one.
pub type Found = (String, Option<String>);

struct Cursor<'a> {
    tokens: &'a [String],
    at: usize,
    outer: &'a Outer<'a>,
    found: Vec<Found>,
}

impl<'a> Cursor<'a> {
    fn peek(&self) -> Option<&'a str> {
        self.tokens.get(self.at).map(String::as_str)
    }

    /// The next argument of a verb, whatever it looks like.
    fn fixed(&mut self, verb: &str, what: &str, example: &str) -> Result<&'a str, String> {
        let token = self
            .peek()
            .ok_or_else(|| format!("{verb} needs {what}, for example: {example}"))?;
        self.at += 1;
        Ok(token)
    }

    fn number<T: std::str::FromStr>(
        &mut self,
        verb: &str,
        what: &str,
        example: &str,
    ) -> Result<T, String> {
        let token = self.fixed(verb, what, example)?;
        token
            .parse()
            .map_err(|_| format!("{verb} needs {what}, got `{token}`; for example: {example}"))
    }

    /// The value of an option of a verb, such as the ref after `--into`.
    fn value(&mut self, option: &str, example: &str) -> Result<&'a str, String> {
        self.at += 1;
        let token = self
            .peek()
            .ok_or_else(|| format!("{option} needs a value, for example: {example}"))?;
        self.at += 1;
        Ok(token)
    }

    /// Take the next token when it is an option of the command itself.
    fn outer_option(&mut self) -> Result<bool, String> {
        let Some(token) = self.peek() else {
            return Ok(false);
        };
        let (name, inline) = match token.split_once('=') {
            Some((name, value)) if name.starts_with("--") => (name, Some(value)),
            _ => (token, None),
        };
        if self.outer.valued.contains(&name) {
            self.at += 1;
            let value = match inline {
                Some(v) => v.to_string(),
                None => {
                    let v = self
                        .peek()
                        .ok_or_else(|| format!("{name} needs a value"))?
                        .to_string();
                    self.at += 1;
                    v
                }
            };
            self.found.push((name.to_string(), Some(value)));
            Ok(true)
        } else if inline.is_none() && self.outer.flags.contains(&name) {
            self.at += 1;
            self.found.push((name.to_string(), None));
            Ok(true)
        } else {
            Ok(false)
        }
    }
}

/// `120,300` is a screen point; anything else is taken as a ref.
fn target(token: &str) -> Value {
    if let Some((x, y)) = token.split_once(',') {
        if let (Ok(x), Ok(y)) = (x.trim().parse::<i32>(), y.trim().parse::<i32>()) {
            return json!({ "x": x, "y": y });
        }
    }
    json!(token)
}

/// Two whole numbers with one of these characters between them.
fn pair(token: &str, between: &[char]) -> Option<(i32, i32)> {
    let (a, b) = token.split_once(between)?;
    Some((a.trim().parse().ok()?, b.trim().parse().ok()?))
}

/// One condition, for `wait-for` and for the `wait` command. `stop_at_then`
/// is set inside `act`, where the word `then` ends the step.
fn condition(c: &mut Cursor, verb: &str, in_act: bool) -> Result<(Value, Option<u64>), String> {
    let kind = c.fixed(
        verb,
        &format!("a condition ({CONDITIONS})"),
        &format!("{verb} text Saved"),
    )?;
    let mut m = Map::new();
    let allowed: &[&str] = match kind {
        "change" => {
            m.insert("change".into(), json!(true));
            &[]
        }
        "quiet" => {
            let ms: u64 = c.number(
                &format!("{verb} quiet"),
                "a number of milliseconds",
                &format!("{verb} quiet 300"),
            )?;
            m.insert("quiet_ms".into(), json!(ms));
            &[]
        }
        "element" => {
            let text = c.fixed(
                &format!("{verb} element"),
                "the text of the control",
                &format!("{verb} element Save --role button"),
            )?;
            m.insert("element".into(), json!(text));
            &["--role", "--gone", "--window"]
        }
        "text" => {
            let text = c.fixed(
                &format!("{verb} text"),
                "the text to wait for",
                &format!("{verb} text Saved"),
            )?;
            m.insert("text".into(), json!(text));
            &["--window"]
        }
        "window" => {
            let title = c.fixed(
                &format!("{verb} window"),
                "part of the window's title",
                &format!("{verb} window \"Save As\""),
            )?;
            m.insert("window".into(), json!(title));
            &["--gone"]
        }
        other => {
            return Err(format!(
                "`{other}` is not a condition; use one of: {CONDITIONS}. Example: {verb} text Saved"
            ))
        }
    };
    let mut timeout = None;
    loop {
        match c.peek() {
            None => break,
            Some("then") if in_act => break,
            Some("--timeout") => {
                let v = c.value("--timeout", "--timeout 5000")?;
                timeout =
                    Some(v.parse::<u64>().map_err(|_| {
                        format!("--timeout needs a number of milliseconds, got `{v}`")
                    })?);
            }
            Some("--gone") if allowed.contains(&"--gone") => {
                c.at += 1;
                m.insert("present".into(), json!(false));
            }
            Some("--role") if allowed.contains(&"--role") => {
                let v = c.value("--role", "--role button")?;
                m.insert("role".into(), json!(v));
            }
            Some("--window") if allowed.contains(&"--window") => {
                let v = c.value("--window", "--window focused")?;
                // `window` is also the key of the window condition; here it
                // is the place to look in.
                m.insert("window".into(), json!(v));
            }
            Some(token) => {
                if c.outer_option()? {
                    continue;
                }
                return Err(format!(
                    "unexpected `{token}` after `{verb} {kind}`{}",
                    if in_act {
                        "; separate steps with the word then"
                    } else {
                        ""
                    }
                ));
            }
        }
    }
    Ok((Value::Object(m), timeout))
}

/// One step, from its verb to the `then` after it or the end.
fn step(c: &mut Cursor) -> Result<Value, String> {
    let verb = c.fixed("act", &format!("a step ({VERBS})"), "act click e12")?;
    let mut m = Map::new();
    // The options this verb has besides the command's own.
    let mut own: &[&str] = &[];
    match verb {
        "click" => {
            let t = c.fixed("click", "a ref or a point X,Y", "click e12")?;
            m.insert("click".into(), target(t));
            own = &["--right", "--middle", "--double", "--triple", "--with"];
        }
        "hover" => {
            let t = c.fixed("hover", "a ref or a point X,Y", "hover e12")?;
            m.insert("hover".into(), target(t));
        }
        "drag" => {
            const EX: &str = "drag e3 to e9";
            let from = c.fixed("drag", "a ref or a point X,Y", EX)?;
            m.insert("drag".into(), target(from));
            let word = c.fixed("drag", "the word to and where it ends", EX)?;
            if word != "to" {
                return Err(format!(
                    "drag needs the word to between its two ends, got `{word}`; for example: {EX}"
                ));
            }
            let to = c.fixed("drag", "a ref or a point X,Y after the word to", EX)?;
            m.insert("to".into(), target(to));
            let mut via = Vec::new();
            while c.peek() == Some("via") {
                c.at += 1;
                let point = c.fixed("via", "a point X,Y", "drag e3 to e9 via 400,300")?;
                via.push(target(point));
            }
            if !via.is_empty() {
                m.insert("via".into(), json!(via));
            }
            own = &["--right"];
        }
        "invoke" | "select" | "expand" | "collapse" => {
            let r = c.fixed(verb, "a ref", &format!("{verb} e12"))?;
            m.insert(verb.into(), json!(r));
        }
        "set" => {
            let r = c.fixed("set", "a ref and the text", "set e5 hello")?;
            let text = c.fixed("set", "the text after the ref", "set e5 hello")?;
            m.insert("set".into(), json!(r));
            m.insert("text".into(), json!(text));
        }
        "type" => {
            let text = c.fixed("type", "the text to type", "type hello --into e5")?;
            m.insert("type".into(), json!(text));
            own = &["--into"];
        }
        "key" => {
            let chord = c.fixed("key", "a key or chord", "key ctrl+s")?;
            m.insert("key".into(), json!(chord));
        }
        "hold" => {
            let chord = c.fixed("hold", "a key or chord and the time", "hold space 800")?;
            m.insert("hold".into(), json!(chord));
            let ms: u64 = c.number("hold", "a number of milliseconds", "hold space 800")?;
            m.insert("ms".into(), json!(ms));
        }
        "scroll" => {
            let t = c.fixed(
                "scroll",
                "a ref or a point X,Y, then the notches",
                "scroll e9 3",
            )?;
            m.insert("scroll".into(), target(t));
            let dy: i32 = c.number(
                "scroll",
                "a whole number of notches (positive is down)",
                "scroll e9 3",
            )?;
            m.insert("dy".into(), json!(dy));
            if let Some(dx) = c.peek().and_then(|t| t.parse::<i32>().ok()) {
                c.at += 1;
                m.insert("dx".into(), json!(dx));
            }
        }
        "toggle" => {
            let r = c.fixed("toggle", "a ref", "toggle e4 on")?;
            m.insert("toggle".into(), json!(r));
            match c.peek() {
                Some("on") => {
                    c.at += 1;
                    m.insert("to".into(), json!(true));
                }
                Some("off") => {
                    c.at += 1;
                    m.insert("to".into(), json!(false));
                }
                _ => {}
            }
        }
        "focus" => {
            let w = c.fixed(
                "focus",
                "a window: an id such as 0x2a0f1c or part of a title",
                "focus Notepad",
            )?;
            m.insert("focus".into(), json!(w));
        }
        "resize" => {
            const EX: &str = "resize Notepad 800x600";
            let w = c.fixed("resize", "a window and its new size", EX)?;
            let size = c.fixed("resize", "the new size after the window", EX)?;
            let (width, height) =
                pair(size, &['x', 'X']).ok_or_else(|| format!("resize needs a size of two whole numbers with an x between them, got `{size}`; for example: {EX}"))?;
            m.insert("resize".into(), json!(w));
            m.insert("w".into(), json!(width));
            m.insert("h".into(), json!(height));
        }
        "move" => {
            const EX: &str = "move Notepad 100,50";
            let w = c.fixed("move", "a window and the place of its top left corner", EX)?;
            let to = c.fixed("move", "a point X,Y after the window", EX)?;
            let (x, y) = pair(to, &[',']).ok_or_else(|| {
                format!("move needs a point X,Y after the window, got `{to}`; for example: {EX}")
            })?;
            m.insert("move".into(), json!(w));
            m.insert("x".into(), json!(x));
            m.insert("y".into(), json!(y));
        }
        "maximize" | "minimize" | "restore" => {
            let w = c.fixed(
                verb,
                "a window: an id such as 0x2a0f1c or part of a title",
                &format!("{verb} Notepad"),
            )?;
            m.insert(verb.into(), json!(w));
        }
        "menu" => {
            const EX: &str = "menu Notepad File \"Save As...\"";
            let w = c.fixed("menu", "a window and the names of a menu path", EX)?;
            let mut path = vec![c.fixed("menu", "the name of a menu after the window", EX)?];
            while let Some(name) = c.peek() {
                if c.outer_option()? {
                    continue;
                }
                if name == "then" || name.starts_with("--") {
                    break;
                }
                path.push(name);
                c.at += 1;
            }
            m.insert("menu".into(), json!(w));
            m.insert("path".into(), json!(path));
        }
        "open" => {
            let t = c.fixed("open", "an app, a file or a URL", "open notepad")?;
            m.insert("open".into(), json!(t));
        }
        "wait" => {
            let ms: u64 = c.number("wait", "a number of milliseconds", "wait 500")?;
            m.insert("wait".into(), json!(ms));
        }
        "wait-for" | "wait_for" => {
            let (until, timeout) = condition(c, "wait-for", true)?;
            m.insert("wait_for".into(), until);
            if let Some(ms) = timeout {
                m.insert("timeout_ms".into(), json!(ms));
            }
        }
        "paste" => {
            let text = c.fixed("paste", "the text to paste", "paste hello --into e5")?;
            m.insert("paste".into(), json!(text));
            own = &["--into"];
        }
        other => {
            return Err(format!(
            "`{other}` is not a step; use one of: {VERBS}. Example: act click e12 then key enter"
        ))
        }
    }
    loop {
        match c.peek() {
            None | Some("then") => break,
            Some(flag) if own.contains(&flag) => match flag {
                "--right" | "--middle" => {
                    c.at += 1;
                    if m.insert("button".into(), json!(&flag[2..])).is_some() {
                        return Err(match verb {
                            "drag" => "--right is given twice".into(),
                            _ => "click takes one of --right and --middle, not both".into(),
                        });
                    }
                }
                "--with" => {
                    let keys = c.value("--with", "click e12 --with ctrl")?;
                    if m.insert("with".into(), json!(keys)).is_some() {
                        return Err("--with is given twice; join the keys, as in ctrl+shift".into());
                    }
                }
                "--double" | "--triple" => {
                    c.at += 1;
                    let count = if flag == "--double" { 2 } else { 3 };
                    if m.insert("count".into(), json!(count)).is_some() {
                        return Err("click takes one of --double and --triple, not both".into());
                    }
                }
                _ => {
                    let r = c.value("--into", "type hello --into e5")?;
                    if m.insert("into".into(), json!(r)).is_some() {
                        return Err("--into is given twice".into());
                    }
                }
            },
            Some(token) => {
                if c.outer_option()? {
                    continue;
                }
                return Err(format!(
                    "unexpected `{token}` after the {verb} step; separate steps with the word then, and put a text of several words in quotes"
                ));
            }
        }
    }
    Ok(Value::Object(m))
}

/// The steps of `deskhawk act ...`, as the JSON the `act` tool takes, and
/// the command's own options found among them.
pub fn act(tokens: &[String], outer: &Outer) -> Result<(Vec<Value>, Vec<Found>), String> {
    let mut c = Cursor {
        tokens,
        at: 0,
        outer,
        found: Vec::new(),
    };
    let mut list = Vec::new();
    let mut checked = Vec::new();
    while c.outer_option()? {}
    while c.peek().is_some() {
        let value = step(&mut c)?;
        let number = list.len() + 1;
        let step = steps::step(&value, list.len())
            .map_err(|e| format!("step {number}: {}", e.message()))?;
        checked.push(step);
        list.push(value);
        if c.peek() == Some("then") {
            c.at += 1;
            if c.peek().is_none() {
                return Err("nothing follows the last `then`".into());
            }
        }
    }
    if list.len() > deskhawk_core::MAX_STEPS {
        return Err(format!(
            "{} steps are too many: one act takes at most {}",
            list.len(),
            deskhawk_core::MAX_STEPS
        ));
    }
    steps::check_time(&checked)?;
    Ok((list, c.found))
}

/// The condition of `deskhawk wait ...`, as the JSON the `wait` tool takes,
/// the `--timeout` if given, and the command's own options.
pub fn wait(tokens: &[String], outer: &Outer) -> Result<(Value, Option<u64>, Vec<Found>), String> {
    let mut c = Cursor {
        tokens,
        at: 0,
        outer,
        found: Vec::new(),
    };
    while c.outer_option()? {}
    let (until, timeout) = condition(&mut c, "wait", false)?;
    steps::until(&until, "until").map_err(|e| e.message())?;
    Ok((until, timeout, c.found))
}

#[cfg(test)]
mod tests {
    use super::*;

    const OUTER: Outer = Outer {
        valued: &["--client", "--json"],
        flags: &["--keep-going", "--fake"],
    };

    fn words(line: &[&str]) -> Vec<String> {
        line.iter().map(|s| s.to_string()).collect()
    }

    fn steps_of(line: &[&str]) -> Vec<Value> {
        act(&words(line), &OUTER)
            .unwrap_or_else(|e| panic!("{line:?}: {e}"))
            .0
    }

    fn one(line: &[&str]) -> Value {
        let mut list = steps_of(line);
        assert_eq!(list.len(), 1, "{line:?}");
        list.remove(0)
    }

    fn mistake(line: &[&str]) -> String {
        match act(&words(line), &OUTER) {
            Ok(v) => panic!("{line:?} was accepted: {v:?}"),
            Err(e) => e,
        }
    }

    #[test]
    fn every_verb() {
        assert_eq!(one(&["click", "e12"]), json!({"click": "e12"}));
        assert_eq!(
            one(&["click", "120,300"]),
            json!({"click": {"x": 120, "y": 300}})
        );
        assert_eq!(one(&["click", "-5,0"]), json!({"click": {"x": -5, "y": 0}}));
        assert_eq!(
            one(&["click", "e12", "--right", "--double"]),
            json!({"click": "e12", "button": "right", "count": 2})
        );
        assert_eq!(
            one(&["click", "e12", "--triple", "--middle"]),
            json!({"click": "e12", "button": "middle", "count": 3})
        );
        assert_eq!(
            one(&["click", "e12", "--with", "ctrl+shift", "--right"]),
            json!({"click": "e12", "button": "right", "with": "ctrl+shift"})
        );
        assert_eq!(one(&["hover", "e12"]), json!({"hover": "e12"}));
        assert_eq!(
            one(&["hover", "120,300"]),
            json!({"hover": {"x": 120, "y": 300}})
        );
        assert_eq!(
            one(&["drag", "e3", "to", "e9"]),
            json!({"drag": "e3", "to": "e9"})
        );
        assert_eq!(
            one(&["drag", "10,20", "to", "e9", "via", "30,40", "via", "-5,6", "--right"]),
            json!({
                "drag": {"x": 10, "y": 20}, "to": "e9",
                "via": [{"x": 30, "y": 40}, {"x": -5, "y": 6}], "button": "right"
            })
        );
        assert_eq!(
            one(&["hold", "ctrl+space", "800"]),
            json!({"hold": "ctrl+space", "ms": 800})
        );
        assert_eq!(one(&["invoke", "e3"]), json!({"invoke": "e3"}));
        assert_eq!(
            one(&["set", "e5", "hello world"]),
            json!({"set": "e5", "text": "hello world"})
        );
        assert_eq!(one(&["set", "e5", ""]), json!({"set": "e5", "text": ""}));
        assert_eq!(one(&["type", "hello"]), json!({"type": "hello"}));
        assert_eq!(
            one(&["type", "hello", "--into", "e5"]),
            json!({"type": "hello", "into": "e5"})
        );
        assert_eq!(one(&["key", "ctrl+s"]), json!({"key": "ctrl+s"}));
        assert_eq!(
            one(&["scroll", "e9", "3"]),
            json!({"scroll": "e9", "dy": 3})
        );
        assert_eq!(
            one(&["scroll", "e9", "-3", "2"]),
            json!({"scroll": "e9", "dy": -3, "dx": 2})
        );
        assert_eq!(
            one(&["scroll", "400,500", "0", "-1"]),
            json!({"scroll": {"x": 400, "y": 500}, "dy": 0, "dx": -1})
        );
        assert_eq!(one(&["toggle", "e4"]), json!({"toggle": "e4"}));
        assert_eq!(
            one(&["toggle", "e4", "on"]),
            json!({"toggle": "e4", "to": true})
        );
        assert_eq!(
            one(&["toggle", "e4", "off"]),
            json!({"toggle": "e4", "to": false})
        );
        assert_eq!(one(&["select", "e7"]), json!({"select": "e7"}));
        assert_eq!(one(&["expand", "e8"]), json!({"expand": "e8"}));
        assert_eq!(one(&["collapse", "e8"]), json!({"collapse": "e8"}));
        assert_eq!(one(&["focus", "Save As"]), json!({"focus": "Save As"}));
        assert_eq!(one(&["focus", "0x2a0f1c"]), json!({"focus": "0x2a0f1c"}));
        assert_eq!(
            one(&["resize", "Save As", "800x600"]),
            json!({"resize": "Save As", "w": 800, "h": 600})
        );
        assert_eq!(
            one(&["move", "0x2a0f1c", "-1500,40"]),
            json!({"move": "0x2a0f1c", "x": -1500, "y": 40})
        );
        assert_eq!(
            one(&["maximize", "Save As"]),
            json!({"maximize": "Save As"})
        );
        assert_eq!(
            one(&["minimize", "focused"]),
            json!({"minimize": "focused"})
        );
        assert_eq!(one(&["restore", "Save As"]), json!({"restore": "Save As"}));
        assert_eq!(
            one(&["menu", "Notepad", "File", "Save As..."]),
            json!({"menu": "Notepad", "path": ["File", "Save As..."]})
        );
        assert_eq!(one(&["open", "notepad"]), json!({"open": "notepad"}));
        assert_eq!(one(&["wait", "500"]), json!({"wait": 500}));
        assert_eq!(
            one(&["wait-for", "change"]),
            json!({"wait_for": {"change": true}})
        );
        assert_eq!(
            one(&["wait-for", "text", "Saved", "--timeout", "5000"]),
            json!({"wait_for": {"text": "Saved"}, "timeout_ms": 5000})
        );
        assert_eq!(
            one(&["paste", "two\nlines"]),
            json!({"paste": "two\nlines"})
        );
        assert_eq!(
            one(&["paste", "then", "--into", "e5"]),
            json!({"paste": "then", "into": "e5"})
        );
    }

    #[test]
    fn every_condition() {
        let cond = |line: &[&str]| {
            let (until, timeout, found) =
                wait(&words(line), &OUTER).unwrap_or_else(|e| panic!("{line:?}: {e}"));
            assert!(found.is_empty());
            (until, timeout)
        };
        assert_eq!(cond(&["change"]), (json!({"change": true}), None));
        assert_eq!(cond(&["quiet", "300"]), (json!({"quiet_ms": 300}), None));
        assert_eq!(
            cond(&["element", "Save"]),
            (json!({"element": "Save"}), None)
        );
        assert_eq!(
            cond(&[
                "element",
                "Save",
                "--role",
                "button",
                "--gone",
                "--window",
                "Save As",
                "--timeout",
                "2000"
            ]),
            (
                json!({"element": "Save", "role": "button", "present": false, "window": "Save As"}),
                Some(2000)
            )
        );
        assert_eq!(
            cond(&["text", "Saved", "--window", "0x10"]),
            (json!({"text": "Saved", "window": "0x10"}), None)
        );
        assert_eq!(
            cond(&["window", "Save As"]),
            (json!({"window": "Save As"}), None)
        );
        assert_eq!(
            cond(&["window", "Save As", "--gone", "--timeout", "0"]),
            (json!({"window": "Save As", "present": false}), Some(0))
        );
        // Inside act, a condition ends at `then`.
        assert_eq!(
            steps_of(&["wait-for", "window", "Save As", "--gone", "then", "key", "enter"]),
            vec![
                json!({"wait_for": {"window": "Save As", "present": false}}),
                json!({"key": "enter"})
            ]
        );
        // In the wait command `then` has no meaning.
        assert!(wait(&words(&["change", "then"]), &OUTER)
            .unwrap_err()
            .contains("unexpected `then`"));
    }

    #[test]
    fn then_separates_steps() {
        assert_eq!(
            steps_of(&[
                "click",
                "e12",
                "then",
                "type",
                "hello world",
                "--into",
                "e31",
                "then",
                "key",
                "enter"
            ]),
            vec![
                json!({"click": "e12"}),
                json!({"type": "hello world", "into": "e31"}),
                json!({"key": "enter"})
            ]
        );
        assert!(steps_of(&[]).is_empty());
    }

    #[test]
    fn the_names_of_a_menu_path_end_at_then_or_an_option() {
        assert_eq!(
            steps_of(&["menu", "Notepad", "File", "Save", "then", "key", "enter"]),
            vec![
                json!({"menu": "Notepad", "path": ["File", "Save"]}),
                json!({"key": "enter"})
            ]
        );
        assert_eq!(
            one(&["menu", "Notepad", "File", "--keep-going", "Save"]),
            json!({"menu": "Notepad", "path": ["File", "Save"]})
        );
        // The first name is text whatever it is.
        assert_eq!(
            one(&["menu", "Notepad", "then"]),
            json!({"menu": "Notepad", "path": ["then"]})
        );
        assert!(mistake(&["menu", "Notepad", "File", "--kepe-going"])
            .starts_with("unexpected `--kepe-going` after the menu step"));
        assert!(mistake(&["menu", "Notepad"]).starts_with("menu needs the name of a menu"));
        assert!(mistake(&["menu"]).starts_with("menu needs a window"));
        assert!(mistake(&["menu", "Notepad", "1", "2", "3", "4", "5", "6"])
            .contains("must hold 1 to 5 names, got 6"));
    }

    #[test]
    fn a_window_step_with_a_mistake_shows_how_it_is_written() {
        for (line, starts) in [
            (&["resize", "Notepad"][..], "resize needs the new size"),
            (&["resize", "Notepad", "800"], "resize needs a size"),
            (&["resize", "Notepad", "800x"], "resize needs a size"),
            (&["resize", "Notepad", "0x600"], "step 1: steps[0].w"),
            (&["resize", "*", "800x600"], "step 1: steps[0].resize"),
            (&["move", "Notepad"], "move needs a point X,Y"),
            (&["move", "Notepad", "100x50"], "move needs a point X,Y"),
            (&["move", "Notepad", "100", "50"], "move needs a point X,Y"),
            (&["maximize"], "maximize needs a window"),
            (&["minimize"], "minimize needs a window"),
            (&["restore"], "restore needs a window"),
            (
                &["restore", "Notepad", "now"],
                "unexpected `now` after the restore",
            ),
        ] {
            let text = mistake(line);
            assert!(text.starts_with(starts), "{line:?}: {text}");
        }
    }

    #[test]
    fn text_that_is_then_or_looks_like_an_option_is_text() {
        assert_eq!(one(&["type", "then"]), json!({"type": "then"}));
        assert_eq!(
            one(&["set", "e5", "then"]),
            json!({"set": "e5", "text": "then"})
        );
        assert_eq!(
            steps_of(&[
                "type", "then", "then", "type", "--into", "--into", "e5", "then", "open", "then"
            ]),
            vec![
                json!({"type": "then"}),
                json!({"type": "--into", "into": "e5"}),
                json!({"open": "then"})
            ]
        );
        assert_eq!(
            one(&["type", "--keep-going"]),
            json!({"type": "--keep-going"})
        );
        assert_eq!(
            one(&["set", "e5", "--fake"]),
            json!({"set": "e5", "text": "--fake"})
        );
        assert_eq!(
            one(&["wait-for", "text", "then"]),
            json!({"wait_for": {"text": "then"}})
        );
        assert_eq!(one(&["focus", "then"]), json!({"focus": "then"}));
    }

    #[test]
    fn options_of_the_command_are_found_between_steps() {
        let (list, found) = act(
            &words(&[
                "--keep-going",
                "click",
                "e1",
                "--client",
                "a",
                "then",
                "key",
                "enter",
                "--json=steps.json",
                "--fake",
            ]),
            &OUTER,
        )
        .unwrap();
        assert_eq!(list, vec![json!({"click": "e1"}), json!({"key": "enter"})]);
        assert_eq!(
            found,
            vec![
                ("--keep-going".to_string(), None),
                ("--client".to_string(), Some("a".to_string())),
                ("--json".to_string(), Some("steps.json".to_string())),
                ("--fake".to_string(), None),
            ]
        );
        let (list, found) = act(&words(&["--json", "-"]), &OUTER).unwrap();
        assert!(list.is_empty());
        assert_eq!(found, vec![("--json".to_string(), Some("-".to_string()))]);
        let (_, _, found) = wait(&words(&["--client", "b", "change", "--fake"]), &OUTER).unwrap();
        assert_eq!(found.len(), 2);
        assert_eq!(
            act(&words(&["--client"]), &OUTER).unwrap_err(),
            "--client needs a value"
        );
    }

    #[test]
    fn each_kind_of_mistake() {
        assert!(mistake(&["press", "e1"])
            .starts_with("`press` is not a step; use one of: click, invoke"));
        assert!(mistake(&["click"]).starts_with("click needs a ref or a point X,Y"));
        assert!(mistake(&["set", "e5"]).starts_with("set needs the text after the ref"));
        assert!(mistake(&["type"]).starts_with("type needs the text to type"));
        assert!(mistake(&["type", "hi", "--into"]).starts_with("--into needs a value"));
        assert!(mistake(&["type", "hi", "--into", "e1", "--into", "e2"])
            .contains("--into is given twice"));
        assert!(mistake(&["scroll", "e9"]).starts_with("scroll needs a whole number of notches"));
        assert!(mistake(&["scroll", "e9", "down"]).contains("got `down`"));
        assert!(
            mistake(&["wait", "soon"]).contains("wait needs a number of milliseconds, got `soon`")
        );
        assert!(mistake(&["wait-for"]).starts_with("wait-for needs a condition"));
        assert!(mistake(&["wait-for", "silence"]).starts_with("`silence` is not a condition"));
        assert!(mistake(&["wait-for", "quiet", "long"]).contains("got `long`"));
        assert!(mistake(&["wait-for", "text", "x", "--timeout", "soon"])
            .contains("--timeout needs a number"));
        assert!(mistake(&["wait-for", "text", "x", "--gone"])
            .contains("unexpected `--gone` after `wait-for text`"));
        assert!(mistake(&["click", "e1", "--right", "--middle"]).contains("not both"));
        assert!(mistake(&["click", "e1", "--double", "--triple"]).contains("not both"));
        assert!(mistake(&["click", "e1", "--with"]).starts_with("--with needs a value"));
        assert!(mistake(&["click", "e1", "--with", "ctrl", "--with", "alt"])
            .starts_with("--with is given twice"));
        assert!(mistake(&["hover"]).starts_with("hover needs a ref or a point X,Y"));
        assert!(mistake(&["hover", "e1", "--right"]).starts_with("unexpected `--right`"));
        assert!(mistake(&["drag", "e1"]).starts_with("drag needs the word to"));
        assert!(mistake(&["drag", "e1", "e2"]).contains("got `e2`"));
        assert!(mistake(&["drag", "e1", "to"]).starts_with("drag needs a ref or a point X,Y after"));
        assert!(mistake(&["drag", "e1", "to", "e2", "via"]).starts_with("via needs a point X,Y"));
        assert!(mistake(&["drag", "e1", "to", "e2", "via", "e3"])
            .starts_with("step 1: steps[0].via[0]: must be a point"));
        assert!(mistake(&["drag", "e1", "to", "e2", "--middle"])
            .starts_with("unexpected `--middle` after the drag step"));
        assert!(mistake(&["drag", "e1", "to", "e2", "--right", "--right"])
            .contains("--right is given twice"));
        assert!(mistake(&["hold", "space"]).starts_with("hold needs a number of milliseconds"));
        assert!(mistake(&["hold", "space", "10001"]).starts_with("step 1: steps[0].ms"));
        // Together they take too long.
        let holds: Vec<&str> = std::iter::repeat_n(["hold", "space", "10000", "then"], 5)
            .flatten()
            .collect();
        assert!(mistake(&holds[..holds.len() - 1]).contains("not 50000"));
        assert!(mistake(&["paste"]).starts_with("paste needs the text to paste"));
        assert!(mistake(&["paste", "hi", "--into", "Name"]).starts_with("step 1: steps[0].into"));
        // Together they may take too long.
        let pastes: Vec<&str> = std::iter::repeat_n(["paste", "x", "then"], 6)
            .flatten()
            .collect();
        assert!(mistake(&pastes[..pastes.len() - 1]).contains("not 54000"));
        // Two steps without `then`, and a text of several words without quotes.
        assert!(mistake(&["click", "e1", "key", "enter"])
            .starts_with("unexpected `key` after the click step"));
        assert!(
            mistake(&["type", "hello", "world"]).contains("put a text of several words in quotes")
        );
        assert!(mistake(&["click", "e1", "then"]).contains("nothing follows the last `then`"));
        assert!(mistake(&["then", "click", "e1"]).starts_with("`then` is not a step"));
        assert!(mistake(&["click", "e1", "--colour"]).starts_with("unexpected `--colour`"));
        // What the tool itself would refuse is refused here, with the step's number.
        assert!(mistake(&["invoke", "Save"]).starts_with("step 1: steps[0].invoke"));
        assert!(mistake(&["click", "e1", "then", "toggle", "the box"])
            .starts_with("step 2: steps[1].toggle"));
        assert!(mistake(&["key", ""]).starts_with("step 1: steps[0].key"));
        let many: Vec<&str> = std::iter::repeat_n(["invoke", "e1", "then"], 33)
            .flatten()
            .collect();
        assert!(mistake(&many[..many.len() - 1]).contains("33 steps are too many"));
        // Conditions are checked the same way.
        let w = |line: &[&str]| wait(&words(line), &OUTER).unwrap_err();
        assert!(w(&[]).starts_with("wait needs a condition"));
        assert!(w(&["quiet", "0"]).starts_with("until.quiet_ms"));
        assert!(w(&["element", "Save", "--role", "knob"]).starts_with("until.role"));
        assert!(w(&["window"]).starts_with("wait window needs part of the window's title"));
        assert!(w(&["text", "a", "b"]).starts_with("unexpected `b` after `wait text`"));
    }
}
