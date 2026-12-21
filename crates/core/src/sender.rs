//! Sends the output devices' colours as Art-Net.
//!
//! One thread for all devices. It sleeps on a condition variable until a device's colours
//! change, sends at most `max_fps` frames a second, and resends every universe once a second
//! without changes, as Art-Net nodes expect. Devices sending to the same address and universe
//! share one frame, so they do not blank each other's channels.

use crate::dmx::UNIVERSE_SIZE;
use crate::engine::MAX_FPS;
use crate::fixture::Rgb;
use crate::output::{OutputDevice, Universes, art_dmx};
use std::collections::BTreeMap;
use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicBool, AtomicU16, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// Art-Net nodes hold the last frame for a few seconds; resend before they let go.
const KEEP_ALIVE: Duration = Duration::from_secs(1);
const STATUS_EVERY: Duration = Duration::from_secs(1);

/// What the sender did in the last second, for the tab.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SendStatus {
    /// Frames (one per address and universe) sent in the last second.
    pub frames_per_second: u32,
    /// Problems, as sentences.
    pub errors: Vec<String>,
}

/// Receives the once-a-second report. Called from the sender thread.
pub type Report = Box<dyn FnMut(&SendStatus) + Send>;

struct Device {
    config: OutputDevice,
    address: Option<SocketAddr>,
    colors: Vec<Rgb>,
}

struct State {
    devices: Vec<Device>,
    changed: bool,
    errors: Vec<String>,
}

struct Shared {
    state: Mutex<State>,
    wake: Condvar,
    stop: AtomicBool,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Hands colours to the sender; cheap to clone, usable from any thread.
#[derive(Clone)]
pub struct Colors {
    shared: Arc<Shared>,
}

impl std::fmt::Debug for Colors {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Colors").finish_non_exhaustive()
    }
}

impl Colors {
    /// New colours for the device called `name` (one per LED).
    pub fn set(&self, name: &str, colors: &[Rgb]) {
        let mut state = self.shared.lock();
        if let Some(d) = state.devices.iter_mut().find(|d| d.config.name == name)
            && d.colors != colors
        {
            colors.clone_into(&mut d.colors);
            state.changed = true;
            self.shared.wake.notify_one();
        }
    }
}

/// The running sender. Dropping it stops the thread; nothing more is sent.
pub struct Sender {
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
    port: Arc<AtomicU16>,
}

impl std::fmt::Debug for Sender {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Sender").finish_non_exhaustive()
    }
}

impl Sender {
    /// Starts sending for the enabled `devices` (black until colours arrive). `port` receives
    /// the local UDP port frames leave from, so the Art-Net input can skip its own frames.
    #[must_use]
    pub fn start(
        devices: &[OutputDevice],
        max_fps: u32,
        port: Arc<AtomicU16>,
        report: Report,
    ) -> Self {
        // Addresses are resolved on the sender thread: a host name lookup may take a while.
        let devices = devices
            .iter()
            .filter(|d| d.enabled)
            .map(|config| Device {
                address: None,
                colors: Vec::new(),
                config: config.clone(),
            })
            .collect();
        let shared = Arc::new(Shared {
            state: Mutex::new(State {
                devices,
                changed: true,
                errors: Vec::new(),
            }),
            wake: Condvar::new(),
            stop: AtomicBool::new(false),
        });
        let frame = Duration::from_secs(1) / max_fps.clamp(1, MAX_FPS);
        let thread_shared = shared.clone();
        let thread_port = port.clone();
        let thread = std::thread::Builder::new()
            .name("artnet-sender".into())
            .spawn(move || run(&thread_shared, frame, &thread_port, report))
            .map_err(|e| {
                shared
                    .lock()
                    .errors
                    .push(format!("Cannot start sending: {e}"));
            })
            .ok();
        Self {
            shared,
            thread,
            port,
        }
    }

