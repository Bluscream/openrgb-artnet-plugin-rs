//! Art-Net input: `ArtDmx` frames and `ArtSync` over UDP.

use crate::dmx::{Protocol, UNIVERSE_SIZE, UniverseId};
use crate::input::{POLL, Sink, is_timeout};
use artnet_protocol::ArtCommand;
use socket2::{Domain, Socket, Type};
use std::io;
use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicBool, AtomicU16, Ordering};

/// Art-Net's UDP port.
pub const DEFAULT_PORT: u16 = 6454;

/// What an Art-Net datagram means for us.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Packet {
    /// DMX data for a universe (port address).
    Dmx {
        /// 15-bit port address
        universe: u16,
        /// Channel values, at most 512
        data: Vec<u8>,
    },
    /// Show the frames received so far.
    Sync,
}

/// Parses a datagram; `None` for anything that is not a valid `ArtDmx` or `ArtSync`.
#[must_use]
pub fn parse(datagram: &[u8]) -> Option<Packet> {
    match ArtCommand::from_buffer(datagram).ok()? {
        ArtCommand::Output(output) => {
            // The crate hands over everything after the header; the length field says how
            // much of it is DMX (2-512, even; a sender may pad an odd count).
            let length = usize::from(*output.length);
            let data = output.data.as_ref();
            if length == 0 || length > UNIVERSE_SIZE || length > data.len() {
                return None;
            }
            Some(Packet::Dmx {
                universe: u16::from(output.port_address),
                data: data[..length].to_vec(),
            })
        }
        ArtCommand::Sync => Some(Packet::Sync),
        _ => None,
    }
}

/// Binds the Art-Net port on every interface. Address reuse lets other Art-Net software on
/// this PC keep receiving broadcasts.
///
/// # Errors
/// When the socket cannot be created or bound.
pub fn bind(port: u16) -> io::Result<UdpSocket> {
    let socket = Socket::new(Domain::IPV4, Type::DGRAM, None)?;
    socket.set_reuse_address(true)?;
    socket.set_broadcast(true)?;
    socket.bind(&SocketAddr::from((Ipv4Addr::UNSPECIFIED, port)).into())?;
    let socket: UdpSocket = socket.into();
    socket.set_read_timeout(Some(POLL))?;
    Ok(socket)
}

/// Receives until `stop` is set, handing frames and syncs to `sink`. Datagrams from local UDP
/// port `own` (this plugin's own sender, whose broadcasts come back to this PC; 0 for none)
/// are skipped.
pub fn run(socket: &UdpSocket, sink: &dyn Sink, stop: &AtomicBool, own: &AtomicU16) {
    // The largest UDP payload: Windows fails a receive (WSAEMSGSIZE) instead of truncating
    // when a datagram does not fit, and an ArtDmx is only 530 bytes, but anyone on the network
    // may send more.
    let mut buf = vec![0u8; MAX_DATAGRAM];
    let mut last_error = String::new();
    while !stop.load(Ordering::Relaxed) {
        match socket.recv_from(&mut buf) {
            Ok((_, from)) if is_own(from, own) => {}
            Ok((n, _)) => match parse(&buf[..n]) {
                Some(Packet::Dmx { universe, data }) => sink.dmx(
                    UniverseId {
                        protocol: Protocol::Artnet,
                        universe,
                    },
                    &data,
                ),
                Some(Packet::Sync) => sink.sync(),
                None => {}
            },
            Err(e) if is_timeout(&e) => {}
            // Windows reports ICMP "port unreachable" for earlier sends as a receive error.
            Err(e) if e.kind() == io::ErrorKind::ConnectionReset => {}
            // Anything else (a network change, an oversized datagram) is reported once per kind
            // and the socket kept: giving up would end the input until OpenRGB restarts.
            Err(e) => {
                let message = format!("Art-Net: {e}");
                if message != last_error {
                    sink.error(message.clone());
                    last_error = message;
                }
                std::thread::sleep(ERROR_BACKOFF);
            }
        }
    }
}

/// The largest UDP payload over IPv4.
const MAX_DATAGRAM: usize = 65_507;
/// Pause after an unexpected receive error, so a persistent one does not spin.
const ERROR_BACKOFF: std::time::Duration = std::time::Duration::from_millis(200);

/// Whether a datagram came from this plugin's own sender: from its local port and from an
/// address of this PC (one this PC can bind to).
fn is_own(from: SocketAddr, own: &AtomicU16) -> bool {
    let port = own.load(Ordering::Relaxed);
    port != 0 && from.port() == port && is_local(from.ip())
}

