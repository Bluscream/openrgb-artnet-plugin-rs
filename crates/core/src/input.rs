//! What the receivers report to.

use crate::dmx::UniverseId;
use std::io;
#[cfg(feature = "output")]
use std::net::{SocketAddr, UdpSocket};
#[cfg(feature = "output")]
use std::sync::Arc;
#[cfg(feature = "output")]
use std::sync::atomic::{AtomicU16, Ordering};
use std::time::Duration;

/// How long a receive call blocks before the receiver checks whether it should stop. Sockets
/// have no way to be woken from another thread, so this bounds how long stopping takes, and
/// stopping happens on OpenRGB's GUI thread: kept short (20 idle wakeups a second cost
/// nothing measurable).
pub const POLL: Duration = Duration::from_millis(50);

/// Receives what the inputs hear. Called from the receiver threads.
pub trait Sink: Send + Sync {
    /// A DMX frame (channel 1 first, at most 512 values).
    fn dmx(&self, id: UniverseId, data: &[u8]);
    /// Art-Net `ArtSync`: show the frames received so far.
    fn sync(&self);
    /// The receiver hit a problem; `message` is a sentence for the tab.
    fn error(&self, message: String);
}

/// The local UDP port this plugin's own Art-Net sender sends from (0 while it is not
/// sending): its broadcasts come back to this PC and must not count as input. Shared between
/// the sender, which sets it, and the Art-Net input, which checks it. Without the `output`
/// feature there is no sender, and nothing is ever filtered.
#[derive(Debug, Clone, Default)]
pub struct OwnPort(#[cfg(feature = "output")] Arc<AtomicU16>);

#[cfg(feature = "output")]
impl OwnPort {
    /// Publishes the sender's port (0: not sending).
    pub fn set(&self, port: u16) {
        self.0.store(port, Ordering::Relaxed);
    }

    /// The published port.
    #[must_use]
    pub fn get(&self) -> u16 {
        self.0.load(Ordering::Relaxed)
    }

    /// Whether a datagram came from the plugin's own sender: from its port and from an
    /// address of this PC (one this PC can bind to).
    #[must_use]
    pub fn sent(&self, from: SocketAddr) -> bool {
        let port = self.get();
        port != 0
            && from.port() == port
            && (from.ip().is_loopback() || UdpSocket::bind(SocketAddr::new(from.ip(), 0)).is_ok())
    }
}

#[cfg(not(feature = "output"))]
impl OwnPort {
    /// Never: there is no sender.
    #[must_use]
    pub fn sent(&self, _from: std::net::SocketAddr) -> bool {
        false
    }
}

/// A receive timeout (`TimedOut` on Windows, `WouldBlock` elsewhere).
#[must_use]
pub fn is_timeout(e: &io::Error) -> bool {
    matches!(
        e.kind(),
        io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock
    )
}
