//! The general pasteboard, behind `crate::board::Calls`.
//!
//! Not run on macOS.
//!
//! An item that was read belongs to the pasteboard as it was then and cannot
//! be put back. So its data is copied out, and new items are made to write.

use deskhawk_core::{Error, Result};
use deskhawk_scene::lend::{self, Waits};
use deskhawk_scene::paste::{Clipboard, Lent};
use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2_app_kit::{
    NSPasteboard, NSPasteboardContentsOptions, NSPasteboardItem, NSPasteboardWriting,
};
use objc2_foundation::{NSArray, NSData, NSString};

use crate::board::{self, Calls, Item};

/// The pasteboard that copy and paste use.
#[derive(Clone, Copy)]
pub(crate) struct General;

fn names(types: &NSArray<NSString>) -> Vec<String> {
    let types = types.to_vec();
    types.iter().map(|name| name.to_string()).collect()
}

fn items() -> Option<Vec<Retained<NSPasteboardItem>>> {
    let items = NSPasteboard::generalPasteboard().pasteboardItems()?;
    Some(items.to_vec())
}

impl Calls for General {
    fn count(&self) -> i64 {
        NSPasteboard::generalPasteboard().changeCount() as i64
    }

    fn all_types(&self) -> Vec<String> {
        let types = NSPasteboard::generalPasteboard().types();
        types.map(|types| names(&types)).unwrap_or_default()
    }

    fn types(&self) -> Result<Vec<Vec<String>>> {
        let items = items().ok_or_else(|| Error::os("the system did not show the clipboard"))?;
        Ok(items.iter().map(|item| names(&item.types())).collect())
    }

    fn data(&self, item: usize, of: &str) -> Option<Vec<u8>> {
        let items = items()?;
        let data = items.get(item)?.dataForType(&NSString::from_str(of))?;
        Some(data.to_vec())
    }

    fn clear(&self) -> i64 {
        let board = NSPasteboard::generalPasteboard();
        // Not for the person's other devices. This holds until the next clear.
        // What it returns is the change count of this very clear. Asked for
        // afterwards, it could be that of a copy made in between.
        board.prepareForNewContentsWithOptions(NSPasteboardContentsOptions::CurrentHostOnly) as i64
    }

    fn write(&self, items: &[Item], count: i64) -> Result<()> {
        let failed = || Error::os("the clipboard did not take the content");
        let mut made: Vec<Retained<ProtocolObject<dyn NSPasteboardWriting>>> = Vec::new();
        for item in items {
            let new = NSPasteboardItem::new();
            for (name, data) in item {
                if !new.setData_forType(&NSData::with_bytes(data), &NSString::from_str(name)) {
                    return Err(failed());
                }
            }
            made.push(ProtocolObject::from_retained(new));
        }
        let board = NSPasteboard::generalPasteboard();
        // Making the items took a while, and `writeObjects` is not documented
        // to fail when another program has copied since `clear`. Nothing locks
        // the pasteboard, so a short gap remains.
        if board.changeCount() as i64 == count
            && board.writeObjects(&NSArray::from_retained_slice(&made))
        {
            Ok(())
        } else {
            Err(failed())
        }
    }
}

impl Clipboard for General {
    fn lend(&self, text: &str) -> Result<Box<dyn Lent + '_>> {
        Ok(Box::new(board::lend(self, text, Waits::DEFAULT)?))
    }
}

pub(crate) fn mark() -> Result<u64> {
    board::mark(&General)
}

/// From macOS 15.4 on the system may ask the person before it hands anything
/// over, and the call lasts until the answer.
pub(crate) fn text(mark: u64) -> Result<String> {
    lend::read(move || board::text(&General, mark))
}
