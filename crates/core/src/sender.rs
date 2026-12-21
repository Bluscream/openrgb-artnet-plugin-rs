//! Sends the output devices' colours as Art-Net.
//!
//! One send thread for all devices. It sleeps on a condition variable until a device's colours
//! change, sends at most `max_fps` frames a second, and resends every universe once a second
//! without changes, as Art-Net nodes expect. Devices sending to the same address and universe
//! share one frame, so they do not blank each other's channels.
//!
//! Host names are looked up by a separate resolver thread, retried until they resolve. Nothing
//! waits for it: stopping the sender happens on OpenRGB's GUI thread, which a slow lookup must
//! not hold up. IP addresses need no lookup and are used at once.

use crate::dmx::UNIVERSE_SIZE;
use crate::engine::MAX_FPS;
use crate::fixture::Rgb;
use crate::output::{OutputDevice, Universes, art_dmx};
use crate::problems::Problems;
use std::collections::BTreeMap;
use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicBool, AtomicU16, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// Art-Net nodes hold the last frame for a few seconds; resend before they let go.
const KEEP_ALIVE: Duration = Duration::from_secs(1);
const STATUS_EVERY: Duration = Duration::from_secs(1);
/// How long to wait before looking up a host name that did not resolve.
const RETRY_LOOKUP: Duration = Duration::from_secs(15);

/// What the sender did in the last second, for the tab.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SendStatus {
    /// Frames (one per address and universe) sent in the last second.
    pub frames_per_second: u32,
    /// Problems, as sentences.
    pub errors: Vec<String>,
}

/// Receives the once-a-second report. Called from the send thread.
pub type Report = Box<dyn FnMut(&SendStatus) + Send>;

struct Device {
    config: OutputDevice,
    /// Where frames go; `None` while a host name is not resolved.
    address: Option<SocketAddr>,
    colors: Vec<Rgb>,
}

struct State {
    devices: Vec<Device>,
    changed: bool,
    frame: Duration,
    problems: Problems,
    /// The resolver has names to look up.
    lookups: bool,
}

struct Shared {
    state: Mutex<State>,
    /// Wakes the send thread.
    wake: Condvar,
    /// Wakes the resolver thread.
    resolve: Condvar,
    stop: AtomicBool,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn stopped(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }
}

/// Prefix of the problems that belong to a device.
fn device_prefix(name: &str) -> String {
    format!("\"{name}\":")
}

fn frame_for(max_fps: u32) -> Duration {
    Duration::from_secs(1) / max_fps.clamp(1, MAX_FPS)
}

/// The devices for `configs` (enabled ones), keeping colours and addresses of devices that
/// stay. Clears the problems of devices that changed; true when a host name needs a lookup.
fn build(
    configs: &[OutputDevice],
    old: &mut Vec<Device>,
    problems: &mut Problems,
) -> (Vec<Device>, bool) {
    let mut lookups = false;
    let devices = configs
        .iter()
        .filter(|c| c.enabled)
        .map(|config| {
            let previous = old
                .iter()
                .position(|d| d.config.name == config.name)
                .map(|i| old.swap_remove(i));
            let mut colors = previous
                .as_ref()
                .map(|d| d.colors.clone())
                .unwrap_or_default();
            colors.resize(usize::try_from(config.leds).unwrap_or(0), Rgb::default());
            let address = match &previous {
                Some(d) if d.config.target == config.target => d.address,
                _ => {
                    problems.clear(&device_prefix(&config.name));
                    config.literal_address()
                }
            };
            lookups |= address.is_none();
            Device {
                config: config.clone(),
                address,
                colors,
            }
        })
        .collect();
    for gone in old.iter() {
        problems.clear(&device_prefix(&gone.config.name));
    }
    (devices, lookups)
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

    /// The colours last set for `name`, if it is sending.
    #[must_use]
    pub fn get(&self, name: &str) -> Option<Vec<Rgb>> {
        self.shared
            .lock()
            .devices
            .iter()
            .find(|d| d.config.name == name)
            .map(|d| d.colors.clone())
    }
}