    /// Where device handlers put colours.
    #[must_use]
    pub fn colors(&self) -> Colors {
        Colors {
            shared: self.shared.clone(),
        }
    }
}

impl Drop for Sender {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Relaxed);
        self.shared.wake.notify_all();
        if let Some(t) = self.thread.take() {
            // A panicked thread has nothing left to clean up.
            let _ = t.join();
        }
        self.port.store(0, Ordering::Relaxed);
    }
}

/// The frames to send now: levels per address and universe.
fn compose(state: &State) -> BTreeMap<(SocketAddr, u16), [u8; UNIVERSE_SIZE]> {
    let mut by_address: BTreeMap<SocketAddr, Universes> = BTreeMap::new();
    for d in &state.devices {
        if let Some(address) = d.address {
            d.config
                .write(&d.colors, by_address.entry(address).or_default());
        }
    }
    by_address
        .into_iter()
        .flat_map(|(address, universes)| {
            universes
                .into_iter()
                .map(move |(universe, levels)| ((address, universe), levels))
        })
        .collect()
}

fn open_socket() -> std::io::Result<UdpSocket> {
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0))?;
    socket.set_broadcast(true)?;
    Ok(socket)
}

fn run(shared: &Shared, frame: Duration, port: &AtomicU16, mut report: Report) {
    let socket = match open_socket() {
        Ok(s) => s,
        Err(e) => {
            shared
                .lock()
                .errors
                .push(format!("Cannot open a socket to send: {e}"));
            report(&SendStatus {
                frames_per_second: 0,
                errors: shared.lock().errors.clone(),
            });
            return;
        }
    };
    if let Ok(local) = socket.local_addr() {
        port.store(local.port(), Ordering::Relaxed);
    }
    resolve(shared);
    let mut sequence: BTreeMap<(SocketAddr, u16), u8> = BTreeMap::new();
    let mut last_send: Option<Instant> = None;
    let mut next_status = Instant::now();
    let mut sent = 0u32;
    let mut state = shared.lock();
    while !shared.stop.load(Ordering::Relaxed) {
        let now = Instant::now();
        if now >= next_status {
            let status = SendStatus {
                frames_per_second: std::mem::take(&mut sent),
                errors: state.errors.clone(),
            };
            drop(state);
            report(&status);
            next_status = now + STATUS_EVERY;
            state = shared.lock();
            continue;
        }
        let ready = last_send.map_or(now, |t| t + frame);
        let due = last_send.is_none_or(|t| now >= t + KEEP_ALIVE);
        if (state.changed && now >= ready) || due {
            state.changed = false;
            let frames = compose(&state);
            drop(state);
            for (key, levels) in frames {
                // Sequence 1-255; 0 would switch resequencing off at the receiver.
                let seq = sequence.entry(key).or_insert(0);
                *seq = seq.wrapping_add(1).max(1);
                if let Some(datagram) = art_dmx(key.1, *seq, &levels) {
                    match socket.send_to(&datagram, key.0) {
                        Ok(_) => sent = sent.saturating_add(1),
                        Err(e) => record(shared, format!("Sending to {}: {e}", key.0)),
                    }
                }
            }
            last_send = Some(now);
            state = shared.lock();
            continue;
        }
        let mut wake = next_status.min(last_send.map_or(now, |t| t + KEEP_ALIVE));
        if state.changed {
            wake = wake.min(ready);
        }
        state = shared
            .wake
            .wait_timeout(state, wake.saturating_duration_since(now))
            .unwrap_or_else(PoisonError::into_inner)
            .0;
    }
}

/// Looks up every device's target, without holding the state while names resolve.
fn resolve(shared: &Shared) {
    let configs: Vec<OutputDevice> = shared
        .lock()
        .devices
        .iter()
        .map(|d| d.config.clone())
        .collect();
    let addresses: Vec<_> = configs.iter().map(OutputDevice::address).collect();
    let mut state = shared.lock();
    for (d, address) in state.devices.iter_mut().zip(&addresses) {
        d.address = address.as_ref().ok().copied();
    }
    drop(state);
    for problem in addresses.into_iter().filter_map(Result::err) {
        record(shared, problem);
    }
}

