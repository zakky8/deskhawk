//! The window list: Quartz says which windows exist and where, the
//! accessibility API adds what only the app knows (a title when the system
//! withholds it, and whether an off-screen window is minimized).
//!
//! Run on macOS in CI only, with the system Calculator and TextEdit open.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use deskhawk_core::{Error, Rect, Result, WindowInfo};
use objc2_app_kit::NSWorkspace;
use objc2_core_foundation::{CFDictionary, CFString, CFType, CGPoint, CGRect, CGSize};
use objc2_core_graphics::{
    kCGNullWindowID, kCGWindowAlpha, kCGWindowBounds, kCGWindowIsOnscreen, kCGWindowLayer,
    kCGWindowName, kCGWindowNumber, kCGWindowOwnerName, kCGWindowOwnerPID,
    CGRectMakeWithDictionaryRepresentation, CGWindowListCopyWindowInfo, CGWindowListOption,
};

use super::ax;
use super::read;
use crate::windows::{self, AxWindow, RawWindow, AX_BACKOFF, MIN_SIDE};

/// One list is reused for this long: a step asks for the list several times in a row.
const LIST_TTL: Duration = Duration::from_millis(30);
/// What an app said about its windows is reused this long when nothing
/// about its windows changed in the Quartz list.
const AX_TTL: Duration = Duration::from_secs(5);
/// The same, while the app's answer is the only source of a title.
const AX_TTL_TITLES: Duration = Duration::from_secs(1);
/// The most apps asked afresh in one look at the list.
const MAX_ASKED: usize = 8;

/// What identifies the state of one app's windows in the Quartz list.
type Signature = Vec<(u32, bool, Option<Rect>)>;

struct Asked {
    at: Instant,
    signature: Signature,
    /// `None`: the app did not answer.
    windows: Option<Vec<AxWindow>>,
}

#[derive(Default)]
pub(crate) struct WindowCache {
    list: Option<(Instant, Vec<WindowInfo>)>,
    asked: HashMap<u32, Asked>,
    /// Ids that were on screen in an earlier list.
    seen: HashSet<u32>,
    /// The apps whose word the last list needed and did not get.
    untold: HashSet<u32>,
}

fn rect_of(bounds: &CFType) -> Rect {
    let Some(dict) = bounds.downcast_ref::<CFDictionary>() else {
        return Rect::new(0, 0, 0, 0);
    };
    let mut r = CGRect {
        origin: CGPoint { x: 0.0, y: 0.0 },
        size: CGSize {
            width: 0.0,
            height: 0.0,
        },
    };
    // SAFETY: `dict` is a live dictionary and `r` a valid place for one rectangle.
    let ok = unsafe { CGRectMakeWithDictionaryRepresentation(Some(dict), &mut r) };
    if !ok {
        return Rect::new(0, 0, 0, 0);
    }
    ax::rect_from(
        Some((r.origin.x, r.origin.y)),
        Some((r.size.width, r.size.height)),
    )
}

/// The keys of a window's dictionary.
struct Keys {
    number: &'static CFString,
    owner_pid: &'static CFString,
    owner_name: &'static CFString,
    name: &'static CFString,
    layer: &'static CFString,
    alpha: &'static CFString,
    bounds: &'static CFString,
    is_onscreen: &'static CFString,
}

fn keys() -> Keys {
    // SAFETY: these are constant strings that CoreGraphics exports, valid for the whole process.
    unsafe {
        Keys {
            number: kCGWindowNumber,
            owner_pid: kCGWindowOwnerPID,
            owner_name: kCGWindowOwnerName,
            name: kCGWindowName,
            layer: kCGWindowLayer,
            alpha: kCGWindowAlpha,
            bounds: kCGWindowBounds,
            is_onscreen: kCGWindowIsOnscreen,
        }
    }
}

/// One Quartz list. `on_screen_only` gives the visible windows front to back.
fn quartz(on_screen_only: bool) -> Result<Vec<RawWindow>> {
    let option = if on_screen_only {
        CGWindowListOption::OptionOnScreenOnly
    } else {
        CGWindowListOption::OptionAll
    };
    let array = CGWindowListCopyWindowInfo(
        option | CGWindowListOption::ExcludeDesktopElements,
        kCGNullWindowID,
    )
    .ok_or_else(|| Error::os("the system gave no window list"))?;
    // SAFETY: the list holds one dictionary per window; each member is type-checked before use.
    let entries = unsafe { array.cast_unchecked::<CFType>() };
    let keys = keys();
    let mut out = Vec::with_capacity(entries.len());
    for entry in entries.to_vec() {
        let Some(dict) = entry.downcast_ref::<CFDictionary>() else {
            continue;
        };
        // SAFETY: the window dictionaries are keyed by strings and hold Core Foundation values.
        let dict = unsafe { dict.cast_unchecked::<CFString, CFType>() };
        let number = |key: &CFString| dict.get(key).and_then(|v| ax::as_f64(&v));
        let text = |key: &CFString| dict.get(key).and_then(|v| ax::as_string(&v));
        let (Some(id), Some(pid)) = (number(keys.number), number(keys.owner_pid)) else {
            continue;
        };
        if id < 1.0 || pid < 1.0 {
            continue;
        }
        let (layer, alpha, onscreen) = (
            number(keys.layer),
            number(keys.alpha),
            number(keys.is_onscreen),
        );
        let (title, app) = (text(keys.name), text(keys.owner_name));
        let rect = dict
            .get(keys.bounds)
            .map(|v| rect_of(&v))
            .unwrap_or_default();
        out.push(RawWindow {
            id: id as u32,
            pid: pid as u32,
            layer: layer.unwrap_or(0.0) as i32,
            rect,
            title,
            app: app.unwrap_or_default(),
            onscreen: on_screen_only || onscreen.is_some_and(|v| v != 0.0),
            alpha: alpha.unwrap_or(1.0),
        });
    }
    Ok(out)
}