/// The running sender. Dropping it stops the send thread; nothing more is sent.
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
        let mut problems = Problems::default();
        let (devices, lookups) = build(devices, &mut Vec::new(), &mut problems);
        let shared = Arc::new(Shared {
            state: Mutex::new(State {
                devices,
                changed: true,
                frame: frame_for(max_fps),
                problems,
                lookups,
            }),
            wake: Condvar::new(),
            resolve: Condvar::new(),
            stop: AtomicBool::new(false),
        });
        // The resolver is never joined (see the module docs); it ends with the stop flag.
        let resolver_shared = shared.clone();
        if let Err(e) = std::thread::Builder::new()
            .name("artnet-resolver".into())
            .spawn(move || resolver(&resolver_shared))
        {
            shared
                .lock()
                .problems
                .lasting(format!("Cannot look up host names: {e}"));
        }
        let thread_shared = shared.clone();
        let thread_port = port.clone();
        let thread = match std::thread::Builder::new()
            .name("artnet-sender".into())
            .spawn(move || run(&thread_shared, &thread_port, report))
        {
            Ok(t) => Some(t),
            Err(e) => {
                shared
                    .lock()
                    .problems
                    .lasting(format!("Cannot start sending: {e}"));
                None
            }
        };
        Self {
            shared,
            thread,
            port,
        }
    }

    /// Changes the devices and the update rate without stopping: devices that stay keep
    /// their colours (and resolved address, if their target is the same).
    pub fn reconfigure(&self, devices: &[OutputDevice], max_fps: u32) {
        let mut state = self.shared.lock();
        let mut old = std::mem::take(&mut state.devices);
        let (devices, lookups) = build(devices, &mut old, &mut state.problems);
        state.devices = devices;
        state.frame = frame_for(max_fps);
        state.changed = true;
        state.lookups |= lookups;
        drop(state);
        self.shared.wake.notify_one();
        self.shared.resolve.notify_one();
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
        // Under the lock, so the threads cannot miss the wakeup between check and sleep.
        let state = self.shared.lock();
        self.shared.stop.store(true, Ordering::Relaxed);
        drop(state);
        self.shared.wake.notify_all();
        self.shared.resolve.notify_all();
        if let Some(t) = self.thread.take() {
            // A panicked thread has nothing left to clean up.
            let _ = t.join();
        }
        self.port.store(0, Ordering::Relaxed);
    }
}