fn record(shared: &Shared, message: String) {
    let mut state = shared.lock();
    if !state.errors.contains(&message) {
        state.errors.push(message);
        let excess = state.errors.len().saturating_sub(5);
        state.errors.drain(..excess);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::artnet::{Packet, parse};
    use std::sync::mpsc;

    fn listener() -> (UdpSocket, u16) {
        let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
        socket
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let port = socket.local_addr().unwrap().port();
        (socket, port)
    }

    fn next_dmx(socket: &UdpSocket) -> (u16, Vec<u8>) {
        let mut buf = [0u8; 1024];
        let (n, _) = socket.recv_from(&mut buf).unwrap();
        match parse(&buf[..n]) {
            Some(Packet::Dmx { universe, data }) => (universe, data),
            other => panic!("unexpected {other:?}"),
        }
    }

    fn device(name: &str, port: u16, dmx_start: u32) -> OutputDevice {
        OutputDevice {
            name: name.into(),
            target: format!("127.0.0.1:{port}"),
            universe: 2,
            dmx_start,
            ..OutputDevice::default()
        }
    }

    #[test]
    fn colours_go_out_merged_per_universe() {
        let (rx, port) = listener();
        let own = Arc::new(AtomicU16::new(0));
        let (tx, statuses) = mpsc::channel();
        let sender = Sender::start(
            &[device("a", port, 1), device("b", port, 4)],
            120,
            own.clone(),
            Box::new(move |s| {
                let _ = tx.send(s.clone());
            }),
        );
        // First frame: black.
        let (universe, data) = next_dmx(&rx);
        assert_eq!((universe, &data[..6]), (2, &[0u8; 6][..]));

        sender.colors().set("a", &[Rgb { r: 1, g: 2, b: 3 }]);
        sender.colors().set("b", &[Rgb { r: 4, g: 5, b: 6 }]);
        sender.colors().set("unknown", &[Rgb { r: 9, g: 9, b: 9 }]);
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            let (_, data) = next_dmx(&rx);
            if data[..6] == [1, 2, 3, 4, 5, 6] {
                break;
            }
            assert!(Instant::now() < deadline, "colours never arrived");
        }
        assert_ne!(own.load(Ordering::Relaxed), 0, "own port published");
        let status = statuses.recv_timeout(Duration::from_secs(3)).unwrap();
        assert_eq!(status.errors, Vec::<String>::new());
        drop(sender);
        assert_eq!(own.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn unchanged_colours_are_resent_once_a_second() {
        let (rx, port) = listener();
        let sender = Sender::start(
            &[device("a", port, 1)],
            120,
            Arc::new(AtomicU16::new(0)),
            Box::new(|_| {}),
        );
        next_dmx(&rx);
        let started = Instant::now();
        next_dmx(&rx);
        let gap = started.elapsed();
        assert!(gap > Duration::from_millis(700), "resent after {gap:?}");
        drop(sender);
    }

    #[test]
    fn bad_targets_and_disabled_devices_are_reported_or_skipped() {
        let (tx, statuses) = mpsc::channel();
        let mut off = device("off", 1, 1);
        off.enabled = false;
        let bad = OutputDevice {
            name: "bad".into(),
            target: "no such host.invalid".into(),
            ..OutputDevice::default()
        };
        let sender = Sender::start(
            &[bad, off],
            30,
            Arc::new(AtomicU16::new(0)),
            Box::new(move |s| {
                let _ = tx.send(s.clone());
            }),
        );
        let status = statuses.recv_timeout(Duration::from_secs(3)).unwrap();
        assert_eq!(status.errors.len(), 1);
        assert!(status.errors[0].contains("\"bad\""), "{:?}", status.errors);
        assert_eq!(status.frames_per_second, 0);
        drop(sender);
    }
}
