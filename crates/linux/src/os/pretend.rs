//! A pretend program for the tests of this folder: it answers the calls of
//! AT-SPI over a connection of its own, with no bus and no desktop.
//!
//! What it answers is what programs made with GTK 4.14.5 answered on
//! 2026-12-24: a list tells the rows that it shows and selects by the number
//! among all that it holds, and a notebook does the same with its pages.

use std::collections::HashMap;
use std::os::unix::net::UnixStream;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use zbus::blocking::connection::Builder;
use zbus::blocking::{Connection, MessageIterator};
use zbus::message::Type;
use zbus::zvariant::{OwnedObjectPath, Value};
use zbus::{Guid, Message};

use super::bus::{self, A11y, ObjectRef};
use super::{LinuxSystem, Meta};
use crate::engine::{lock, Hub};
use crate::pairs::Pairs;
use crate::roles::{self, *};
use crate::session::SessionKind;
use crate::system::{Caps, Handle};
use crate::tree::NULL_PATH;
use crate::winlog::WindowIds;

const BUS: &str = ":1.7";

/// What the object at the top of the window is.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// Rows without an action.
    List,
    /// Tabs without an action.
    Notebook,
    /// Tabs that are buttons.
    Switcher,
}

pub struct Program {
    kind: Kind,
    /// Every row or page that there is, and whether it shows.
    items: Vec<(&'static str, bool)>,
    /// The number of the selected one, among all.
    selected: Option<usize>,
    /// A press shows after its item was asked for its states this often, as
    /// GTK 4 lets a button look pressed first.
    pressed: Option<(usize, u32)>,
    /// What happens while the program is asked to select something.
    pub meanwhile: Option<Box<dyn Fn() + Send>>,
    /// Each request that changes something.
    pub asked: Vec<String>,
}

impl Program {
    fn shown(&self) -> impl Iterator<Item = usize> + '_ {
        (0..self.items.len()).filter(|i| self.items[*i].1)
    }

    /// The name of what is selected.
    pub fn picked(&self) -> Option<&'static str> {
        self.selected.map(|i| self.items[i].0)
    }

    fn select(&mut self, item: usize) {
        // Hidden pages do not come to the front. Hidden rows are selected.
        if self.items.get(item).is_some_and(|i| i.1) || self.kind == Kind::List {
            self.selected = Some(item).filter(|i| *i < self.items.len());
        }
    }

    fn states(&self, path: &str) -> u64 {
        let there = STATE_ENABLED | STATE_SENSITIVE | STATE_SHOWING | STATE_VISIBLE;
        match item_of(path) {
            Some(item) if self.selected == Some(item) => there | STATE_SELECTED,
            _ => there,
        }
    }
}

fn path(item: usize) -> String {
    format!("/item/{item}")
}

fn item_of(path: &str) -> Option<usize> {
    path.strip_prefix("/item/")?.parse().ok()
}

fn object(path: &str) -> ObjectRef {
    let path = OwnedObjectPath::try_from(path).unwrap();
    (BUS.to_string(), path)
}

