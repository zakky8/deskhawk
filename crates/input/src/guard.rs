//! The guard: the stop key and the person's own mouse and keyboard input.
//!
//! One thread with a message loop owns the stop hotkey and two low-level
//! hooks. The hooks only note the time of input that did not come from
//! software, and which keys it holds down; everything else happens on the
//! callers' threads.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use deskhawk_scene::keys::{self, VK_CONTROL, VK_F1, VK_LWIN, VK_MENU, VK_SHIFT};

use crate::{Error, ErrorCode, GuardConfig, Result};

/// The reason recorded when the stop hotkey is pressed.
const STOP_KEY_REASON: &str = "stop key";

// Hotkey modifier bits, as `RegisterHotKey` takes them.
const MOD_ALT: u32 = 0x1;
const MOD_CONTROL: u32 = 0x2;
const MOD_SHIFT: u32 = 0x4;
const MOD_WIN: u32 = 0x8;

/// When the person last used the mouse or keyboard, in [`now_ms`] time.
/// 0 means no such input has been seen. Written by the hooks.
static LAST_USER_INPUT: AtomicU64 = AtomicU64::new(0);

/// How many mouse and keyboard events the hooks have been shown, whoever
/// sent them. A number that grows proves the hooks are alive.
static EVENTS_SEEN: AtomicU64 = AtomicU64::new(0);

/// The keys the person holds down, by the virtual-key code the hook gives
/// (left and right modifiers apart). Written by the hook. A key-up can be
/// missed, on the lock screen for one, so it is only good for a key that was
/// forgotten just before: see [`forget_key`].
static PERSONS_KEYS: [AtomicBool; 256] = [const { AtomicBool::new(false) }; 256];

fn note_key(vk: u32, down: bool) {
    if let Some(key) = PERSONS_KEYS.get(vk as usize) {
        key.store(down, Ordering::SeqCst);
    }
}

/// From now on, [`persons_key`] tells about this key.
pub(crate) fn forget_key(vk: u16) {
    note_key(u32::from(vk), false);
}

/// Has the person pressed this key since [`forget_key`], and not let go?
pub(crate) fn persons_key(vk: u16) -> bool {
    PERSONS_KEYS
        .get(usize::from(vk))
        .is_some_and(|key| key.load(Ordering::SeqCst))
}

/// Milliseconds on a clock that only moves forward. Never 0.
fn now_ms() -> u64 {
    static EPOCH: OnceLock<Instant> = OnceLock::new();
    EPOCH.get_or_init(Instant::now).elapsed().as_millis() as u64 + 1
}

/// How long ago the person last used the mouse or keyboard, if ever.
fn idle_ms() -> Option<u64> {
    match LAST_USER_INPUT.load(Ordering::Acquire) {
        0 => None,
        last => Some(now_ms().saturating_sub(last)),
    }
}

/// What the guard's thread and its owner share.
struct Shared {
    stopped: AtomicBool,
    reason: Mutex<Option<String>>,
    /// The thread has the stop hotkey now.
    hotkey_registered: AtomicBool,
    /// How often the stop hotkey was pressed.
    presses: AtomicU64,
}

impl Shared {
    fn new() -> Self {
        Self {
            stopped: AtomicBool::new(false),
            reason: Mutex::new(None),
            hotkey_registered: AtomicBool::new(false),
            presses: AtomicU64::new(0),
        }
    }

    fn reason(&self) -> MutexGuard<'_, Option<String>> {
        // A panic while the lock was held cannot leave the reason half-written.
        self.reason
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Stop. The first reason given is the one kept.
    fn stop(&self, reason: &str) {
        let mut slot = self.reason();
        if slot.is_none() {
            *slot = Some(reason.to_owned());
        }
        self.stopped.store(true, Ordering::SeqCst);
    }

    /// The stop hotkey was pressed. It counts also when something else has
    /// stopped the guard already.
    fn pressed(&self) {
        self.presses.fetch_add(1, Ordering::SeqCst);
        self.stop(STOP_KEY_REASON);
    }
}

