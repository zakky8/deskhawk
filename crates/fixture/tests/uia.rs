//! Drives the fixture through UI Automation, the route DeskHawk's pattern
//! actions take. No real input is sent and the fixture is started without the
//! focus. The system's own provider for a Win32 button brings the window to
//! the front when the button is invoked (seen on Windows 11 build 26300), so
//! this test can take the foreground; it prints where that happens.
//!
//! ```text
//! cargo test -p deskhawk-fixture -- --ignored --test-threads=1
//! ```
#![cfg(windows)]

mod common;

use std::time::{Duration, Instant};

use common::*;
use windows::core::{w, BSTR};
use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED,
};
use windows::Win32::UI::Accessibility::{
    CUIAutomation, IUIAutomation, IUIAutomationElement, IUIAutomationInvokePattern,
    IUIAutomationSelectionItemPattern, IUIAutomationTogglePattern, IUIAutomationValuePattern,
    TreeScope_Children, UIA_ButtonControlTypeId, UIA_CheckBoxControlTypeId, UIA_EditControlTypeId,
    UIA_InvokePatternId, UIA_ListControlTypeId, UIA_SelectionItemPatternId, UIA_TextControlTypeId,
    UIA_TogglePatternId, UIA_ValuePatternId,
};
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowExW, FindWindowW, GetForegroundWindow, IsWindow, LB_GETCURSEL,
};

fn automation() -> IUIAutomation {
    // SAFETY: COM is initialised for this thread first; the class id is a static.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER)
            .expect("create the UI Automation client")
    }
}

fn text(value: windows::core::Result<BSTR>) -> String {
    String::from_utf16_lossy(&value.expect("a text property"))
}

fn element(uia: &IUIAutomation, hwnd: HWND) -> IUIAutomationElement {
    // SAFETY: a COM call on a live interface with a window handle.
    unsafe { uia.ElementFromHandle(hwnd) }.expect("element for the window")
}

