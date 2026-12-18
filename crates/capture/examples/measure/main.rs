//! Measurements on the fixture window: `cargo run --example measure`.
//!
//! Starts `deskhawk-fixture`, captures that window and nothing else, and
//! prints the median of 20 runs of each measurement. The fixture's `Add`
//! button is pressed with its own message; no input is sent. The only text
//! printed is the fixture's.

#[cfg(windows)]
mod run;

#[cfg(windows)]
fn main() {
    run::main();
}

#[cfg(not(windows))]
fn main() {
    eprintln!("measure: live capture is measured on Windows only");
}