/// The modifier bits and virtual key of a stop hotkey, or `None` when the
/// chord is empty (no hotkey). A hotkey is one key with modifiers; a function
/// key may stand alone, any other key may not, because it would be taken away
/// from every app.
fn hotkey_parts(chord: &str) -> Result<Option<(u32, u32)>> {
    if chord.trim().is_empty() {
        return Ok(None);
    }
    let parsed = keys::parse_chord(chord)?;
    let mut modifiers = 0;
    let mut key = None;
    for k in parsed {
        if k.modifier {
            modifiers |= match k.vk {
                VK_CONTROL => MOD_CONTROL,
                VK_SHIFT => MOD_SHIFT,
                VK_MENU => MOD_ALT,
                VK_LWIN => MOD_WIN,
                _ => 0,
            };
        } else {
            key = Some(k.vk);
        }
    }
    let Some(vk) = key else {
        return Err(Error::invalid(format!(
            "stop hotkey {chord:?} needs a key that is not a modifier"
        )));
    };
    let function_key = (VK_F1..VK_F1 + 24).contains(&vk);
    if modifiers == 0 && !function_key {
        return Err(Error::invalid(format!(
            "stop hotkey {chord:?} needs ctrl, alt, shift or win with it"
        )));
    }
    Ok(Some((modifiers, vk as u32)))
}

/// The guard watches for the stop key and for the person's own input.
///
/// It owns one thread with a message loop. Dropping the last `Arc` stops the
/// thread and removes the hooks and the hotkey.
pub struct Guard {
    shared: Arc<Shared>,
    pause_ms: u64,
    #[cfg(windows)]
    worker: Mutex<imp::Worker>,
}

impl Guard {
    /// Start the guard. An unparsable `stop_hotkey` is `Invalid`. A hotkey
    /// that another program holds is tried again for
    /// [`deskhawk_core::stop_key::WAIT`]. That it stays held is not an error:
    /// the guard then goes on trying every [`deskhawk_core::stop_key::RETRY`]
    /// until it is stopped, and [`Guard::hotkey_registered`] tells how it is.
    pub fn start(config: GuardConfig) -> Result<Arc<Guard>> {
        let hotkey = hotkey_parts(&config.stop_hotkey)?;
        #[cfg(windows)]
        {
            Self::start_with(hotkey.map(imp::Hotkey::of_windows), &config)
        }
        #[cfg(not(windows))]
        {
            let _ = (hotkey, config);
            Err(Error::unsupported(
                "Guard::start: only built for Windows so far",
            ))
        }
    }

    /// The same with the hotkey as it is taken, which the tests replace.
    #[cfg(windows)]
    fn start_with(hotkey: Option<imp::Hotkey>, config: &GuardConfig) -> Result<Arc<Guard>> {
        let shared = Arc::new(Shared::new());
        // Start the clock before any hook can read it.
        now_ms();
        let worker = imp::start(hotkey, config.watch_input, shared.clone())?;
        Ok(Arc::new(Guard {
            shared,
            pause_ms: config.pause_ms,
            worker: Mutex::new(worker),
        }))
    }

    /// True once stopped by the hotkey or by [`Guard::stop`]. Never resets
    /// inside this process: a person resumes by restarting it.
    pub fn stopped(&self) -> bool {
        self.shared.stopped.load(Ordering::SeqCst)
    }

    /// Stop all actions. The first reason given is the one kept. The stop
    /// hotkey is given up then, for a guard that still runs: there a press
    /// stops something.
    pub fn stop(&self, reason: &str) {
        self.shared.stop(reason);
        #[cfg(windows)]
        if self.hotkey_registered() {
            self.worker
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .wake();
            deskhawk_core::stop_key::given_up(|| self.hotkey_registered());
        }
    }

    /// Why the guard stopped: `stop key` for the hotkey, otherwise the text
    /// given to [`Guard::stop`]. `None` while it has not stopped.
    pub fn stop_reason(&self) -> Option<String> {
        self.shared.reason().clone()
    }

    /// True when the stop hotkey is in force now. False when the configuration
    /// has none or while another program holds the same hotkey; the guard then
    /// still runs and [`Guard::stop`] still works, but the key does nothing.
    /// False too once the guard is stopped and has given the hotkey up.
    pub fn hotkey_registered(&self) -> bool {
        self.shared.hotkey_registered.load(Ordering::SeqCst)
    }

