//! A pretend program for the tests of this folder: it answers the calls of
//! AT-SPI over a connection of its own, with no bus and no desktop.
//!
//! What it answers is what programs made with GTK 4.14.5 answered on
//! 2026-12-24: a list tells the rows that it shows and selects by the number
//! among all that it holds, and a notebook does the same with its pages. The
//! table does as a list of GTK 3.24.41 did on that day: it tells which cell is
//! at a point, and a cell that is out of sight has no place.

use std::collections::HashMap;
use std::os::unix::net::UnixStream;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use deskhawk_core::Rect;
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
    /// Rows of a GTK 3 list, with one cell each: see [`Program::top`].
    Table,
    /// A view that takes the focus and tells nothing of what it shows.
    View,
}

/// The place of the table. The column headers are as high as one row.
pub const TABLE: Rect = Rect {
    x: 0,
    y: 0,
    w: 100,
    h: 100,
};
const ROW: i32 = 20;

pub struct Program {
    kind: Kind,
    /// Every row or page that there is, and whether it shows.
    items: Vec<(&'static str, bool)>,
    /// The number of the selected one, among all.
    pub selected: Option<usize>,
    /// A press shows after its item was asked for its states this often, as
    /// GTK 4 lets a button look pressed first.
    pressed: Option<(usize, u32)>,
    /// The first row of a table that shows, below its headers.
    pub top: usize,
    /// What happens while the program is asked to select something.
    pub meanwhile: Option<Box<dyn Fn() + Send>>,
    /// So many rows of a table are selected besides that one.
    pub others_selected: i32,
    /// How many cells a table was asked for.
    pub cells_told: usize,
    /// Each request that changes something.
    pub asked: Vec<String>,
    /// It says that its window is the active one.
    pub in_front: bool,
    /// The names on the bus and those it can start. With none, nobody tells.
    pub services: Vec<&'static str>,
    /// It is busy for so long before it answers a request, the last one first.
    pub busy: Vec<Duration>,
}

impl Program {
    fn shown(&self) -> impl Iterator<Item = usize> + '_ {
        (0..self.items.len()).filter(|i| self.items[*i].1)
    }