/// Answer one call. `None` is the error for what is not offered.
fn answer(conn: &Connection, call: &Message, p: &mut Program) -> Option<()> {
    let head = call.header();
    let at = head.path()?.as_str().to_string();
    let item = item_of(&at);
    let body = call.body();
    let number = || body.deserialize::<i32>().ok();
    let list_role = match p.kind {
        Kind::List => ROLE_LIST,
        _ => ROLE_PAGE_TAB_LIST,
    };
    macro_rules! say {
        ($what:expr) => {
            conn.reply(&head, &$what).ok()
        };
    }
    match head.member()?.as_str() {
        "Get" => {
            let (_, property) = body.deserialize::<(&str, &str)>().ok()?;
            let shown = p.shown().count() as i32;
            say!(match property {
                "IsEnabled" => Value::from(true),
                "ToolkitName" => Value::from("GTK"),
                "Version" => Value::from("4.14.5"),
                "Name" => Value::from(item.map_or("", |i| p.items[i].0)),
                "ChildCount" => Value::from(shown),
                "NActions" if item.is_some() => Value::from((p.kind == Kind::Switcher) as i32),
                "Parent" if item.is_some() => Value::from(object("/list")),
                "Parent" => Value::from(object("/window")),
                _ => return None,
            })
        }
        "GetRole" => say!(match (at.as_str(), p.kind) {
            ("/window", _) => ROLE_FRAME,
            ("/list", _) => list_role,
            (_, Kind::List) => ROLE_LIST_ITEM,
            _ => ROLE_PAGE_TAB,
        }),
        "GetState" => {
            let states = p.states(&at);
            match p.pressed.take() {
                Some((pressed, 0)) => p.select(pressed),
                Some((pressed, looks)) => p.pressed = Some((pressed, looks - 1)),
                None => {}
            }
            say!(vec![states as u32, (states >> 32) as u32])
        }
        "GetInterfaces" => say!(match at.as_str() {
            "/list" => vec![bus::ACCESSIBLE, bus::COMPONENT, bus::SELECTION],
            _ => vec![bus::ACCESSIBLE, bus::COMPONENT, bus::ACTION],
        }),
        "GetChildren" => {
            let paths: Vec<String> = match at.as_str() {
                "/window" => vec!["/list".into()],
                "/list" => p.shown().map(path).collect(),
                _ => Vec::new(),
            };
            say!(paths.iter().map(|c| object(c)).collect::<Vec<_>>())
        }
        "GetExtents" => say!((0, item.unwrap_or(0) as i32 * 20, 100, 20)),
        "GetIndexInParent" => say!(p.shown().position(|i| Some(i) == item)? as i32),
        "GetName" => say!("select"),
        "IsChildSelected" => {
            let asked = usize::try_from(number()?).ok()?;
            if p.kind == Kind::List && asked >= p.items.len() {
                return None;
            }
            say!(p.selected == Some(asked))
        }
        "GetSelectedChild" => {
            let tab = p.selected.filter(|i| p.items[*i].1).map(path);
            say!(object(tab.as_deref().unwrap_or(NULL_PATH)))
        }
        "SelectChild" => {
            let asked = usize::try_from(number()?).ok()?;
            p.asked.push(format!("select {asked}"));
            if let Some(happens) = &p.meanwhile {
                happens();
            }
            p.select(asked);
            say!(true)
        }
        "DoAction" => {
            p.asked.push(format!("press {}", p.items[item?].0));
            p.pressed = Some((item?, 3));
            say!(true)
        }
        _ => None,
    }
}

/// The engine's Linux side, connected to a pretend program with one window.
pub struct Pretend {
    pub sys: LinuxSystem,
    pub program: Arc<Mutex<Program>>,
    pub window: u64,
}

impl Pretend {
    pub fn new(kind: Kind, items: &[(&'static str, bool)], selected: Option<usize>) -> Pretend {
        let program = Arc::new(Mutex::new(Program {
            kind,
            items: items.to_vec(),
            selected,
            pressed: None,
            meanwhile: None,
            asked: Vec::new(),
        }));
        let (ours, theirs) = UnixStream::pair().unwrap();
        let answers = Arc::clone(&program);
        let (listens, is_listening) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let guid = Guid::generate();
            let conn = Builder::async_io_unix_stream(theirs).server(guid).unwrap();
            let conn = conn.p2p().build().unwrap();
            let calls = MessageIterator::from(&conn);
            listens.send(()).unwrap();
            for call in calls.map_while(Result::ok) {
                if call.message_type() != Type::MethodCall {
                    continue;
                }
                if answer(&conn, &call, &mut lock(&answers)).is_none() {
                    let none = "org.freedesktop.DBus.Error.UnknownMethod";
                    let _ = conn.reply_error(&call.header(), none, &"no");
                }
            }
        });
        let conn = Builder::async_io_unix_stream(ours).p2p();
        let conn = conn.method_timeout(Duration::from_secs(5)).build().unwrap();
        // A call that comes before the program listens would get no answer.
        is_listening.recv().unwrap();
        let mut ids = WindowIds::default();
        let window = ids.id_for(&Handle::new(BUS, "/window"));
        let sys = LinuxSystem {
            kind: SessionKind::Wayland,
            hub: Hub::new(0, 16),
            a11y: A11y::over(conn),
            ids: Arc::new(Mutex::new(ids)),
            x: None,
            watch: None,
            events: None,
            caps: Caps::default(),
            meta: Mutex::new(HashMap::from([(window, Meta::default())])),
            pairs: Mutex::new(Pairs::default()),
            last: Mutex::new(HashMap::new()),
            enabled: Mutex::new(None),
            tracked: Mutex::new(HashMap::new()),
            toolkits: Mutex::new(HashMap::new()),
        };
        Pretend {
            sys,
            program,
            window,
        }
    }

    /// The handle of the row or tab with this name.
    pub fn item(&self, name: &str) -> Handle {
        let program = lock(&self.program);
        let item = program.items.iter().position(|i| i.0 == name).unwrap();
        Handle::new(BUS, path(item))
    }

    pub fn list(&self) -> Handle {
        Handle::new(BUS, "/list")
    }
}

#[test]
fn the_states_of_the_pretend_program_go_over_the_wire_whole() {
    let p = Pretend::new(Kind::List, &[("One", true)], Some(0));
    let told = p.sys.states(&p.item("One")).unwrap();
    assert_ne!(told & roles::STATE_SELECTED, 0);
    assert_eq!(told & roles::STATE_SELECTABLE, 0);
}