    /// How often the stop hotkey was pressed, also while the guard was stopped
    /// already and had not given it up yet.
    pub fn hotkey_presses(&self) -> u64 {
        self.shared.presses.load(Ordering::SeqCst)
    }

    /// How many mouse and keyboard events the guard's hooks have been shown
    /// since the process started, the person's and software's alike. It grows
    /// while the hooks are alive and input is happening; it says nothing
    /// about what the input was. Always 0 when `watch_input` is off.
    pub fn input_events_seen(&self) -> u64 {
        EVENTS_SEEN.load(Ordering::Relaxed)
    }

    /// True when the person used the mouse or keyboard within the last `ms`.
    /// Input carrying [`crate::INPUT_TAG`] does not count, nor does any other
    /// input sent by software. Always false when `watch_input` is off.
    pub fn user_active_within(&self, ms: u64) -> bool {
        idle_ms().is_some_and(|idle| idle <= ms)
    }

    /// Wait until the person has been idle for the configured pause.
    /// Returns `Err(Stopped)` at once if stopped, and `Err(Paused)` if the
    /// person is still active after `max_wait_ms`.
    pub fn wait_clear(&self, max_wait_ms: u64) -> Result<()> {
        let start = Instant::now();
        loop {
            if self.stopped() {
                let reason = self.stop_reason().unwrap_or_default();
                return Err(Error::new(ErrorCode::Stopped, format!("stopped: {reason}")));
            }
            let left = match idle_ms() {
                None => 0,
                Some(idle) => self.pause_ms.saturating_sub(idle),
            };
            if left == 0 {
                return Ok(());
            }
            let waited = start.elapsed().as_millis() as u64;
            if waited >= max_wait_ms {
                return Err(Error::new(
                    ErrorCode::Paused,
                    "the person is using the mouse or keyboard",
                ));
            }
            // Short naps, so a stop during the wait is noticed quickly.
            std::thread::sleep(Duration::from_millis(
                left.min(max_wait_ms - waited).min(20),
            ));
        }
    }
}

impl Drop for Guard {
    fn drop(&mut self) {
        #[cfg(windows)]
        self.worker
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .shut_down();
    }
}

#[cfg(windows)]
mod imp {
    use std::sync::atomic::Ordering;
    use std::sync::{mpsc, Arc};
    use std::thread::JoinHandle;
    use std::time::Duration;

