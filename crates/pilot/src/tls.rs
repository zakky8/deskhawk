//! One TLS setup for the whole crate: rustls with the `ring` provider.
//!
//! Both network clients here (the WebSocket in `ws.rs` and the HTTPS client
//! in `planner.rs`) take the process-wide default provider, so it is
//! installed once, before the first connection.

use std::sync::Once;

static INSTALL: Once = Once::new();

/// Install the `ring` crypto provider as the process default. Safe to call
/// any number of times and from any thread.
pub fn ensure_crypto_provider() {
    INSTALL.call_once(|| {
        // rustls marks the ring provider deprecated because it has no
        // post-quantum key exchange. The other provider (aws-lc-rs) needs a C
        // toolchain to build, which this project does not ask of a contributor.
        #[allow(deprecated)]
        let provider = rustls::crypto::ring::default_provider();
        // An error here only means another part of the program installed a
        // provider first, which serves just as well.
        let _ = provider.install_default();
    });
}
