// SPDX-License-Identifier: GPL-3.0-or-later
//! Wakeline networking (ADRs 0004, 0005, 0008).
//!
//! - [`server`]: the authoritative game server, embeddable in a client.
//! - [`link`]: the client side of a connection, local or over QUIC.
//! - [`tls`]: self-signed certificates and fingerprint pinning.
//! - [`discovery`]: mDNS adverts and browsing on the LAN.

pub mod discovery;
pub mod link;
pub mod server;
pub mod tls;

use std::sync::OnceLock;
use std::time::Instant;

pub use link::{Link, LinkEvent, RemoteLink, connect, reconnect};
pub use server::{LocalLink, ServerConfig, ServerHandle, start};
pub use tls::Fingerprint;

/// The UDP port games listen on by default.
pub const DEFAULT_PORT: u16 = 47_430;

/// Microseconds since this process first asked: the clock clients stamp
/// pings with, here and in the link threads alike.
pub fn clock_us() -> u64 {
    static EPOCH: OnceLock<Instant> = OnceLock::new();
    EPOCH.get_or_init(Instant::now).elapsed().as_micros() as u64
}