    use deskhawk_core::stop_key::{self, Try};
    use windows::Win32::Foundation::{
        ERROR_HOTKEY_ALREADY_REGISTERED, HINSTANCE, LPARAM, LRESULT, WPARAM,
    };
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::System::Threading::GetCurrentThreadId;
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        RegisterHotKey, UnregisterHotKey, HOT_KEY_MODIFIERS, MOD_NOREPEAT,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        CallNextHookEx, GetMessageW, KillTimer, PeekMessageW, PostThreadMessageW, SetTimer,
        SetWindowsHookExW, UnhookWindowsHookEx, HC_ACTION, HHOOK, KBDLLHOOKSTRUCT, LLKHF_INJECTED,
        LLKHF_UP, LLMHF_INJECTED, MSG, MSLLHOOKSTRUCT, PM_NOREMOVE, WH_KEYBOARD_LL, WH_MOUSE_LL,
        WM_HOTKEY, WM_NULL, WM_QUIT, WM_TIMER, WM_USER,
    };

    use super::{note_key, now_ms, Shared, EVENTS_SEEN, LAST_USER_INPUT};
    use crate::{debug, winerr, Error, Result};

    const HOTKEY_ID: i32 = 0x5047; // "PG"

    /// The guard's thread, as its owner sees it.
    pub(super) struct Worker {
        thread_id: u32,
        handle: Option<JoinHandle<()>>,
    }

    impl Worker {
        /// Have the thread look whether the guard is stopped. A full queue
        /// takes no message, and then the thread looks all the same: it does
        /// so after each one that is in there.
        pub(super) fn wake(&self) {
            self.post(WM_NULL, 0);
        }

        /// The message that Windows sends for a press of the hotkey.
        #[cfg(test)]
        pub(super) fn press(&self) {
            self.post(WM_HOTKEY, HOTKEY_ID as usize);
        }

        fn post(&self, message: u32, about: usize) {
            if self.handle.is_some() {
                // SAFETY: posts to a thread id; no pointers travel.
                let _ = unsafe {
                    PostThreadMessageW(self.thread_id, message, WPARAM(about), LPARAM(0))
                };
            }
        }

        /// End the message loop and wait for the thread, which removes the
        /// hooks and the hotkey on its way out.
        pub(super) fn shut_down(&mut self) {
            let Some(handle) = self.handle.take() else {
                return;
            };
            let mut asked = false;
            // About two seconds at most. Posting can fail while the thread's
            // queue is full, so it is tried until it gets through.
            for _ in 0..1000 {
                if handle.is_finished() {
                    break;
                }
                if !asked {
                    // SAFETY: posts to a thread id; no pointers travel.
                    asked = unsafe {
                        PostThreadMessageW(self.thread_id, WM_QUIT, WPARAM(0), LPARAM(0))
                    }
                    .is_ok();
                }
                std::thread::sleep(Duration::from_millis(2));
            }
            if handle.is_finished() {
                let _ = handle.join();
            } else {
                // Waiting longer could hang the caller; the thread is left to itself.
                debug(|| "the guard thread did not end when asked".to_owned());
            }
        }
    }

    /// The stop hotkey. Both calls are made on the guard's thread, because a
    /// hotkey belongs to the thread that takes it.
    pub(super) struct Hotkey {
        pub take: Box<dyn FnMut() -> Try<()> + Send>,
        pub give_back: Box<dyn FnMut() + Send>,
    }

    impl Hotkey {
        /// The one with these modifiers and this key.
        pub(super) fn of_windows(parts: (u32, u32)) -> Self {
            Self {
                take: Box::new(move || register(parts)),
                give_back: Box::new(|| {
                    // SAFETY: the hotkey that this thread registered.
                    let _ = unsafe { UnregisterHotKey(None, HOTKEY_ID) };
                }),
            }
        }
    }

    pub(super) fn start(
        hotkey: Option<Hotkey>,
        watch_input: bool,
        shared: Arc<Shared>,
    ) -> Result<Worker> {
        let (tx, rx) = mpsc::channel::<Result<u32>>();
        let handle = std::thread::Builder::new()
            .name("deskhawk-guard".into())
            .spawn(move || run(hotkey, watch_input, shared, tx))
            .map_err(|e| Error::os(format!("could not start the guard thread: {e}")))?;
        match rx.recv_timeout(Duration::from_secs(10)) {
            Ok(Ok(thread_id)) => Ok(Worker {
                thread_id,
                handle: Some(handle),
            }),
            Ok(Err(e)) => {
                let _ = handle.join();
                Err(e)
            }
            Err(_) => Err(Error::os("the guard thread did not start")),
        }
    }

    /// One try to take the hotkey for this thread.
    fn register((modifiers, vk): (u32, u32)) -> Try<()> {
        // SAFETY: a hotkey for this thread (no window); `give_back` removes it.
        match unsafe {
            RegisterHotKey(
                None,
                HOTKEY_ID,
                HOT_KEY_MODIFIERS(modifiers) | MOD_NOREPEAT,
                vk,
            )
        } {
            Ok(()) => Try::Taken(()),
            // The guard runs without it too; `hotkey_registered` tells the
            // caller.
            Err(e) => {
                debug(|| format!("stop hotkey not registered: {}", e.message()));
                if e.code() == ERROR_HOTKEY_ALREADY_REGISTERED.to_hresult() {
                    Try::Held
                } else {
                    Try::Refused
                }
            }
        }
    }

    /// The guard thread: set up, tell `start` how it went, pump messages
    /// until WM_QUIT, clean up.
    fn run(
        mut hotkey: Option<Hotkey>,
        watch_input: bool,
        shared: Arc<Shared>,
        ready: mpsc::Sender<Result<u32>>,
    ) {
        let mut msg = MSG::default();
        // SAFETY: `msg` is a valid MSG. The call makes this thread's message
        // queue exist before its id is handed out.
        let _ = unsafe { PeekMessageW(&mut msg, None, WM_USER, WM_USER, PM_NOREMOVE) };
        // SAFETY: no arguments.
        let thread_id = unsafe { GetCurrentThreadId() };

        // Before the hooks: all input would wait for this thread's pauses. An
        // engine host that is just ending can still hold the key.
        let registered = hotkey
            .as_mut()
            .is_some_and(|key| stop_key::take(|| (key.take)()).is_some());
        shared.hotkey_registered.store(registered, Ordering::SeqCst);

        let mut hooks: Vec<HHOOK> = Vec::new();
        let mut failure = None;
        if watch_input {
            // SAFETY: a null name asks for the handle of this executable.
            let module: Option<HINSTANCE> = unsafe { GetModuleHandleW(None) }.ok().map(Into::into);
            for (id, callback) in [
                (WH_KEYBOARD_LL, keyboard_hook as HookFn),
                (WH_MOUSE_LL, mouse_hook as HookFn),
            ] {
                // SAFETY: the callback is a plain function that lives as long
                // as the program; the hook is removed below, on this thread.
                match unsafe { SetWindowsHookExW(id, Some(callback), module, 0) } {
                    Ok(h) => hooks.push(h),
                    Err(e) => {
                        failure = Some(winerr::os("could not watch for the person's input", &e));
                        break;
                    }
                }
            }
        }

        let failed = failure.is_some();
        let _ = ready.send(match failure {
            Some(e) => Err(e),
            None => Ok(thread_id),
        });

        if !failed {
            // A key that is still held is tried again from the loop below,
            // because a hotkey belongs to the thread that registers it. One
            // try is a single call, so no input waits for it.
            let mut timer = 0;
            if hotkey.is_some() && !registered {
                // SAFETY: a timer of this thread, without window or callback.
                timer = unsafe { SetTimer(None, 0, stop_key::RETRY.as_millis() as u32, None) };
                if timer == 0 {
                    debug(|| "no timer: the stop hotkey is not tried again".to_owned());
                }
            }
            // SAFETY: `msg` is a valid MSG; the loop runs on the thread that
            // owns the hooks and the hotkey. The hooks are called from inside
            // GetMessageW.
            while unsafe { GetMessageW(&mut msg, None, 0, 0) }.0 > 0 {
                if msg.message == WM_HOTKEY && msg.wParam.0 == HOTKEY_ID as usize {
                    shared.pressed();
                } else if msg.message == WM_TIMER && msg.wParam.0 == timer {
                    // A stopped guard never runs again, and leaves the key to
                    // one that does: there a press stops something.
                    let stopped = shared.stopped.load(Ordering::SeqCst);
                    let taken = !stopped
                        && hotkey
                            .as_mut()
                            .is_some_and(|key| (key.take)() == Try::Taken(()));
                    if taken {
                        shared.hotkey_registered.store(true, Ordering::SeqCst);
                    }
                    if taken || stopped {
                        // SAFETY: the timer set above, on its own thread.
                        let _ = unsafe { KillTimer(None, timer) };
                        timer = 0;
                    }
                }
                // Whatever stopped it. A press from before that is still in
                // the queue, and counts when its turn comes.
                if shared.stopped.load(Ordering::SeqCst) {
                    let_go(&mut hotkey, &shared);
                }
            }
            if timer != 0 {
                // SAFETY: as above; it still runs.
                let _ = unsafe { KillTimer(None, timer) };
            }
        }

        for hook in hooks {
            // SAFETY: a hook this thread installed.
            let _ = unsafe { UnhookWindowsHookEx(hook) };
        }
        let_go(&mut hotkey, &shared);
    }

    /// Give the hotkey up, if this thread has it.
    fn let_go(hotkey: &mut Option<Hotkey>, shared: &Shared) {
        if shared.hotkey_registered.load(Ordering::SeqCst) {
            if let Some(key) = hotkey.as_mut() {
                (key.give_back)();
            }
            shared.hotkey_registered.store(false, Ordering::SeqCst);
        }
    }

    type HookFn = unsafe extern "system" fn(i32, WPARAM, LPARAM) -> LRESULT;

    // The two callbacks below run for every key and every mouse event on the
    // PC, and all input waits for them. They count the event, read its flags,
    // store one or two numbers and pass the event on. Nothing else belongs here.

    unsafe extern "system" fn keyboard_hook(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        if code == HC_ACTION as i32 {
            // SAFETY: for HC_ACTION the system passes a KBDLLHOOKSTRUCT in lparam.
            let (vk, flags) = unsafe {
                let key = &*(lparam.0 as *const KBDLLHOOKSTRUCT);
                (key.vkCode, key.flags)
            };
            EVENTS_SEEN.fetch_add(1, Ordering::Relaxed);
            // Input sent by software is flagged as injected: DeskHawk's own
            // (which also carries INPUT_TAG) and anyone else's. Neither is the person.
            if flags.0 & LLKHF_INJECTED.0 == 0 {
                // The key first: a step that ends because of the person must
                // find it.
                note_key(vk, flags.0 & LLKHF_UP.0 == 0);
                LAST_USER_INPUT.store(now_ms(), Ordering::Release);
            }
        }
        // SAFETY: passing on the event exactly as it was given.
        unsafe { CallNextHookEx(None, code, wparam, lparam) }
    }

    unsafe extern "system" fn mouse_hook(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        if code == HC_ACTION as i32 {
            // SAFETY: for HC_ACTION the system passes an MSLLHOOKSTRUCT in lparam.
            let flags = unsafe { (*(lparam.0 as *const MSLLHOOKSTRUCT)).flags };
            EVENTS_SEEN.fetch_add(1, Ordering::Relaxed);
            if flags & LLMHF_INJECTED == 0 {
                LAST_USER_INPUT.store(now_ms(), Ordering::Relaxed);
            }
        }
        // SAFETY: passing on the event exactly as it was given.
        unsafe { CallNextHookEx(None, code, wparam, lparam) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_default_hotkey_parses() {
        let (modifiers, vk) = hotkey_parts(&GuardConfig::default().stop_hotkey)
            .unwrap()
            .unwrap();
        assert_eq!(modifiers, MOD_CONTROL | MOD_ALT | MOD_SHIFT);
        assert_eq!(vk, 0x58); // X
    }

    #[test]
    fn an_empty_hotkey_means_none() {
        assert_eq!(hotkey_parts("").unwrap(), None);
        assert_eq!(hotkey_parts("   ").unwrap(), None);
    }

    #[test]
    fn hotkey_modifiers_map_to_their_bits() {
        assert_eq!(
            hotkey_parts("win+shift+f9").unwrap(),
            Some((MOD_WIN | MOD_SHIFT, 0x78))
        );
        assert_eq!(hotkey_parts("alt+q").unwrap(), Some((MOD_ALT, 0x51)));
        assert_eq!(hotkey_parts("f24").unwrap(), Some((0, 0x87)));
    }

    #[test]
    fn bad_hotkeys_are_invalid() {
        for chord in ["ctrl", "x", "enter", "ctrl+bogus", "ctrl+a+b", "space"] {
            assert_eq!(
                hotkey_parts(chord).unwrap_err().code,
                ErrorCode::Invalid,
                "{chord:?}"
            );
        }
    }

    #[test]
    fn the_first_stop_reason_is_kept() {
        let shared = Shared::new();
        assert!(!shared.stopped.load(Ordering::SeqCst));
        shared.stop("first");
        shared.stop("second");
        assert!(shared.stopped.load(Ordering::SeqCst));
        assert_eq!(shared.reason().as_deref(), Some("first"));
    }

    #[test]
    fn a_key_is_the_persons_from_its_press_to_its_release() {
        // F24, which no other test and hardly any keyboard has.
        let vk = 0x87;
        forget_key(vk);
        assert!(!persons_key(vk));
        note_key(u32::from(vk), true);
        assert!(persons_key(vk));
        note_key(u32::from(vk), false);
        assert!(!persons_key(vk));
        // Down from before counts for nothing once it is forgotten.
        note_key(u32::from(vk), true);
        forget_key(vk);
        assert!(!persons_key(vk));
        // A code that is no key is no trouble.
        note_key(70_000, true);
        assert!(!persons_key(700));
    }

    #[test]
    fn the_clock_moves_forward_and_is_never_zero() {
        let a = now_ms();
        std::thread::sleep(Duration::from_millis(5));
        let b = now_ms();
        assert!(a >= 1 && b > a);
    }

    /// A guard with no hotkey and no hooks touches nothing on the desktop, so
    /// this runs with the ordinary tests.
    #[cfg(windows)]
    #[test]
    fn a_guard_without_hotkey_or_hooks_starts_stops_and_ends() {
        let guard = Guard::start(GuardConfig {
            stop_hotkey: String::new(),
            pause_ms: 1500,
            watch_input: false,
        })
        .unwrap();
        assert!(!guard.hotkey_registered());
        assert!(!guard.stopped());
        assert_eq!(guard.stop_reason(), None);
        guard.stop("test");
        guard.stop("again");
        assert!(guard.stopped());
        assert_eq!(guard.stop_reason().as_deref(), Some("test"));
        let err = guard.wait_clear(1000).unwrap_err();
        assert_eq!(err.code, ErrorCode::Stopped);
        assert!(err.message.contains("test"));
        // Dropping the last Arc ends the thread; this returns only when it has.
        let begun = Instant::now();
        drop(guard);
        assert!(begun.elapsed() < Duration::from_secs(2));
    }

    /// A guard that wants the hotkey, which only one can have at a time:
    /// `taken` says that one has it. It is a stand-in, so nothing is taken
    /// from the desktop.
    #[cfg(windows)]
    fn guard_for(taken: &Arc<AtomicBool>) -> Arc<Guard> {
        use deskhawk_core::stop_key::Try;

        let (take, give_back) = (taken.clone(), taken.clone());
        let hotkey = imp::Hotkey {
            take: Box::new(move || match take.swap(true, Ordering::SeqCst) {
                false => Try::Taken(()),
                true => Try::Held,
            }),
            give_back: Box::new(move || give_back.store(false, Ordering::SeqCst)),
        };
        let config = GuardConfig {
            watch_input: false,
            ..GuardConfig::default()
        };
        Guard::start_with(Some(hotkey), &config).unwrap()
    }

    /// Whether this comes true in ten seconds.
    #[cfg(windows)]
    fn soon(what: impl Fn() -> bool) -> bool {
        let until = Instant::now() + Duration::from_secs(10);
        while !what() {
            if Instant::now() >= until {
                return false;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        true
    }

    #[cfg(windows)]
    #[test]
    fn a_guard_that_is_stopped_gives_the_hotkey_up_at_once() {
        let taken = Arc::new(AtomicBool::new(false));
        let holder = guard_for(&taken);
        let runs = guard_for(&taken);
        assert!(holder.hotkey_registered() && !runs.hotkey_registered());
        holder.stop("a test");
        // Done when the stop returns, and the one that runs takes it by itself.
        assert!(!holder.hotkey_registered());
        assert!(soon(|| runs.hotkey_registered()), "nobody has the key");
        // The key itself stops it: that gives it up too.
        runs.worker.lock().unwrap().press();
        assert!(soon(|| runs.stopped() && !taken.load(Ordering::SeqCst)));
        assert!(soon(|| !runs.hotkey_registered()));
        assert_eq!(runs.stop_reason().as_deref(), Some(STOP_KEY_REASON));
        assert_eq!((holder.hotkey_presses(), runs.hotkey_presses()), (0, 1));
    }

    /// Windows can have sent the press before the hotkey was given up.
    #[cfg(windows)]
    #[test]
    fn a_press_that_still_reaches_a_stopped_guard_counts() {
        let taken = Arc::new(AtomicBool::new(false));
        let guard = guard_for(&taken);
        guard.stop("a test");
        guard.worker.lock().unwrap().press();
        assert!(soon(|| guard.hotkey_presses() == 1), "the press was lost");
        assert_eq!(guard.stop_reason().as_deref(), Some("a test"));
    }

    /// Three guards want one hotkey.
    #[cfg(windows)]
    #[test]
    fn a_stopped_guard_leaves_a_freed_hotkey_to_one_that_runs() {
        use deskhawk_core::stop_key::RETRY;

        let taken = Arc::new(AtomicBool::new(false));
        let start = || guard_for(&taken);
        let holder = start();
        assert!(holder.hotkey_registered());
        let stopped = start();
        stopped.stop("a test");
        assert!(!stopped.hotkey_registered());
        drop(holder);
        // Two of its tries would come in this time.
        std::thread::sleep(RETRY * 2 + Duration::from_millis(500));
        assert!(!stopped.hotkey_registered(), "a stopped guard took the key");
        // So a guard that starts now has it at once,
        let first = start();
        assert!(first.hotkey_registered());
        // and one that runs without it takes it when it is let go.
        let second = start();
        assert!(!second.hotkey_registered());
        drop(first);
        let until = Instant::now() + RETRY * 5;
        while !second.hotkey_registered() {
            assert!(Instant::now() < until, "a running guard did not take it");
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(!stopped.hotkey_registered());
    }

    #[cfg(windows)]
    #[test]
    fn a_bad_hotkey_fails_to_start() {
        let config = GuardConfig {
            stop_hotkey: "ctrl+nonsense".into(),
            pause_ms: 1500,
            watch_input: false,
        };
        assert_eq!(
            Guard::start(config).err().map(|e| e.code),
            Some(ErrorCode::Invalid)
        );
    }

    /// `wait_clear` against a pretend last-input time. The static is shared by
    /// every guard in the process, so the tests that set it take this lock.
    static INPUT_TIME: Mutex<()> = Mutex::new(());

    #[cfg(windows)]
    #[test]
    fn wait_clear_pauses_while_the_person_is_active_and_clears_after() {
        let _serial = INPUT_TIME.lock().unwrap_or_else(|p| p.into_inner());
        let guard = Guard::start(GuardConfig {
            stop_hotkey: String::new(),
            pause_ms: 150,
            watch_input: false,
        })
        .unwrap();

        LAST_USER_INPUT.store(0, Ordering::Relaxed);
        assert!(!guard.user_active_within(10_000));
        assert!(
            guard.wait_clear(0).is_ok(),
            "no input ever seen: clear at once"
        );

        // The person touched the mouse just now.
        LAST_USER_INPUT.store(now_ms(), Ordering::Relaxed);
        assert!(guard.user_active_within(100));
        assert_eq!(guard.wait_clear(0).unwrap_err().code, ErrorCode::Paused);
        let begun = Instant::now();
        assert_eq!(guard.wait_clear(40).unwrap_err().code, ErrorCode::Paused);
        assert!(begun.elapsed() >= Duration::from_millis(40));

        // Given long enough, it clears once the pause has passed.
        LAST_USER_INPUT.store(now_ms(), Ordering::Relaxed);
        let begun = Instant::now();
        assert!(guard.wait_clear(2000).is_ok());
        let took = begun.elapsed();
        assert!(
            took >= Duration::from_millis(140) && took < Duration::from_millis(1500),
            "{took:?}"
        );
        assert!(!guard.user_active_within(100));

        // A stop during the wait ends it at once. The pause is long here so
        // that only the stop can end the wait, however busy the machine is.
        let patient = Guard::start(GuardConfig {
            stop_hotkey: String::new(),
            pause_ms: 60_000,
            watch_input: false,
        })
        .unwrap();
        LAST_USER_INPUT.store(now_ms(), Ordering::Relaxed);
        let stopper = patient.clone();
        let t = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(30));
            stopper.stop("from another thread");
        });
        let begun = Instant::now();
        assert_eq!(
            patient.wait_clear(30_000).unwrap_err().code,
            ErrorCode::Stopped
        );
        assert!(begun.elapsed() < Duration::from_secs(10));
        t.join().unwrap();
        // The first guard is not stopped by the second one's stop.
        assert!(!guard.stopped());
        LAST_USER_INPUT.store(0, Ordering::Relaxed);
    }
}
