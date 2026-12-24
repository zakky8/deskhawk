//! `deskhawk add`, driven by running the built `deskhawk` binary. It reaches no
//! engine host and writes nothing.

use std::process::Command;

fn run(args: &[&str]) -> (Option<i32>, String, String) {
    let done = Command::new(env!("CARGO_BIN_EXE_deskhawk"))
        .args(args)
        .env("DESKHAWK_NO_AUTOSTART", "1")
        .output()
        .expect("the program runs");
    let text = |bytes| String::from_utf8(bytes).expect("UTF-8");
    (done.status.code(), text(done.stdout), text(done.stderr))
}

#[test]
fn add_is_not_in_this_version_whatever_follows_the_word() {
    for args in [
        &["add"][..],
        &["add", "claude"],
        &["add", "claude", "--undo"],
        &["add", "--help"],
        &["--fake", "add"],
    ] {
        let (code, out, err) = run(args);
        assert_eq!(
            (code, out.as_str(), err.as_str()),
            (Some(2), "", "deskhawk add is not in this version\n"),
            "{args:?}"
        );
    }
}

#[test]
fn the_help_does_not_name_add() {
    let (code, out, _) = run(&["--help"]);
    assert_eq!(code, Some(0));
    assert!(out.contains("deskhawk pilot"));
    assert!(!out.contains("deskhawk add"));
}
