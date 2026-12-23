//! The items of a menu over AT-SPI: whether one opens a menu, its keyboard
//! shortcuts, and how it is opened, chosen and pressed.
//!
//! Sources, read 2026-12-22: the D-Bus interface descriptions of AT-SPI
//! 2.52, `Accessible.xml` (`GetRole`, `GetState`, `Parent`,
//! `GetIndexInParent`), `Action.xml` (`GetActions`: the name, the
//! description and the key binding of each action; `GetKeyBinding`: that of
//! one action, as "mnemonic;sequence;shortcut"), `Selection.xml`
//! (`SelectChild`).
//!
//! Run on 2026-12-22 with one GTK 3 and one Qt 5 program: see TESTING.md,
//! section 12.

use deskhawk_core::{Error, ErrorCode, Result};

use super::bus::{self, Args, Call, ObjectRef, Speed};
use super::LinuxSystem;
use crate::places::Counts;
use crate::roles::{self, ActionWant, MAX_NAME, ROLE_MENU_BAR};
use crate::roles::{STATE_CHECKED, STATE_SELECTED, STATE_SHOWING};
use crate::system::{Handle, MenuOp};
use crate::tree::NULL_PATH;

impl LinuxSystem {
    /// Does this item open a menu, by its role or its state?
    pub(super) fn is_submenu(&self, item: &Handle) -> Result<bool> {
        let call = Call::method(item, bus::ACCESSIBLE, "GetRole", Args::None);
        let reply = self.a11y.call(Speed::Fast, &call)?;
        let role = bus::body::<u32>(&Some(reply)).unwrap_or(0);
        Ok(roles::opens_menu(role, self.states(item)?))
    }

    pub(super) fn run_item(
        &self,
        item: &Handle,
        op: MenuOp,
        now: &dyn Fn() -> Result<()>,
    ) -> Result<()> {
        let want = match op {
            MenuOp::Open => ActionWant::OpenMenu,
            MenuOp::Close => ActionWant::CloseMenu,
            MenuOp::Press => ActionWant::Default,
        };
        self.do_action(item, want, now)
    }

    /// Is this an item of an app that runs what an item is for while it
    /// answers `DoAction`? An app that tells no toolkit is taken for none.
    pub(super) fn is_held_by_a_press(&self, item: &Handle) -> Result<bool> {
        let (name, version) = self.toolkit(&item.bus)?;
        Ok(roles::held_by_a_press(&name, &version))
    }

    /// Choose an item of an open menu through the menu it is in, and look
    /// that it is the chosen one: Enter presses whatever is chosen.
    pub(super) fn choose_item(&self, item: &Handle, now: &dyn Fn() -> Result<()>) -> Result<()> {
        let cannot = || Error::refused("the app cannot choose this item in its menu");
        let ask = |call: Call<'_>| self.a11y.call(Speed::Fast, &call).map(Some);
        let parent = ask(Call::get(item, bus::ACCESSIBLE, "Parent"))?;
        let parent = bus::property::<ObjectRef>(&parent).map(|p| bus::handle_of(&p));
        let menu = parent.filter(|p| p.path != NULL_PATH).ok_or_else(cannot)?;
        // An item in the menu bar is chosen there and not where keys go.
        let role = ask(Call::method(&menu, bus::ACCESSIBLE, "GetRole", Args::None))?;
        if bus::body::<u32>(&role).is_none_or(|role| role == ROLE_MENU_BAR) {
            return Err(cannot());
        }
        let call = Call::method(item, bus::ACCESSIBLE, "GetIndexInParent", Args::None);
        let index = bus::body::<i32>(&ask(call)?).filter(|index| *index >= 0);
        let index = Args::I32(index.ok_or_else(cannot)?);
        now()?;
        ask(Call::method(&menu, bus::SELECTION, "SelectChild", index))?;
        let chosen = STATE_SHOWING | STATE_SELECTED;
        if self.states(item)? & chosen != chosen {
            return Err(cannot());
        }
        Ok(())
    }

    /// An app made with Qt 5.15.13 gives the number of an item that is gone to
    /// the next one it makes (seen 2026-12-23), so the name is asked for too,
    /// and after the mark.
    pub(super) fn has_check_mark(&self, item: &Handle, name: &str) -> Result<bool> {
        let states = self.states(item)?;
        let call = Call::get(item, bus::ACCESSIBLE, "Name");
        let reply = self.a11y.call(Speed::Fast, &call)?;
        let is_called: Option<String> = bus::property(&Some(reply));
        if is_called.is_none_or(|is| !is.chars().take(MAX_NAME).eq(name.chars())) {
            return Err(Error::stale("another item has its number now"));
        }
        Ok(states & STATE_CHECKED != 0)
    }

    /// The key bindings of the item, each as the app wrote it, with a ";"
    /// between them. Fails only when the app does not answer in time.
    ///
    /// An app made with GTK 4.14.5 can end when it is asked for one (seen
    /// 2026-12-23 with a button), so none like it is asked. No item of its
    /// menu bar can be pressed anyway: they offer no action.
    pub(super) fn key_bindings(&self, item: &Handle) -> Result<String> {
        if self.counts(&item.bus)? != Counts::OnScreen {
            return Ok(String::new());
        }
        // Both, because apps differ: one made with Qt 5 leaves the bindings
        // of `GetActions` empty, and a GTK 3 item that is disabled lists no
        // action there.
        let list = Call::method(item, bus::ACTION, "GetActions", Args::None);
        let first = Call::method(item, bus::ACTION, "GetKeyBinding", Args::I32(0));
        let mut keys: Vec<String> = Vec::new();
        for call in [list, first] {
            let reply = match self.a11y.call(Speed::Fast, &call) {
                Ok(reply) => Some(reply),
                // An app without this method has no binding to tell. Any
                // other error says nothing about the item: it can be gone.
                Err(e) if e.code == ErrorCode::Refused => continue,
                Err(e) => return Err(e),
            };
            let actions = bus::body::<Vec<(String, String, String)>>(&reply);
            keys.extend(actions.unwrap_or_default().into_iter().map(|a| a.2));
            keys.extend(bus::body::<String>(&reply));
        }
        Ok(keys.join(";"))
    }
}