#[test]
#[ignore = "opens the fixture window and takes the foreground"]
fn automation_reads_and_drives_the_controls() {
    let fx = Fixture::start(&["--timeout-s", "30"]);
    report_front(&fx, "start");
    let uia = automation();
    let el = |id: i32| element(&uia, fx.ctl(id));

    // SAFETY (whole block): COM calls on live interfaces from the thread that made them.
    unsafe {
        // What automation sees: type, name and the app's own id for each control.
        let seen = [
            (101, UIA_ButtonControlTypeId, "Add"),
            (102, UIA_TextControlTypeId, "Count: 0"),
            (103, UIA_EditControlTypeId, "Name:"),
            (104, UIA_CheckBoxControlTypeId, "Enable extra"),
            (105, UIA_ButtonControlTypeId, "Extra"),
            (106, UIA_TextControlTypeId, "Extra: idle"),
            (107, UIA_ListControlTypeId, ""),
            (108, UIA_EditControlTypeId, "Secret:"),
            (109, UIA_ButtonControlTypeId, "Open dialog"),
        ];
        for (id, kind, name) in seen {
            let e = el(id);
            assert_eq!(e.CurrentControlType().unwrap(), kind, "type of {id}");
            assert_eq!(
                text(e.CurrentAutomationId()),
                id.to_string(),
                "automation id of {id}"
            );
            if id != 107 {
                assert_eq!(text(e.CurrentName()), name, "name of {id}");
            }
        }
        assert!(!el(105).CurrentIsEnabled().unwrap().as_bool());
        assert!(el(108).CurrentIsPassword().unwrap().as_bool());
        assert!(!el(103).CurrentIsPassword().unwrap().as_bool());

        // Invoke counts.
        let add: IUIAutomationInvokePattern = el(101)
            .GetCurrentPatternAs(UIA_InvokePatternId)
            .expect("Add has invoke");
        let t = Instant::now();
        add.Invoke().expect("invoke Add");
        wait_until("Count: 1", || text_of(fx.ctl(102)) == "Count: 1");
        eprintln!("invoke on Add took effect after {:?}", t.elapsed());
        report_front(&fx, "invoke");
        add.Invoke().expect("invoke Add again");
        wait_until("Count: 2", || text_of(fx.ctl(102)) == "Count: 2");
        assert_eq!(text(el(102).CurrentName()), "Count: 2");

        // Toggle enables Extra; invoking Extra sets the text; toggling back disables it.
        let check: IUIAutomationTogglePattern = el(104)
            .GetCurrentPatternAs(UIA_TogglePatternId)
            .expect("checkbox has toggle");
        check.Toggle().expect("toggle on");
        wait_until("Extra enabled", || enabled(fx.ctl(105)));
        report_front(&fx, "toggle");
        let extra: IUIAutomationInvokePattern = el(105)
            .GetCurrentPatternAs(UIA_InvokePatternId)
            .expect("Extra has invoke");
        extra.Invoke().expect("invoke Extra");
        wait_until("Extra: clicked", || {
            text_of(fx.ctl(106)) == "Extra: clicked"
        });
        check.Toggle().expect("toggle off");
        wait_until("Extra disabled", || !enabled(fx.ctl(105)));

        // The edit takes a value; the password edit does not give its value away.
        let name: IUIAutomationValuePattern = el(103)
            .GetCurrentPatternAs(UIA_ValuePatternId)
            .expect("edit has value");
        name.SetValue(&BSTR::from("héllo 😀"))
            .expect("set the edit");
        assert_eq!(text_of(fx.ctl(103)), "héllo 😀");
        assert_eq!(text(name.CurrentValue()), "héllo 😀");
        report_front(&fx, "set value");
        let secret_value = el(108)
            .GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId)
            .and_then(|v| v.CurrentValue())
            .map(|v| String::from_utf16_lossy(&v))
            .unwrap_or_default();
        assert_ne!(
            secret_value, "s3cret-value",
            "automation must not hand out the password"
        );

        // The list has its three items; selecting one works.
        let items = el(107)
            .FindAll(TreeScope_Children, &uia.ControlViewCondition().unwrap())
            .expect("list items");
        let mut names = Vec::new();
        for i in 0..items.Length().unwrap() {
            names.push(text(items.GetElement(i).unwrap().CurrentName()));
        }
        let names: Vec<&str> = names
            .iter()
            .map(String::as_str)
            .filter(|n| ["Alpha", "Beta", "Gamma"].contains(n))
            .collect();
        assert_eq!(names, ["Alpha", "Beta", "Gamma"]);
        let beta = items
            .GetElement(
                (0..items.Length().unwrap())
                    .find(|&i| text(items.GetElement(i).unwrap().CurrentName()) == "Beta")
                    .unwrap(),
            )
            .unwrap();
        let select: IUIAutomationSelectionItemPattern = beta
            .GetCurrentPatternAs(UIA_SelectionItemPatternId)
            .expect("list item has selection");
        select.Select().expect("select Beta");
        wait_until("Beta selected", || {
            send(fx.ctl(107), LB_GETCURSEL, 0, 0) == 1
        });
        report_front(&fx, "select");
    }

    // Open dialog: invoked from a helper thread, in case the call returns only
    // when the box closes. How long it took is printed for the record.
    let button = fx.ctl(109).0 as isize;
    let invoker = std::thread::spawn(move || {
        let uia = automation();
        let t = Instant::now();
        // SAFETY: COM calls on interfaces this thread made.
        let r = unsafe {
            element(&uia, HWND(button as *mut core::ffi::c_void))
                .GetCurrentPatternAs::<IUIAutomationInvokePattern>(UIA_InvokePatternId)
                .and_then(|p| p.Invoke())
        };
        (r.is_ok(), t.elapsed())
    });
    let mut dialog = HWND::default();
    wait_until("the dialog", || {
        // SAFETY: static NUL-terminated strings.
        match unsafe { FindWindowW(w!("#32770"), w!("Fixture Dialog")) } {
            Ok(d) if pid_of(d) == fx.pid() => {
                dialog = d;
                true
            }
            _ => false,
        }
    });
    // SAFETY: plain query.
    eprintln!(
        "dialog is the foreground window: {}",
        unsafe { GetForegroundWindow() } == dialog
    );
    let shown = Instant::now();
    std::thread::sleep(Duration::from_millis(300));
    eprintln!(
        "invoke on Open dialog returned while the box was open: {}",
        invoker.is_finished()
    );

    // SAFETY: static strings; COM calls on live interfaces.
    unsafe {
        let d = element(&uia, dialog);
        assert_eq!(text(d.CurrentName()), "Fixture Dialog");
        assert!(FindWindowExW(
            Some(dialog),
            None,
            w!("Static"),
            w!("Hello from the fixture")
        )
        .is_ok());
        let ok = FindWindowExW(Some(dialog), None, w!("Button"), w!("OK")).expect("OK button");
        let ok: IUIAutomationInvokePattern = element(&uia, ok)
            .GetCurrentPatternAs(UIA_InvokePatternId)
            .expect("OK has invoke");
        ok.Invoke().expect("invoke OK");
    }
    // SAFETY: plain query on a window handle.
    wait_until("the dialog to close", || {
        !unsafe { IsWindow(Some(dialog)) }.as_bool()
    });
    let (invoke_ok, invoke_took) = invoker.join().expect("invoker thread");
    eprintln!(
        "invoke on Open dialog: ok={invoke_ok} took={invoke_took:?} (box open for {:?})",
        shown.elapsed()
    );
    wait_until("the owner to be enabled again", || enabled(fx.hwnd));
    report_front(&fx, "closing the dialog");
}

/// Says whether the fixture has become the foreground window. Pattern actions
/// are meant to leave the person's window in front; whether the system's
/// providers do is a fact worth having on record, so it is printed, not
/// asserted.
fn report_front(fx: &Fixture, after: &str) {
    // SAFETY: plain query.
    let front = unsafe { GetForegroundWindow() };
    eprintln!("fixture in front after {after}: {}", front == fx.hwnd);
}