fn is_candidate(w: &RawWindow) -> bool {
    w.layer == 0 && w.alpha > 0.0 && w.rect.w >= MIN_SIDE && w.rect.h >= MIN_SIDE
}

/// The process of the app in front.
fn front_pid(accessible: bool) -> Option<u32> {
    if accessible {
        if let Some(pid) = read::focused_app_pid() {
            return Some(pid);
        }
    }
    // The workspace's answer is kept current by the main run loop of the
    // host; in a host without one it can be out of date.
    let app = NSWorkspace::sharedWorkspace().frontmostApplication()?;
    let pid = app.processIdentifier();
    (pid > 0).then_some(pid as u32)
}

impl WindowCache {
    pub fn windows(&mut self, accessible: bool) -> Result<Vec<WindowInfo>> {
        if let Some((at, list)) = &self.list {
            if at.elapsed() < LIST_TTL {
                return Ok(list.clone());
            }
        }
        let onscreen = quartz(true)?;
        let all = quartz(false)?;

        // What each app's windows look like now, and whether the app is the
        // only one who can say more about them.
        let mut signatures: HashMap<u32, Signature> = HashMap::new();
        let mut needs_title: HashSet<u32> = HashSet::new();
        let mut needs_asking: Vec<u32> = Vec::new();
        let visible: HashSet<u32> = onscreen
            .iter()
            .filter(|w| is_candidate(w))
            .map(|w| w.id)
            .collect();
        for w in all.iter().filter(|w| is_candidate(w)) {
            let shown = visible.contains(&w.id);
            let untitled = shown && w.title.as_deref().unwrap_or("").is_empty();
            signatures
                .entry(w.pid)
                .or_default()
                .push((w.id, shown, untitled.then_some(w.rect)));
            if untitled {
                needs_title.insert(w.pid);
            }
            if (untitled || !shown) && !needs_asking.contains(&w.pid) {
                needs_asking.push(w.pid);
            }
        }
        for signature in signatures.values_mut() {
            signature.sort_by_key(|entry| entry.0);
        }

        let mut untold: HashSet<u32> = needs_asking.iter().copied().collect();
        let mut answers: HashMap<u32, Vec<AxWindow>> = HashMap::new();
        if accessible {
            let mut asked_now = 0usize;
            for pid in needs_asking {
                let signature = signatures.remove(&pid).unwrap_or_default();
                let reuse = self.asked.get(&pid).is_some_and(|a| match &a.windows {
                    None => a.at.elapsed() < AX_BACKOFF,
                    Some(_) => {
                        a.signature == signature
                            && a.at.elapsed()
                                < if needs_title.contains(&pid) {
                                    AX_TTL_TITLES
                                } else {
                                    AX_TTL
                                }
                    }
                });
                let mut current = reuse;
                if !reuse && asked_now < MAX_ASKED {
                    asked_now += 1;
                    let windows = read::app_windows(pid)
                        .ok()
                        .map(|(_, described, _)| described);
                    self.asked.insert(
                        pid,
                        Asked {
                            at: Instant::now(),
                            signature,
                            windows,
                        },
                    );
                    current = true;
                }
                // An answer that is out of date is not used: it could say
                // "not minimized" about a window that was just minimized.
                // Without an answer, `assemble` falls back on what was seen.
                if let Some(Asked {
                    windows: Some(list),
                    ..
                }) = self.asked.get(&pid).filter(|_| current)
                {
                    answers.insert(pid, list.clone());
                    untold.remove(&pid);
                }
            }
        }
        let alive: HashSet<u32> = all.iter().map(|w| w.pid).collect();
        self.asked.retain(|pid, _| alive.contains(pid));

        let list = windows::assemble(
            &onscreen,
            &all,
            front_pid(accessible),
            &answers,
            &self.seen,
            accessible,
        );

        let ids: HashSet<u32> = all.iter().map(|w| w.id).collect();
        self.seen.retain(|id| ids.contains(id));
        self.seen.extend(visible);
        self.untold = untold;
        self.list = Some((Instant::now(), list.clone()));
        Ok(list)
    }

    /// The apps that did not say, for the last list, what only they know of
    /// their windows.
    pub fn untold(&self) -> &HashSet<u32> {
        &self.untold
    }

    /// Did the last look find this window, listed or not? For one that was
    /// on screen before.
    pub fn still_has(&self, window: u64) -> bool {
        u32::try_from(window).is_ok_and(|id| self.seen.contains(&id))
    }

    /// Forget the last list, so the next look asks the system again.
    pub fn invalidate(&mut self) {
        self.list = None;
    }
}