    /// The name of what is selected.
    pub fn picked(&self) -> Option<&'static str> {
        self.selected.map(|i| self.items[i].0)
    }

    /// The place of a row of the table.
    fn row_place(&self, item: usize) -> (i32, i32, i32, i32) {
        let below = (item as i32 - self.top as i32) * ROW + ROW;
        if (ROW..TABLE.h).contains(&below) {
            (0, below, TABLE.w, ROW)
        } else {
            (i32::MIN, i32::MIN, TABLE.w, ROW)
        }
    }

    fn row_at(&self, y: i32) -> Option<usize> {
        let row = usize::try_from(y / ROW - 1).ok()? + self.top;
        (row < self.items.len()).then_some(row)
    }

    fn select(&mut self, item: usize) {
        // Hidden pages do not come to the front. Hidden rows are selected.
        if self.items.get(item).is_some_and(|i| i.1) || self.kind == Kind::List {
            self.selected = Some(item).filter(|i| *i < self.items.len());
        }
    }

    fn states(&self, path: &str) -> u64 {
        let there = STATE_ENABLED | STATE_SENSITIVE | STATE_SHOWING | STATE_VISIBLE;
        if path == "/list" && self.kind == Kind::Table {
            return there | STATE_MANAGES_DESCENDANTS;
        }
        if path == "/window" && self.in_front {
            return there | STATE_ACTIVE;
        }
        if path == "/list" && self.kind == Kind::View {
            return there | STATE_FOCUSABLE;
        }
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
    // What the session answers does not wait for the program.
    let session = at == "/org/a11y/bus" || at == bus::DBUS_PATH;
    if let Some(time) = (!session).then(|| p.busy.pop()).flatten() {
        std::thread::sleep(time);
    }
    let item = item_of(&at);
    let body = call.body();
    let number = || body.deserialize::<i32>().ok();
    let list_role = match p.kind {
        Kind::List => ROLE_LIST,
        Kind::Table => ROLE_TABLE,
        Kind::View => ROLE_PANEL,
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
                "Version" if matches!(p.kind, Kind::Table | Kind::View) => Value::from("3.24.41"),
                "Version" => Value::from("4.14.5"),
                "NRows" if p.kind == Kind::Table => Value::from(p.items.len() as i32),
                "NColumns" if p.kind == Kind::Table => Value::from(1),
                "NSelectedRows" if p.kind == Kind::Table => {
                    Value::from(p.selected.map_or(0, |_| 1) + p.others_selected)
                }
                "Position" if p.kind == Kind::Table => Value::from((item? as i32, 0)),
                "Table" if p.kind == Kind::Table => Value::from(object("/list")),
                "Name" => Value::from(item.map_or("", |i| p.items[i].0)),
                "ChildCount" => Value::from(shown),
                "NActions" if item.is_some() => Value::from(match p.kind {
                    Kind::Switcher => 1,
                    Kind::Table => 3,
                    _ => 0,
                }),
                "Parent" if item.is_some() => Value::from(object("/list")),
                "Parent" => Value::from(object("/window")),
                _ => return None,
            })
        }
        "GetRole" => say!(match (at.as_str(), p.kind) {
            (bus::ROOT_PATH, _) => ROLE_APPLICATION,
            ("/window", _) => ROLE_FRAME,
            ("/list", _) => list_role,
            (_, Kind::List) => ROLE_LIST_ITEM,
            (_, Kind::Table) => ROLE_TABLE_CELL,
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
            "/list" if p.kind == Kind::View => vec![bus::ACCESSIBLE, bus::COMPONENT],
            "/list" => vec![bus::ACCESSIBLE, bus::COMPONENT, bus::SELECTION],
            _ if p.kind == Kind::Table => {
                vec![bus::ACCESSIBLE, bus::COMPONENT, bus::ACTION, bus::TEXT]
            }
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
        "GetExtents" => say!(match (at.as_str(), item) {
            ("/window" | "/list", _) if matches!(p.kind, Kind::Table | Kind::View) =>
                (TABLE.x, TABLE.y, TABLE.w, TABLE.h),
            (_, Some(item)) if p.kind == Kind::Table => p.row_place(item),
            _ => (0, item.unwrap_or(0) as i32 * 20, 100, 20),
        }),
        "GetAccessibleAt" => {
            let (row, _) = body.deserialize::<(i32, i32)>().ok()?;
            p.cells_told += 1;
            say!(object(&path(usize::try_from(row).ok()?)))
        }
        "GetAccessibleAtPoint" if p.kind == Kind::Table => {
            let (_, y, _) = body.deserialize::<(i32, i32, u32)>().ok()?;
            let row = p.row_at(y).map(path);
            say!(object(row.as_deref().unwrap_or(NULL_PATH)))
        }
        "ListNames" | "ListActivatableNames" if !p.services.is_empty() => say!(p.services),
        "GetIndexInParent" => say!(p.shown().position(|i| Some(i) == item)? as i32),
        "GetName" if p.kind == Kind::Table => {
            let names = ["expand or contract", "edit", "activate"];
            say!(*names.get(usize::try_from(number()?).ok()?)?)
        }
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
        "DoAction" if p.kind == Kind::Table => {
            p.asked.push(format!("{} {}", number()?, p.items[item?].0));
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

const PATIENT: Duration = Duration::from_secs(5);

/// One connection to the program, on which a call may take this long. The
/// program answers one request after the other, on whichever it comes.
fn connect(program: &Arc<Mutex<Program>>, timeout: Duration) -> Connection {
    let (ours, theirs) = UnixStream::pair().unwrap();
    let answers = Arc::clone(program);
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
    let conn = conn.method_timeout(timeout).build().unwrap();
    // A call that comes before the program listens would get no answer.
    is_listening.recv().unwrap();
    conn
}

/// The engine's Linux side, connected to a pretend program with one window.
pub struct Pretend {
    pub sys: LinuxSystem,
    pub program: Arc<Mutex<Program>>,
    pub window: u64,
}

impl Pretend {
    pub fn new(kind: Kind, items: &[(&'static str, bool)], selected: Option<usize>) -> Pretend {
        Pretend::with(kind, items, selected, PATIENT)
    }

    /// The same where a short question may take `fast`.
    pub fn with(
        kind: Kind,
        items: &[(&'static str, bool)],
        selected: Option<usize>,
        fast: Duration,
    ) -> Pretend {
        let program = Arc::new(Mutex::new(Program {
            kind,
            items: items.to_vec(),
            selected,
            pressed: None,
            top: 0,
            others_selected: 0,
            cells_told: 0,
            meanwhile: None,
            asked: Vec::new(),
            in_front: false,
            services: Vec::new(),
            busy: Vec::new(),
        }));
        let fast = connect(&program, fast);
        let slow = connect(&program, PATIENT);
        let mut ids = WindowIds::default();
        let window = ids.id_for(&Handle::new(BUS, "/window"));
        let sys = LinuxSystem {
            kind: SessionKind::Wayland,
            hub: Hub::new(0, 16),
            a11y: A11y::over(fast, slow),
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
