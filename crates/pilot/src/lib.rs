//! The pilot core: a realtime voice model that stays connected, receives the
//! screen as event text and frames, and acts through the engine.
//!
//! The pieces, from the outside in:
//!
//! - [`backend`]: the one interface every realtime backend sits behind, and
//!   the settings of a session.
//! - [`gemini_live`], [`openai_realtime`]: the two network backends. Their
//!   wire formats come from the providers' documentation and have not been
//!   run against a live service.
//! - [`mock`]: the scripted backend and the loopback servers the tests use.
//! - [`tools`]: the five tools the model has, and how a call becomes steps.
//! - [`render`]: how changes, scenes and results become compact text.
//! - [`frames`]: scaling and encoding of frames.
//! - [`session`]: the loop that joins a backend to a desktop.
//! - [`planner`]: the slower, stronger model behind `ask_planner`.
//! - [`audio`]: resampling, the half-duplex gate, playback, and the devices.
//! - [`consent`]: what the person is told before anything leaves the PC.
//! - [`fake`]: a small in-memory desktop for tests and dry runs.
//! - [`pointer`]: a desktop wrapper that shows where each step acts.
//! - [`redact`]: keys never reach a log or an error.
//!
//! The assistant that takes typed tasks is not built yet. Its modules are
//! [`assistant`], [`brain`], [`face`], [`hosted`], [`keys`], [`platform`],
//! [`setup`] and [`stream`]; its core is the crate `deskhawk-assist`.
//!
//! The library works against `Arc<dyn deskhawk_core::Desktop>` only and
//! never touches a real window itself; the program `deskhawk-pilot` joins it
//! to the engine. The library never writes to stdout; with
//! `DESKHAWK_DEBUG` set it writes kinds, counts and timings to stderr.

pub mod assistant;
pub mod audio;
pub mod backend;
pub mod brain;
pub mod consent;
pub mod face;
pub mod fake;
pub mod frames;
pub mod gemini_live;
pub mod hosted;
pub mod keys;
pub mod mock;
pub mod openai_realtime;
pub mod planner;
pub mod platform;
pub mod pointer;
pub mod redact;
pub mod render;
pub mod session;
pub mod setup;
pub mod stream;
pub mod tls;
pub mod tools;
mod ws;

pub use backend::{
    connect, BackendInfo, BackendKind, ChannelSession, ConnectOptions, Event, FrameFormat,
    Outgoing, PilotConfig, RealtimeSession, SessionGone, ToolDecl,
};
pub use redact::Secret;
pub use session::{run, RunOptions, SessionInput, SessionParts, SessionReport};
