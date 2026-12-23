//! The installed programs as the Start menu has them, and opening one.
//!
//! Windows keeps them in a folder of its own (`FOLDERID_AppsFolder`), where
//! shortcuts and packaged apps are side by side. An entry that starts no
//! program (a document, a web page, a folder, a script) is left out. What is
//! opened is the entry itself: no name and no path goes to the shell.

use std::sync::mpsc;
use std::time::Duration;

#[cfg(windows)]
use deskhawk_core::Program;

use crate::{Error, Result};

/// How long the system gets to list the entries. After hours without a list it
/// can take several times as long as for the next one.
const LIST_WAIT: Duration = Duration::from_secs(10);
/// How long it gets to find one of them again, soon after a list.
const FIND_WAIT: Duration = Duration::from_secs(4);
/// How long the shell gets to open one.
const OPEN_WAIT: Duration = Duration::from_secs(20);

/// The programs, in the order of their names.
#[cfg(windows)]
pub fn programs() -> Result<Vec<Program>> {
    let (tx, rx) = mpsc::channel();
    thread(move || {
        let _ = tx.send(imp::list());
    })?;
    let mut programs = rx
        .recv_timeout(LIST_WAIT)
        .map_err(|_| too_slow(LIST_WAIT))??;
    programs.sort_by_cached_key(|p| (p.name.to_lowercase(), p.id.clone()));
    Ok(programs)
}

/// Open this entry. `ready` is asked right before, once it is found.
#[cfg(windows)]
pub fn open(program: &Program, ready: &dyn Fn() -> Result<()>) -> Result<()> {
    let program = program.clone();
    find_then_open(move || imp::find(&program), imp::open, ready)
}

/// What a shortcut starts, as the app limit names it. Nothing when it leads to
/// no file on a drive: a web or network address can end in `notepad.exe` too,
/// and what opens then is a browser or a file of another computer. So can a
/// drive letter that stands for a network folder: `on_network` tells that of a
/// path. Empty for a part of Windows that is not a file, such as the Control
/// Panel.
fn app_of_target(target: &str, on_network: impl Fn(&str) -> bool) -> Option<String> {
    match target.as_bytes() {
        [b':', b':', b'{', ..] => Some(String::new()),
        [drive, b':', b'\\' | b'/', ..] if drive.is_ascii_alphabetic() => {
            app_of(target).filter(|_| !on_network(target))
        }
        _ => None,
    }
}

/// The name of a program file in lower case, without `.exe`. Nothing for a
/// file that is no program.
fn app_of(file: &str) -> Option<String> {
    let name = file.rsplit(['\\', '/']).next()?;
    let (stem, kind) = name.rsplit_once('.')?;
    match kind.to_ascii_lowercase().as_str() {
        "exe" if !stem.is_empty() => Some(stem.to_lowercase()),
        // The console that shows it is the program.
        "msc" => Some("mmc".into()),
        _ => None,
    }
}

fn thread(work: impl FnOnce() + Send + 'static) -> Result<()> {
    std::thread::Builder::new()
        .name("deskhawk-apps".into())
        .spawn(work)
        .map(drop)
        .map_err(|e| Error::os(format!("the programs: could not start a thread: {e}")))
}

fn too_slow(wait: Duration) -> Error {
    Error::timeout(format!(
        "the installed programs could not be listed in {} s; try again",
        wait.as_secs()
    ))
}

/// Find an entry and open it, both on one new thread: what is found belongs
/// to the thread that found it. Finding it takes a while, so `ready` is asked
/// in between, and nothing opens when it says no.
fn find_then_open<T>(
    find: impl FnOnce() -> Result<T> + Send + 'static,
    open: impl FnOnce(T) -> Result<()> + Send + 'static,
    ready: &dyn Fn() -> Result<()>,
) -> Result<()> {
    let (found_tx, found) = mpsc::channel();
    let (go, may_open) = mpsc::channel();
    let (opened_tx, opened) = mpsc::channel();
    thread(move || match find() {
        Ok(entry) => {
            let _ = found_tx.send(Ok(()));
            // No word means that the caller has left or may not go on.
            if let Ok(()) = may_open.recv() {
                let _ = opened_tx.send(open(entry));
            }
        }
        Err(e) => {
            let _ = found_tx.send(Err(e));
        }
    })?;
    found
        .recv_timeout(FIND_WAIT)
        .map_err(|_| too_slow(FIND_WAIT))??;
    ready()?;
    let _ = go.send(());
    opened.recv_timeout(OPEN_WAIT).unwrap_or_else(|_| {
        Err(Error::timeout(format!(
            "open: the shell did not answer in {} s; the program may still open",
            OPEN_WAIT.as_secs()
        )))
    })
}