fn is_local(ip: std::net::IpAddr) -> bool {
    ip.is_loopback() || UdpSocket::bind(SocketAddr::new(ip, 0)).is_ok()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// An `ArtDmx` datagram as consoles send it.
    pub fn art_dmx(universe: u16, data: &[u8]) -> Vec<u8> {
        let mut p = b"Art-Net\0".to_vec();
        p.extend_from_slice(&0x5000u16.to_le_bytes());
        p.extend_from_slice(&[0, 14, 1, 0]); // version 14, sequence, physical
        p.extend_from_slice(&universe.to_le_bytes());
        let len = u16::try_from(data.len()).unwrap();
        p.extend_from_slice(&len.to_be_bytes());
        p.extend_from_slice(data);
        p
    }

    pub fn art_sync() -> Vec<u8> {
        let mut p = b"Art-Net\0".to_vec();
        p.extend_from_slice(&0x5200u16.to_le_bytes());
        p.extend_from_slice(&[0, 14, 0, 0]);
        p
    }

    #[test]
    fn parses_dmx_and_sync() {
        assert_eq!(
            parse(&art_dmx(0x0102, &[1, 2, 3, 4])),
            Some(Packet::Dmx {
                universe: 0x0102,
                data: vec![1, 2, 3, 4]
            })
        );
        assert_eq!(parse(&art_sync()), Some(Packet::Sync));
    }

    #[test]
    fn the_length_field_cuts_padding() {
        let mut p = art_dmx(1, &[9, 8, 0]);
        let at = p.len() - 5;
        p[at..at + 2].copy_from_slice(&2u16.to_be_bytes()); // says 2 channels, carries 3
        assert_eq!(
            parse(&p),
            Some(Packet::Dmx {
                universe: 1,
                data: vec![9, 8]
            })
        );
    }

    /// Regression: a datagram larger than the old 1 KB buffer ended the input for good.
    #[test]
    fn oversized_datagrams_do_not_stop_the_input() {
        use crate::dmx::UniverseId;
        use std::sync::Mutex;

        #[derive(Default)]
        struct Seen(Mutex<Vec<(UniverseId, Vec<u8>)>>, Mutex<Vec<String>>);
        impl Sink for Seen {
            fn dmx(&self, id: UniverseId, data: &[u8]) {
                self.0.lock().unwrap().push((id, data.to_vec()));
            }
            fn sync(&self) {}
            fn error(&self, message: String) {
                self.1.lock().unwrap().push(message);
            }
        }

        let socket = bind(0).unwrap();
        let port = socket.local_addr().unwrap().port();
        let seen = std::sync::Arc::new(Seen::default());
        let stop = std::sync::Arc::new(AtomicBool::new(false));
        let input = {
            let (seen, stop) = (seen.clone(), stop.clone());
            std::thread::spawn(move || run(&socket, seen.as_ref(), &stop, &AtomicU16::new(0)))
        };
        let tx = UdpSocket::bind("127.0.0.1:0").unwrap();
        tx.send_to(&[0u8; 4000], ("127.0.0.1", port)).unwrap();
        tx.send_to(&art_dmx(7, &[1, 2]), ("127.0.0.1", port))
            .unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        while seen.0.lock().unwrap().is_empty() && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        stop.store(true, Ordering::Relaxed);
        input.join().unwrap();
        let frames = seen.0.lock().unwrap();
        assert_eq!(frames.len(), 1, "the frame after the big datagram arrives");
        assert_eq!(frames[0].1, [1, 2]);
    }

    #[test]
    fn rejects_garbage_and_bad_lengths() {
        assert_eq!(parse(b""), None);
        assert_eq!(
            parse(b"Not-Art\0\x00\x50\0\x0e\0\0\0\0\0\x02\x01\x02"),
            None
        );
        assert_eq!(parse(&art_dmx(0, &[])), None, "length 0");
        let mut long = art_dmx(0, &[1, 2]);
        let at = long.len() - 4;
        long[at..at + 2].copy_from_slice(&600u16.to_be_bytes());
        assert_eq!(parse(&long), None, "length past the data");
        let mut poll = art_sync();
        poll[8..10].copy_from_slice(&0x2000u16.to_le_bytes());
        poll.extend_from_slice(&[0, 0]);
        assert_eq!(parse(&poll), None, "ArtPoll is not for us");
    }
}
