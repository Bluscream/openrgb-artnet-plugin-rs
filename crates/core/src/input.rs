//! What the receivers report to.

use crate::dmx::UniverseId;
use std::io;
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

/// A receive timeout (`TimedOut` on Windows, `WouldBlock` elsewhere).
#[must_use]
pub fn is_timeout(e: &io::Error) -> bool {
    matches!(
        e.kind(),
        io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock
    )
}