#[cfg(windows)]
mod imp {
    use deskhawk_core::Program;
    use windows::core::{w, Interface, HSTRING, PCWSTR, PWSTR};
    use windows::Win32::Foundation::{ERROR_INSUFFICIENT_BUFFER, ERROR_SUCCESS};
    use windows::Win32::Storage::EnhancedStorage::PKEY_Link_TargetParsingPath;
    use windows::Win32::Storage::Packaging::Appx::{
        AppxFactory, GetPackagePathByFullName, GetPackagesByPackageFamily, IAppxFactory,
        ParseApplicationUserModelId,
    };
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_INPROC_SERVER,
        COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, STGM_READ,
    };
    use windows::Win32::UI::Shell::{
        BHID_EnumItems, FOLDERID_AppsFolder, IEnumShellItems, IKnownFolderManager, IShellItem,
        IShellItem2, KnownFolderManager, PathIsNetworkPathW, SHCreateStreamOnFileEx,
        SHGetIDListFromObject, ShellExecuteExW, KF_FLAG_DEFAULT, SEE_MASK_FLAG_NO_UI,
        SEE_MASK_INVOKEIDLIST, SEE_MASK_NOASYNC, SHELLEXECUTEINFOW, SIGDN, SIGDN_NORMALDISPLAY,
        SIGDN_PARENTRELATIVEPARSING,
    };
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

    use super::{app_of, app_of_target};
    use crate::{winerr, Error, Result};

    /// COM on this thread, of the kind that the shell needs. Anything made
    /// with it is dropped before this is.
    struct Com(bool);

    impl Com {
        fn start() -> Self {
            // SAFETY: for this thread only; balanced in the drop.
            let started =
                unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) };
            Self(started.is_ok())
        }
    }

    impl Drop for Com {
        fn drop(&mut self) {
            if self.0 {
                // SAFETY: balances the successful start on this thread.
                unsafe { CoUninitialize() };
            }
        }
    }

    /// A string that the system allocated for us.
    fn taken(text: windows::core::Result<PWSTR>) -> Option<String> {
        let text = text.ok().filter(|text| !text.is_null())?;
        // SAFETY: a zero-terminated string, copied and then freed once.
        unsafe {
            let copy = String::from_utf16_lossy(text.as_wide());
            CoTaskMemFree(Some(text.0.cast()));
            Some(copy)
        }
    }

    fn name(item: &IShellItem, kind: SIGDN) -> Option<String> {
        // SAFETY: a plain call on a live item; `taken` frees the string.
        taken(unsafe { item.GetDisplayName(kind) })
    }

    /// Every entry of the folder, one after the other, until `take` says stop.
    fn entries(mut take: impl FnMut(IShellItem) -> bool) -> Result<()> {
        let failed = |e: windows::core::Error| winerr::os("listing the installed programs", &e);
        // SAFETY: plain calls on objects that live through them. `Next` fills
        // the one place it is given, or none at the end of the list.
        unsafe {
            let folders: IKnownFolderManager =
                CoCreateInstance(&KnownFolderManager, None, CLSCTX_INPROC_SERVER)
                    .map_err(failed)?;
            let folder = folders.GetFolder(&FOLDERID_AppsFolder).map_err(failed)?;
            let folder: IShellItem = folder
                .GetShellItem(KF_FLAG_DEFAULT.0 as u32)
                .map_err(failed)?;
            let items: IEnumShellItems = folder
                .BindToHandler(None, &BHID_EnumItems)
                .map_err(failed)?;
            loop {
                let mut item = [None];
                let mut count = 0;
                items.Next(&mut item, Some(&mut count)).map_err(failed)?;
                match item {
                    [Some(item)] if count == 1 => {
                        if !take(item) {
                            return Ok(());
                        }
                    }
                    _ => return Ok(()),
                }
            }
        }
    }

    /// Is this path on a drive letter that stands for a network folder? This
    /// goes by the drive and does not look for the file.
    pub fn on_network(path: &str) -> bool {
        // SAFETY: a zero-terminated string that lives through the call.
        unsafe { PathIsNetworkPathW(&HSTRING::from(path)) }.as_bool()
    }

    /// What an entry starts, as [`app_of_target`] says it.
    fn app(item: &IShellItem, id: &str) -> Option<String> {
        // SAFETY: a plain call on a live item; `taken` frees the string.
        let target = item
            .cast::<IShellItem2>()
            .ok()
            .and_then(|item| taken(unsafe { item.GetString(&PKEY_Link_TargetParsingPath) }));
        match target {
            // No test sees which question is handed over here: that takes a
            // drive letter that stands for a network folder. Both sides have
            // their own.
            Some(target) => app_of_target(&target, on_network),
            // No shortcut: a packaged app, whose manifest names the file. An
            // app without one runs in a program that is not known here.
            None => {
                let family = family(id)?;
                Some(
                    packaged_file(&family, id)
                        .and_then(|file| app_of(&file))
                        .unwrap_or_default(),
                )
            }
        }
    }

    fn program(item: &IShellItem) -> Option<Program> {
        let id = name(item, SIGDN_PARENTRELATIVEPARSING)?;
        Some(Program {
            name: name(item, SIGDN_NORMALDISPLAY).filter(|name| !name.trim().is_empty())?,
            app: app(item, &id)?,
            id,
        })
    }

    pub fn list() -> Result<Vec<Program>> {
        let _com = Com::start();
        let mut programs = Vec::new();
        entries(|item| {
            programs.extend(program(&item));
            true
        })?;
        Ok(programs)
    }

    /// An entry that is ready to open. The item goes before COM does.
    pub struct Entry {
        item: IShellItem,
        _com: Com,
    }

    /// The entry of this program. It must still start what the list said.
    pub fn find(wanted: &Program) -> Result<Entry> {
        let com = Com::start();
        let mut found = None;
        entries(|item| {
            let id = name(&item, SIGDN_PARENTRELATIVEPARSING);
            if id.as_deref() == Some(wanted.id.as_str()) {
                found = Some(item);
            }
            found.is_none()
        })?;
        match found {
            Some(item) if app(&item, &wanted.id).as_deref() == Some(wanted.app.as_str()) => {
                Ok(Entry { item, _com: com })
            }
            _ => Err(Error::not_found(
                "this program is no longer in the Start menu as it was listed; list the programs again",
            )),
        }
    }

    pub fn open(entry: Entry) -> Result<()> {
        // SAFETY: a plain call on a live item; the list is freed below.
        let list = unsafe { SHGetIDListFromObject(&entry.item) }
            .map_err(|e| winerr::os("open failed", &e))?;
        let mut info = SHELLEXECUTEINFOW {
            cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
            // The entry by itself and not by a name. Finish before returning
            // (this thread ends right after), and report failures to the
            // caller instead of showing a message box.
            fMask: SEE_MASK_INVOKEIDLIST | SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
            lpIDList: list.cast(),
            // No verb, which is what a click in the Start menu does, and no
            // parameters: all stay null.
            nShow: SW_SHOWNORMAL.0,
            ..Default::default()
        };
        // SAFETY: `info` is fully initialised, and `list` outlives the call
        // and is freed once.
        let result = unsafe {
            let result = ShellExecuteExW(&mut info);
            CoTaskMemFree(Some(list.cast()));
            result
        };
        result.map_err(|e| winerr::os("open failed", &e))
    }

    /// The package family of a packaged app; `None` for anything else.
    fn family(id: &str) -> Option<Vec<u16>> {
        let mut family = vec![0u16; 256];
        let mut inside = [0u16; 256];
        let (mut family_len, mut inside_len) = (family.len() as u32, inside.len() as u32);
        // SAFETY: both buffers are as long as is said and outlive the call.
        let parsed = unsafe {
            ParseApplicationUserModelId(
                &HSTRING::from(id),
                &mut family_len,
                Some(PWSTR(family.as_mut_ptr())),
                &mut inside_len,
                Some(PWSTR(inside.as_mut_ptr())),
            )
        };
        (parsed == ERROR_SUCCESS).then_some(family)
    }

    /// The program file of a packaged app, from the manifest of its package.
    fn packaged_file(family: &[u16], id: &str) -> Option<String> {
        let family = PCWSTR(family.as_ptr());
        let (mut count, mut len) = (0, 0);
        // SAFETY: without buffers the call only tells how much room it needs.
        let room = unsafe { GetPackagesByPackageFamily(family, &mut count, None, &mut len, None) };
        if room != ERROR_INSUFFICIENT_BUFFER {
            return None;
        }
        let mut packages = vec![PWSTR::null(); count as usize];
        let mut names = vec![0u16; len as usize];
        // SAFETY: both buffers have the room that was asked for.
        let listed = unsafe {
            GetPackagesByPackageFamily(
                family,
                &mut count,
                Some(packages.as_mut_ptr()),
                &mut len,
                Some(PWSTR(names.as_mut_ptr())),
            )
        };
        if listed != ERROR_SUCCESS {
            return None;
        }
        packages
            .iter()
            .filter(|package| !package.is_null())
            .find_map(|package| manifest_file(PCWSTR(package.0), id))
    }

    fn manifest_file(package: PCWSTR, id: &str) -> Option<String> {
        let mut len = 0;
        // SAFETY: `package` points into the buffer of the caller; without a
        // buffer the call only tells how much room it needs.
        let room = unsafe { GetPackagePathByFullName(package, &mut len, None) };
        if room != ERROR_INSUFFICIENT_BUFFER {
            return None;
        }
        let mut folder = vec![0u16; len as usize];
        // SAFETY: the buffer has the room that was asked for.
        let got = unsafe {
            GetPackagePathByFullName(package, &mut len, Some(PWSTR(folder.as_mut_ptr())))
        };
        if got != ERROR_SUCCESS {
            return None;
        }
        let end = folder.iter().position(|&u| u == 0)?;
        let path = format!(
            "{}\\AppxManifest.xml",
            String::from_utf16_lossy(&folder[..end])
        );
        // SAFETY: plain calls on objects that live through them; the strings
        // are freed by `taken`.
        unsafe {
            let stream =
                SHCreateStreamOnFileEx(&HSTRING::from(path), STGM_READ.0, 0, false, None).ok()?;
            let factory: IAppxFactory =
                CoCreateInstance(&AppxFactory, None, CLSCTX_INPROC_SERVER).ok()?;
            let apps = factory
                .CreateManifestReader(&stream)
                .and_then(|manifest| manifest.GetApplications())
                .ok()?;
            let mut more = apps.GetHasCurrent().ok()?.as_bool();
            while more {
                let app = apps.GetCurrent().ok()?;
                if taken(app.GetAppUserModelId()).is_some_and(|it| it.eq_ignore_ascii_case(id)) {
                    return taken(app.GetStringValue(w!("Executable")));
                }
                more = apps.MoveNext().ok()?.as_bool();
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;
    use std::sync::{Arc, Mutex};

    use super::*;
    use crate::ErrorCode;

    #[test]
    fn a_program_is_named_as_the_app_limit_names_it() {
        for (target, app) in [
            ("C:\\Program Files\\Editor\\Editor.exe", Some("editor")),
            ("C:/x/tool.exe", Some("tool")),
            ("C:\\Windows\\system32\\services.msc", Some("mmc")),
            ("::{26EE0668-A00A-44D7-9371-BEB064C98683}", Some("")),
            // No programs.
            ("C:\\x\\readme.txt", None),
            ("C:\\x\\run.bat", None),
            ("C:\\x\\script.ps1", None),
            ("https://example.org/tool", None),
            ("C:\\x\\folder", None),
            ("C:\\x\\.exe", None),
            ("", None),
        ] {
            let is = app_of_target(target, |_| false);
            assert_eq!(is.as_deref(), app, "{target:?}");
        }
        // The manifest of a package names its file from the package's folder.
        let packaged = app_of("app\\Two.Dots.EXE");
        assert_eq!(packaged.as_deref(), Some("two.dots"));
    }

    /// A browser opens it, or a file of another computer does, and the app
    /// limit may allow neither.
    #[test]
    fn an_address_is_no_program_whatever_it_ends_in() {
        for target in [
            "https://example.org/notepad.exe",
            "https://example.org/console.msc",
            "\\\\server\\share\\notepad.exe",
            "//server/share/notepad.exe",
            "\\\\?\\C:\\x\\notepad.exe",
            "file:///C:/x/notepad.exe",
            "notepad.exe",
            "C:notepad.exe",
            "7:\\notepad.exe",
        ] {
            assert_eq!(app_of_target(target, |_| false), None, "{target:?}");
        }
    }

    #[test]
    fn a_file_on_a_network_drive_is_no_program_of_this_pc() {
        let z = |path: &str| path.starts_with(['Z', 'z']);
        for target in ["Z:\\x.exe", "z:/x/tool.exe", "Z:\\console.msc"] {
            assert_eq!(app_of_target(target, z), None, "{target:?}");
        }
        assert_eq!(app_of_target("C:\\Z\\x.exe", z).as_deref(), Some("x"));
        // What is no file is on no drive, so nothing is asked about it.
        let part = "::{26EE0668-A00A-44D7-9371-BEB064C98683}";
        let asked = |_: &str| panic!("asked");
        assert_eq!(app_of_target(part, asked).as_deref(), Some(""));
    }

    /// Asks the system about the drive that Windows is on, and about a path
    /// that says itself that it is on another computer. No file is looked for.
    #[cfg(windows)]
    #[test]
    fn the_system_tells_a_drive_of_this_pc_from_the_network() {
        let windows = std::env::var("SystemRoot").unwrap();
        assert!(!imp::on_network(&format!("{windows}\\notepad.exe")));
        assert!(imp::on_network("\\\\server\\share\\notepad.exe"));
    }

    /// What the thread did, in order.
    type Log = Arc<Mutex<Vec<&'static str>>>;

    fn note(log: &Log, what: &'static str) {
        log.lock().unwrap().push(what);
    }

    #[test]
    fn the_last_question_comes_after_the_search_and_before_the_opening() {
        let log = Log::default();
        let (a, b) = (log.clone(), log.clone());
        find_then_open(
            move || {
                note(&a, "found");
                // Something that must stay on its thread.
                Ok(Rc::new(RefCell::new(7)))
            },
            move |entry| {
                assert_eq!(*entry.borrow(), 7);
                note(&b, "opened");
                Ok(())
            },
            &|| {
                note(&log, "asked");
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(*log.lock().unwrap(), ["found", "asked", "opened"]);
    }

    #[test]
    fn nothing_opens_when_the_last_question_is_answered_with_no() {
        let log = Log::default();
        let (seen, ended) = mpsc::channel::<()>();
        let b = log.clone();
        let e = find_then_open(
            || Ok(()),
            move |()| {
                let _ended = seen;
                note(&b, "opened");
                Ok(())
            },
            &|| Err(Error::new(ErrorCode::Paused, "the person is busy")),
        )
        .unwrap_err();
        assert_eq!(e.code, ErrorCode::Paused);
        // The thread is done, and with it the sender it held.
        assert!(ended.recv_timeout(Duration::from_secs(5)).is_err());
        assert!(log.lock().unwrap().is_empty());
    }

    /// The person gets 3 s to pause and the shell knows no such file. Then the
    /// name is looked up in the list, the person gets 3 s once more, the entry
    /// is found again, the shell opens it, and its window gets 5 s. The waits
    /// for a step of another call, up to 3 s before each try, are not counted.
    #[test]
    fn opening_by_name_fits_the_time_of_one_call() {
        let person = Duration::from_secs(3);
        let looked_up = person + LIST_WAIT + person + FIND_WAIT;
        let most = looked_up + OPEN_WAIT + Duration::from_secs(5);
        assert!(most.as_millis() <= u128::from(deskhawk_core::MAX_WAIT_MS));
    }

    #[test]
    fn what_is_not_found_is_not_asked_about() {
        let asked = RefCell::new(false);
        let e = find_then_open(
            || Err::<(), _>(Error::not_found("gone")),
            |()| panic!("there is nothing to open"),
            &|| {
                *asked.borrow_mut() = true;
                Ok(())
            },
        )
        .unwrap_err();
        assert_eq!(e.code, ErrorCode::NotFound);
        assert!(!*asked.borrow());
    }
}
