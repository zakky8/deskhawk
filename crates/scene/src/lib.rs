//! What every backend shares. Pure Rust: no operating-system code, so all
//! of it is unit-tested anywhere.
//!
//! - `scene` turns a read into elements with stable refs, filters them and
//!   diffs two reads.
//! - `timeline` is the numbered ring buffer of changes.
//! - `rank` orders the hits of `find`.
//! - `keys` parses chords into virtual-key codes.
//! - `held` keeps a button or keys down for a drag, a hold and a click with
//!   modifiers, and always lets go.
//! - `open` decides what the `open` step may open on each system.
//! - `set` judges a `set` step by the value the control has afterwards.

pub mod held;
pub mod keys;
pub mod open;
pub mod rank;
pub mod scene;
pub mod set;
pub mod timeline;
