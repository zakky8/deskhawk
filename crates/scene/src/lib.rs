//! What every backend shares. Pure Rust: no operating-system code, so all
//! of it is unit-tested anywhere.
//!
//! - `scene` turns a read into elements with stable refs, filters them and
//!   diffs two reads.
//! - `timeline` is the numbered ring buffer of changes.
//! - `rank` orders the hits of `find`.
//! - `keys` parses chords into virtual-key codes.
//! - `system_keys` knows the chords that the system answers itself.
//! - `held` keeps a button or keys down for a drag, a hold and a click with
//!   modifiers, and always lets go.
//! - `open` decides what the `open` step may open on each system.
//! - `paste` takes a text over the clipboard and puts the old content back.
//! - `lend` keeps what was on the clipboard meanwhile, on a thread of its own.
//! - `set` judges a `set` step by the value the control has afterwards.

pub mod held;
pub mod keys;
pub mod lend;
pub mod open;
pub mod paste;
pub mod rank;
pub mod scene;
pub mod set;
pub mod system_keys;
pub mod timeline;
