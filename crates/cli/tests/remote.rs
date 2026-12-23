//! `RemoteDesktop` against a real engine host that serves the fake desktop.
//!
//! This file holds one test because it sets environment variables of the
//! test process itself.

#![cfg(windows)]

use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use deskhawk::remote::RemoteDesktop;
use deskhawk_core::{
    Desktop, Effect, ErrorCode, LookTarget, RunState, SeeOptions, Step, WaitUntil, WindowSel,
};

const EXE: &str = env!("CARGO_BIN_EXE_deskhawk");

#[test]
fn a_program_drives_the_host_through_the_desktop_trait() {
    let pipe = format!("test-remote-{}", std::process::id());
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("deskhawk-remote-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("a folder under target/tmp");
    std::env::set_var("DESKHAWK_PIPE", &pipe);
    std::env::set_var("DESKHAWK_NO_AUTOSTART", "1");

    let mut host = Command::new(EXE)
        .args(["--fake", "serve"])
        .env("DESKHAWK_STATE_DIR", dir.join("state"))
        .env("DESKHAWK_AUDIT_DIR", dir.join("audit"))
        .env("DESKHAWK_IDLE_EXIT_S", "120")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("the host starts");

    let begun = Instant::now();
    let remote = loop {
        match RemoteDesktop::connect("remote-test", None) {
            Ok(remote) => break remote,
            Err(e) if begun.elapsed() > Duration::from_secs(10) => {
                let _ = host.kill();
                panic!("the host did not come up: {}", e.message);
            }
            Err(_) => std::thread::sleep(Duration::from_millis(25)),
        }
    };
    let remote = Arc::new(remote);

    let status = remote.status();
    assert_eq!(status.state, RunState::Ready);
    assert_eq!(status.platform, "fake");
    // What the host adds to the engine's status.
    assert_eq!(remote.presence().expect("an answer"), "off");
    // One call after the other uses the same connection.
    assert_eq!(remote.connections(), 1);
    assert!(!remote.windows().expect("the window list").is_empty());

    let snapshot = remote
        .see(&WindowSel::Focused, &SeeOptions::default())
        .expect("the focused window");
    assert!(snapshot
        .elements
        .iter()
        .any(|e| e.r == "e1" && e.name == "Add"));
    let missing = remote.see(
        &WindowSel::Title("Calculator".into()),
        &SeeOptions::default(),
    );
    assert_eq!(
        missing.expect_err("no such window").code,
        ErrorCode::NotFound
    );

    // A wait on one thread does not hold up an act on another.
    let (_, seq) = remote.changes_since(0);
    let waiter = {
        let remote = remote.clone();
        std::thread::spawn(move || remote.wait(seq, &WaitUntil::AnyChange, 10_000))
    };
    std::thread::sleep(Duration::from_millis(150));
    let acted = Instant::now();
    let results = remote.act(
        &[Step::Invoke {
            target: "e1".into(),
        }],
        true,
    );
    assert!(acted.elapsed() < Duration::from_secs(5));
    assert_eq!(results.len(), 1);
    assert_eq!(results[0].effect, Effect::Confirmed);
    let waited = waiter
        .join()
        .expect("the waiting thread")
        .expect("the wait");
    assert!(waited.met);
    assert!(!waited.changes.is_empty());

    let (changes, later) = remote.changes_since(seq);
    assert!(!changes.is_empty());
    assert!(later > seq);

    let displays = remote.displays().expect("the monitors");
    assert_eq!(displays.len(), 3);
    assert_eq!(displays[1].rect.x, -2560);
    let look = remote.look(&LookTarget::Display(2), 64);
    assert_eq!(look.expect("a picture").rect, displays[1].rect);
    let look = remote.look(&LookTarget::Screen, 64).expect("a picture");
    assert_eq!(&look.png[..8], b"\x89PNG\r\n\x1a\n");

    // Every act is in the host's audit log, after the line of its start.
    let lines: usize = std::fs::read_dir(dir.join("audit"))
        .expect("the audit folder")
        .map(|entry| {
            std::fs::read_to_string(entry.expect("an entry").path())
                .expect("a log file")
                .lines()
                .count()
        })
        .sum();
    assert_eq!(lines, 2);

    // A stop holds, and nothing on this trait lifts it.
    remote.stop("test over");
    assert_eq!(remote.status().state, RunState::Stopped);
    let refused = remote.act(
        &[Step::Invoke {
            target: "e1".into(),
        }],
        true,
    );
    assert_eq!(refused[0].effect, Effect::Refused);
    assert!(
        dir.join("state").join("stopped").exists(),
        "the stop is on record"
    );

    let _ = Command::new(EXE)
        .args(["--fake", "serve", "--shutdown"])
        .env("DESKHAWK_STATE_DIR", dir.join("state"))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    let ended = Instant::now();
    while ended.elapsed() < Duration::from_secs(5) {
        if matches!(host.try_wait(), Ok(Some(_))) {
            break;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    let _ = host.kill();
    let _ = host.wait();
    let _ = std::fs::remove_dir_all(&dir);
}
