//! sACN (ANSI E1.31) input, through the `sacn` crate: multicast joins, sequence checks,
//! priorities, source merging and universe synchronisation are its job.

use crate::dmx::{Protocol, UniverseId};
use crate::input::{POLL, Sink, is_timeout};
use sacn::error::errors::SacnError;
use sacn::receive::SacnReceiver;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// sACN's UDP port.
pub const PORT: u16 = 5568;

/// DMX512 null start code: level data. Other start codes (per-address priority 0xDD, ...) carry
/// no levels.
const NULL_START_CODE: u8 = 0;

/// Pause after an unexpected receive error, so a persistent one does not spin.
const ERROR_BACKOFF: Duration = Duration::from_millis(200);

/// Opens a receiver on `interface` (`0.0.0.0` for the default one) for `universes`.
///
/// # Errors
/// When the socket cannot be bound or a multicast group cannot be joined.
pub fn open(interface: Ipv4Addr, universes: &[u16]) -> Result<SacnReceiver, SacnError> {
    let mut receiver = SacnReceiver::with_ip(SocketAddr::new(IpAddr::V4(interface), PORT), None)?;
    receiver.listen_universes(universes)?;
    Ok(receiver)
}

/// Receives until `stop` is set, handing level frames to `sink`.
pub fn run(receiver: &mut SacnReceiver, sink: &dyn Sink, stop: &AtomicBool) {
    let mut last_error = String::new();
    while !stop.load(Ordering::Relaxed) {
        match receiver.recv(Some(POLL)) {
            Ok(frames) => {
                for frame in frames {
                    if let Some((&NULL_START_CODE, levels)) = frame.values.split_first() {
                        sink.dmx(
                            UniverseId {
                                protocol: Protocol::Sacn,
                                universe: frame.universe,
                            },
                            levels,
                        );
                    }
                }
            }
            Err(SacnError::Io(e)) if is_timeout(&e) => {}
            // A source stopped, or one appeared: not a fault, the next frames carry on.
            Err(SacnError::UniverseTimeout(..) | SacnError::SourceDiscovered(_)) => {}
            Err(e) => {
                // Report each new kind once: malformed or out-of-sequence packets repeat.
                let message = format!("sACN: {e}");
                if message != last_error {
                    sink.error(message.clone());
                    last_error = message;
                }
                // Only a socket fault can repeat without new packets arriving.
                if matches!(e, SacnError::Io(_)) {
                    std::thread::sleep(ERROR_BACKOFF);
                }
            }
        }
    }
}