/// Looks up host names until they resolve; ends when the sender stops.
fn resolver(shared: &Shared) {
    let mut state = shared.lock();
    while !shared.stopped() {
        if !state.lookups {
            state = shared
                .resolve
                .wait(state)
                .unwrap_or_else(PoisonError::into_inner);
            continue;
        }
        state.lookups = false;
        let pending: Vec<OutputDevice> = state
            .devices
            .iter()
            .filter(|d| d.address.is_none())
            .map(|d| d.config.clone())
            .collect();
        drop(state);
        // The lookups may take long: without the lock, so sending goes on.
        let results: Vec<_> = pending.iter().map(OutputDevice::address).collect();
        state = shared.lock();
        let mut retry = false;
        for (config, result) in pending.iter().zip(results) {
            // Only if the device still sends to that target.
            let Some(d) = state
                .devices
                .iter_mut()
                .find(|d| d.config.name == config.name && d.config.target == config.target)
            else {
                continue;
            };
            match result {
                Ok(address) => {
                    d.address = Some(address);
                    state.problems.clear(&device_prefix(&config.name));
                    state.changed = true;
                }
                Err(problem) => {
                    state.problems.lasting(problem);
                    retry = true;
                }
            }
        }
        shared.wake.notify_one();
        if retry && !state.lookups {
            let (s, _) = shared
                .resolve
                .wait_timeout(state, RETRY_LOOKUP)
                .unwrap_or_else(PoisonError::into_inner);
            state = s;
            state.lookups = true;
        }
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

fn run(shared: &Shared, port: &AtomicU16, mut report: Report) {
    let socket = match open_socket() {
        Ok(s) => s,
        Err(e) => {
            let mut state = shared.lock();
            state
                .problems
                .lasting(format!("Cannot open a socket to send: {e}"));
            let errors = state.problems.current(Instant::now());
            drop(state);
            report(&SendStatus {
                frames_per_second: 0,
                errors,
            });
            return;
        }
    };
    if let Ok(local) = socket.local_addr() {
        port.store(local.port(), Ordering::Relaxed);
    }
    let mut sequence: BTreeMap<(SocketAddr, u16), u8> = BTreeMap::new();
    let mut last_send: Option<Instant> = None;
    let mut next_status = Instant::now();
    let mut sent = 0u32;
    let mut state = shared.lock();
    while !shared.stopped() {
        let now = Instant::now();
        if now >= next_status {
            let status = SendStatus {
                frames_per_second: std::mem::take(&mut sent),
                errors: state.problems.current(now),
            };
            drop(state);
            report(&status);
            next_status = now + STATUS_EVERY;
            state = shared.lock();
            continue;
        }
        let ready = last_send.map_or(now, |t| t + state.frame);
        let due = last_send.is_none_or(|t| now >= t + KEEP_ALIVE);
        if (state.changed && now >= ready) || due {
            state.changed = false;
            let frames = compose(&state);
            drop(state);
            let mut failures = Vec::new();
            for (key, levels) in frames {
                // Sequence 1-255; 0 would switch resequencing off at the receiver.
                let seq = sequence.entry(key).or_insert(0);
                *seq = seq.wrapping_add(1).max(1);
                if let Some(datagram) = art_dmx(key.1, *seq, &levels) {
                    match socket.send_to(&datagram, key.0) {
                        Ok(_) => sent = sent.saturating_add(1),
                        Err(e) => failures.push(format!("Sending to {}: {e}", key.0)),
                    }
                }
            }
            last_send = Some(now);
            state = shared.lock();
            for f in failures {
                state.problems.passing(f, now);
            }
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

    /// Waits for a frame whose first channels are `head`.
    fn wait_for(socket: &UdpSocket, head: &[u8]) {
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            let (_, data) = next_dmx(socket);
            if data[..head.len()] == *head {
                return;
            }
            assert!(Instant::now() < deadline, "never sent {head:?}");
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

    fn start(devices: &[OutputDevice]) -> (Sender, Arc<AtomicU16>, mpsc::Receiver<SendStatus>) {
        let own = Arc::new(AtomicU16::new(0));
        let (tx, statuses) = mpsc::channel();
        let sender = Sender::start(
            devices,
            120,
            own.clone(),
            Box::new(move |s| {
                let _ = tx.send(s.clone());
            }),
        );
        (sender, own, statuses)
    }

    #[test]
    fn colours_go_out_merged_per_universe() {
        let (rx, port) = listener();
        let (sender, own, statuses) = start(&[device("a", port, 1), device("b", port, 4)]);
        let (universe, data) = next_dmx(&rx);
        assert_eq!((universe, &data[..6]), (2, &[0u8; 6][..]), "black at first");

        sender.colors().set("a", &[Rgb { r: 1, g: 2, b: 3 }]);
        sender.colors().set("b", &[Rgb { r: 4, g: 5, b: 6 }]);
        sender.colors().set("unknown", &[Rgb { r: 9, g: 9, b: 9 }]);
        wait_for(&rx, &[1, 2, 3, 4, 5, 6]);
        assert_ne!(own.load(Ordering::Relaxed), 0, "own port published");
        let status = statuses.recv_timeout(Duration::from_secs(3)).unwrap();
        assert_eq!(status.errors, Vec::<String>::new());
        drop(sender);
        assert_eq!(own.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn unchanged_colours_are_resent_once_a_second() {
        let (rx, port) = listener();
        let (sender, _, _statuses) = start(&[device("a", port, 1)]);
        next_dmx(&rx);
        let started = Instant::now();
        next_dmx(&rx);
        let gap = started.elapsed();
        assert!(gap > Duration::from_millis(700), "resent after {gap:?}");
        drop(sender);
    }

    /// Changing devices keeps the colours of those that stay, and their frames go on.
    #[test]
    fn reconfiguring_keeps_colours_and_adds_devices() {
        let (rx, port) = listener();
        let (sender, _, _statuses) = start(&[device("a", port, 1)]);
        sender.colors().set("a", &[Rgb { r: 7, g: 7, b: 7 }]);
        wait_for(&rx, &[7, 7, 7]);
        sender.reconfigure(&[device("a", port, 1), device("b", port, 4)], 30);
        sender.colors().set("b", &[Rgb { r: 1, g: 1, b: 1 }]);
        wait_for(&rx, &[7, 7, 7, 1, 1, 1]);
        assert_eq!(
            sender.colors().get("a"),
            Some(vec![Rgb { r: 7, g: 7, b: 7 }])
        );
        let mut off = device("a", port, 1);
        off.enabled = false;
        sender.reconfigure(&[off, device("b", port, 4)], 30);
        assert_eq!(sender.colors().get("a"), None);
        wait_for(&rx, &[0, 0, 0, 1, 1, 1]);
    }

    /// A host name that does not resolve is reported, does not hold up the other devices, and
    /// stopping does not wait for the lookup.
    #[test]
    fn host_names_resolve_off_the_send_thread() {
        let (rx, port) = listener();
        let bad = OutputDevice {
            name: "bad".into(),
            target: "no-such-host.invalid".into(),
            ..OutputDevice::default()
        };
        let (sender, _, statuses) = start(&[bad, device("ip", port, 1)]);
        next_dmx(&rx); // the IP device sends at once
        let status = loop {
            let s = statuses.recv_timeout(Duration::from_secs(10)).unwrap();
            if !s.errors.is_empty() {
                break s;
            }
        };
        assert!(
            status.errors[0].starts_with("\"bad\":"),
            "{:?}",
            status.errors
        );

        // Removing the device clears its problem.
        sender.reconfigure(&[device("ip", port, 1)], 30);
        let status = loop {
            let s = statuses.recv_timeout(Duration::from_secs(3)).unwrap();
            if s.errors.is_empty() {
                break s;
            }
        };
        assert!(status.frames_per_second <= 2);
        let started = Instant::now();
        drop(sender);
        assert!(started.elapsed() < Duration::from_millis(500));
    }
}
