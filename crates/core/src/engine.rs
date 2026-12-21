//! Runs the inputs and pushes mapped colours to an [`Output`] at a capped rate.
//!
//! Threads: one per input, blocking on its socket, and one output thread that sleeps on a
//! condition variable until a frame arrives (or, with Art-Net sync, until `ArtSync` does), then
//! writes the fixtures whose colours changed. It also reports a [`Status`] once a second.

use crate::dmx::{DmxStore, Protocol, UniverseId};
use crate::fixture::{Compiled, Rgb};
use crate::input::{OwnPort, Sink};
use crate::problems::Problems;
use crate::{artnet, e131};
use std::collections::{BTreeMap, HashSet};
use std::net::Ipv4Addr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// Highest supported update rate.
pub const MAX_FPS: u32 = 120;
/// How often [`Output::status`] is called.
const STATUS_EVERY: Duration = Duration::from_secs(1);

/// Art-Net input settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArtnetConfig {
    /// UDP port, normally [`artnet::DEFAULT_PORT`].
    pub port: u16,
    /// Show frames only when `ArtSync` arrives.
    pub wait_for_sync: bool,
}

/// sACN input settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SacnConfig {
    /// Interface address to join the multicast groups on; unspecified for the default one.
    pub interface: Ipv4Addr,
    /// Universes to join.
    pub universes: Vec<u16>,
}

/// What to listen to and how fast to update.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    /// Art-Net, if enabled.
    pub artnet: Option<ArtnetConfig>,
    /// sACN, if enabled and some fixture uses it.
    pub sacn: Option<SacnConfig>,
    /// Highest number of updates per second (1 to [`MAX_FPS`]).
    pub max_fps: u32,
}

/// Where colours go. Called from the output thread only.
pub trait Output: Send + 'static {
    /// Sets LEDs `start..start + colors.len()` of `device`, without sending them yet.
    fn set_leds(&mut self, device: u64, start: u32, colors: &[Rgb]);
    /// Sends `device`'s LEDs to the hardware; once per device and frame.
    fn flush(&mut self, device: u64);
    /// The once-a-second report.
    fn status(&mut self, status: &Status);
}

/// A universe that has sent data.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UniverseStatus {
    /// Which
    pub id: UniverseId,
    /// Time since its latest frame
    pub age: Duration,
    /// Channels 1-3; `None` for a universe no fixture uses (its data is not kept)
    pub head: Option<[u8; 3]>,
}

/// What the engine is doing, for the tab.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Status {
    /// Inputs that are receiving, as phrases ("Art-Net on UDP port 6454").
    pub listening: Vec<String>,
    /// Recent problems, as sentences.
    pub errors: Vec<String>,
    /// DMX packets received in the last second.
    pub packets_per_second: u32,
    /// Frames written in the last second.
    pub frames_per_second: u32,
    /// Universes that have sent data.
    pub universes: Vec<UniverseStatus>,
}

/// Universes no fixture uses that the status lists (when they were last seen); more are
/// counted as packets but not listed, so a flood of universes costs nothing.
const MAX_OTHER_UNIVERSES: usize = 16;

/// What has to be shown on the next frame.
#[derive(Debug, Default, Clone, Copy)]
struct Pending {
    /// Every fixture (new fixtures).
    all: bool,
    /// Fixtures of these protocols (new data), indexed like [`Protocol::ALL`].
    protocols: [bool; 2],
}

impl Pending {
    fn any(self) -> bool {
        self.all || self.protocols.iter().any(|p| *p)
    }

    fn covers(self, protocol: Protocol) -> bool {
        self.all || self.protocols[protocol_index(protocol)]
    }
}

fn protocol_index(protocol: Protocol) -> usize {
    Protocol::ALL
        .iter()
        .position(|p| *p == protocol)
        .unwrap_or(0)
}

struct State {
    /// Frames the fixtures read.
    store: DmxStore,
    /// Art-Net frames waiting for `ArtSync` (sync mode only).
    staged: DmxStore,
    /// Universes the fixtures read; only these are kept.
    wanted: HashSet<UniverseId>,
    /// Other universes that sent data, and when.
    others: BTreeMap<UniverseId, Instant>,
    fixtures: Vec<Compiled>,
    /// Colours last written per fixture; `None` until the first write.
    written: Vec<Option<Vec<Rgb>>>,
    pending: Pending,
    packets: u32,
    problems: Problems,
}

impl State {
    fn set_fixtures(&mut self, fixtures: Vec<Compiled>) {
        self.wanted = fixtures.iter().flat_map(Compiled::universe_ids).collect();
        let wanted = &self.wanted;
        self.store.retain(|id| wanted.contains(id));
        self.staged.retain(|id| wanted.contains(id));
        // A universe that just became used is no longer "not used by a fixture".
        self.others.retain(|id, _| !wanted.contains(id));
        self.written = vec![None; fixtures.len()];
        self.fixtures = fixtures;
        self.pending.all = true;
    }
}

struct Shared {
    state: Mutex<State>,
    wake: Condvar,
    stop: AtomicBool,
    wait_for_sync: bool,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn stopped(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }

    /// Stops the threads. Set under the lock, so the output thread cannot miss the wakeup
    /// between checking the flag and going to sleep.
    fn shut_down(&self) {
        let state = self.lock();
        self.stop.store(true, Ordering::Relaxed);
        drop(state);
        self.wake.notify_all();
    }
}

impl Sink for Shared {
    fn dmx(&self, id: UniverseId, data: &[u8]) {
        let now = Instant::now();
        let mut state = self.lock();
        state.packets = state.packets.saturating_add(1);
        if !state.wanted.contains(&id) {
            if state.others.len() < MAX_OTHER_UNIVERSES || state.others.contains_key(&id) {
                state.others.insert(id, now);
            }
            return;
        }
        if self.wait_for_sync && id.protocol == Protocol::Artnet {
            state.staged.set(id, data, now);
            return;
        }
        state.store.set(id, data, now);
        state.pending.protocols[protocol_index(id.protocol)] = true;
        self.wake.notify_one();
    }

    fn sync(&self) {
        if self.wait_for_sync {
            let mut state = self.lock();
            // What arrived before ArtSync is shown; what arrives after waits for the next one.
            let State { store, staged, .. } = &mut *state;
            store.absorb(staged);
            state.pending.protocols[protocol_index(Protocol::Artnet)] = true;
            self.wake.notify_one();
        }
    }

    fn error(&self, message: String) {
        self.lock().problems.passing(message, Instant::now());
    }
}

/// The running bridge. Dropping it stops every thread; the LEDs keep their last colours.
pub struct Engine {
    shared: Arc<Shared>,
    threads: Vec<JoinHandle<()>>,
}

impl std::fmt::Debug for Engine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Engine")
            .field("threads", &self.threads.len())
            .finish_non_exhaustive()
    }
}

impl Engine {
    /// Opens the inputs in `config` and starts writing `fixtures` to `output`. Inputs that
    /// cannot be opened are reported in [`Status::errors`]; the rest run anyway. Art-Net from
    /// local UDP port `own_port` (this plugin's sender; 0 for none) is ignored.
    #[must_use]
    pub fn start(
        config: &Config,
        fixtures: Vec<Compiled>,
        output: Box<dyn Output>,
        own_port: OwnPort,
    ) -> Self {
        let mut state = State {
            store: DmxStore::default(),
            staged: DmxStore::default(),
            wanted: HashSet::new(),
            others: BTreeMap::new(),
            fixtures: Vec::new(),
            written: Vec::new(),
            pending: Pending::default(),
            packets: 0,
            problems: Problems::default(),
        };
        state.set_fixtures(fixtures);
        let shared = Arc::new(Shared {
            state: Mutex::new(state),
            wake: Condvar::new(),
            stop: AtomicBool::new(false),
            wait_for_sync: config.artnet.as_ref().is_some_and(|a| a.wait_for_sync),
        });
        let mut engine = Self {
            shared,
            threads: Vec::new(),
        };
        let mut listening = Vec::new();
        if let Some(a) = &config.artnet {
            engine.start_artnet(a, &mut listening, own_port);
        }
        if let Some(s) = &config.sacn {
            engine.start_sacn(s, &mut listening);
        }
        let frame = Duration::from_secs(1) / config.max_fps.clamp(1, MAX_FPS);
        let shared = engine.shared.clone();
        engine.spawn("artnet-output", move || {
            output_loop(&shared, output, frame, &listening);
        });
        engine
    }

    fn start_artnet(
        &mut self,
        config: &ArtnetConfig,
        listening: &mut Vec<String>,
        own_port: OwnPort,
    ) {
        match artnet::bind(config.port) {
            Ok(socket) => {
                listening.push(format!("Art-Net on UDP port {}", config.port));
                let shared = self.shared.clone();
                self.spawn("artnet-input", move || {
                    artnet::run(&socket, shared.as_ref(), &shared.stop, &own_port);
                });
            }
            Err(e) => self.lasting(format!(
                "Art-Net: cannot listen on UDP port {}: {e}",
                config.port
            )),
        }
    }

    /// A problem that stays in the status as long as this engine runs.
    fn lasting(&self, message: String) {
        self.shared.lock().problems.lasting(message);
    }

    fn start_sacn(&mut self, config: &SacnConfig, listening: &mut Vec<String>) {
        if config.universes.is_empty() {
            return;
        }
        match e131::open(config.interface, &config.universes) {
            Ok(mut receiver) => {
                let list: Vec<String> = config.universes.iter().map(u16::to_string).collect();
                listening.push(format!("sACN universes {}", list.join(", ")));
                let shared = self.shared.clone();
                self.spawn("sacn-input", move || {
                    e131::run(&mut receiver, shared.as_ref(), &shared.stop);
                });
            }
            Err(e) => self.lasting(format!("sACN: cannot listen: {e}")),
        }
    }

    fn spawn(&mut self, name: &str, body: impl FnOnce() + Send + 'static) {
        match std::thread::Builder::new().name(name.into()).spawn(body) {
            Ok(handle) => self.threads.push(handle),
            Err(e) => self.lasting(format!("Cannot start {name}: {e}")),
        }
    }

    /// Replaces the fixtures (after the device list changed) without reopening the inputs.
    pub fn set_fixtures(&self, fixtures: Vec<Compiled>) {
        self.shared.lock().set_fixtures(fixtures);
        self.shared.wake.notify_one();
    }

    #[cfg(test)]
    fn sink(&self) -> &dyn Sink {
        self.shared.as_ref()
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        // The inputs notice within their poll interval (input::POLL).
        self.shared.shut_down();
        for t in self.threads.drain(..) {
            // A panicked thread has nothing left to clean up.
            let _ = t.join();
        }
    }
}

/// Colours of the fixtures that changed since they were last written.
fn take_frame(state: &mut State) -> Vec<(u64, u32, Vec<Rgb>)> {
    let pending = std::mem::take(&mut state.pending);
    let State {
        store,
        fixtures,
        written,
        ..
    } = state;
    fixtures
        .iter()
        .zip(written.iter_mut())
        // Only fixtures with news: sACN data must not show Art-Net fixtures before ArtSync.
        .filter(|(f, _)| pending.covers(f.protocol()))
        .filter_map(|(f, last)| {
            let colors = f.map(store);
            (last.as_ref() != Some(&colors)).then(|| {
                *last = Some(colors.clone());
                (f.target.device, f.target.start, colors)
            })
        })
        .collect()
}

/// Universes no fixture uses leave the list after this long without data.
const OTHER_UNIVERSE_TIMEOUT: Duration = Duration::from_secs(10);

fn status(state: &mut State, frames: u32, listening: &[String]) -> Status {
    let now = Instant::now();
    state
        .others
        .retain(|_, at| now.saturating_duration_since(*at) < OTHER_UNIVERSE_TIMEOUT);
    let mut universes: Vec<UniverseStatus> = state
        .store
        .universes()
        .into_iter()
        .map(|(id, at)| UniverseStatus {
            id,
            age: now.saturating_duration_since(at),
            head: Some(state.store.head(id)),
        })
        .chain(state.others.iter().map(|(id, at)| UniverseStatus {
            id: *id,
            age: now.saturating_duration_since(*at),
            head: None,
        }))
        .collect();
    universes.sort_by_key(|u| u.id);
    Status {
        listening: listening.to_vec(),
        errors: state.problems.current(now),
        packets_per_second: std::mem::take(&mut state.packets),
        frames_per_second: frames,
        universes,
    }
}

fn write(output: &mut dyn Output, writes: &[(u64, u32, Vec<Rgb>)]) {
    let mut devices = Vec::new();
    for (device, start, colors) in writes {
        output.set_leds(*device, *start, colors);
        if !devices.contains(device) {
            devices.push(*device);
        }
    }
    for device in devices {
        output.flush(device);
    }
}

fn output_loop(
    shared: &Shared,
    mut output: Box<dyn Output>,
    frame: Duration,
    listening: &[String],
) {
    let mut last_frame: Option<Instant> = None;
    let mut next_status = Instant::now();
    let mut frames = 0u32;
    let mut state = shared.lock();
    while !shared.stopped() {
        let now = Instant::now();
        if now >= next_status {
            let report = status(&mut state, frames, listening);
            drop(state);
            output.status(&report);
            frames = 0;
            next_status = now + STATUS_EVERY;
            state = shared.lock();
            continue;
        }
        let ready = last_frame.map_or(now, |t| t + frame);
        if state.pending.any() && now >= ready {
            let writes = take_frame(&mut state);
            drop(state);
            if !writes.is_empty() {
                write(output.as_mut(), &writes);
                frames = frames.saturating_add(1);
            }
            last_frame = Some(now);
            state = shared.lock();
            continue;
        }
        let wake = if state.pending.any() {
            ready.min(next_status)
        } else {
            next_status
        };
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
    use crate::fixture::{Fixture, Target};
    use std::sync::mpsc;

    #[derive(Debug, PartialEq)]
    enum Call {
        Set(u64, u32, Vec<Rgb>),
        Flush(u64),
        Status(Status),
    }

    struct Recorder(mpsc::Sender<Call>);

    impl Output for Recorder {
        fn set_leds(&mut self, device: u64, start: u32, colors: &[Rgb]) {
            let _ = self.0.send(Call::Set(device, start, colors.to_vec()));
        }
        fn flush(&mut self, device: u64) {
            let _ = self.0.send(Call::Flush(device));
        }
        fn status(&mut self, status: &Status) {
            let _ = self.0.send(Call::Status(status.clone()));
        }
    }

    const ART0: UniverseId = UniverseId {
        protocol: Protocol::Artnet,
        universe: 0,
    };

    fn fixture(name: &str, device: u64, start: u32, dmx_start: u32) -> Compiled {
        let f = Fixture {
            name: name.into(),
            dmx_start,
            ..Fixture::default()
        };
        Compiled::new(
            &f,
            Target {
                device,
                start,
                leds: 1,
            },
        )
    }

    fn start(wait_for_sync: bool, fixtures: Vec<Compiled>) -> (Engine, mpsc::Receiver<Call>) {
        let (tx, rx) = mpsc::channel();
        let config = Config {
            // Port 0: the inputs are fed through the sink; only the sync flag matters.
            artnet: wait_for_sync.then_some(ArtnetConfig {
                port: 0,
                wait_for_sync,
            }),
            sacn: None,
            max_fps: MAX_FPS,
        };
        let own = OwnPort::default();
        (
            Engine::start(&config, fixtures, Box::new(Recorder(tx)), own),
            rx,
        )
    }

    /// The next LED writes and flushes, skipping status reports.
    fn next_writes(rx: &mpsc::Receiver<Call>) -> Vec<Call> {
        let mut out = Vec::new();
        loop {
            match rx.recv_timeout(Duration::from_secs(3)).expect("no output") {
                Call::Status(_) => {}
                c @ Call::Set(..) => out.push(c),
                c @ Call::Flush(_) => {
                    out.push(c);
                    // Flushes end a frame; collect the rest of this one.
                    while let Ok(c) = rx.recv_timeout(Duration::from_millis(50)) {
                        if !matches!(c, Call::Status(_)) {
                            out.push(c);
                        }
                    }
                    return out;
                }
            }
        }
    }

    fn rgb(r: u8, g: u8, b: u8) -> Rgb {
        Rgb { r, g, b }
    }

    #[test]
    fn frames_reach_the_output_once_per_device_and_only_when_changed() {
        let (engine, rx) = start(
            false,
            vec![
                fixture("a", 7, 0, 1),
                fixture("b", 7, 1, 4),
                fixture("c", 8, 0, 1),
            ],
        );
        // Fixtures are written once at start (black), then on data.
        assert_eq!(next_writes(&rx).len(), 5, "three sets, two flushes");

        engine.sink().dmx(ART0, &[1, 2, 3, 4, 5, 6]);
        let calls = next_writes(&rx);
        assert_eq!(
            calls,
            [
                Call::Set(7, 0, vec![rgb(1, 2, 3)]),
                Call::Set(7, 1, vec![rgb(4, 5, 6)]),
                Call::Set(8, 0, vec![rgb(1, 2, 3)]),
                Call::Flush(7),
                Call::Flush(8),
            ]
        );

        // Only "b" changes.
        engine.sink().dmx(ART0, &[1, 2, 3, 9, 9, 9]);
        assert_eq!(
            next_writes(&rx),
            [Call::Set(7, 1, vec![rgb(9, 9, 9)]), Call::Flush(7)]
        );
        drop(engine);
    }

    #[test]
    fn sync_mode_waits_for_art_sync() {
        let (engine, rx) = start(true, vec![fixture("a", 1, 0, 1)]);
        next_writes(&rx); // initial black
        engine.sink().dmx(ART0, &[5, 5, 5]);
        assert!(
            rx.recv_timeout(Duration::from_millis(300))
                .map_or(true, |c| matches!(c, Call::Status(_))),
            "no write before ArtSync"
        );
        engine.sink().sync();
        assert_eq!(
            next_writes(&rx),
            [Call::Set(1, 0, vec![rgb(5, 5, 5)]), Call::Flush(1)]
        );
    }

    /// sACN data must not show Art-Net fixtures before ArtSync, and Art-Net data that comes
    /// after ArtSync waits for the next one.
    #[test]
    fn sync_mode_is_not_triggered_by_sacn_or_late_frames() {
        let sacn = UniverseId {
            protocol: Protocol::Sacn,
            universe: 1,
        };
        let s = Compiled::new(
            &Fixture {
                name: "s".into(),
                protocol: Protocol::Sacn,
                universes: vec![1],
                ..Fixture::default()
            },
            Target {
                device: 2,
                start: 0,
                leds: 1,
            },
        );
        let (engine, rx) = start(true, vec![fixture("a", 1, 0, 1), s]);
        next_writes(&rx); // initial black
        engine.sink().dmx(ART0, &[5, 5, 5]);
        engine.sink().dmx(sacn, &[7, 7, 7]);
        assert_eq!(
            next_writes(&rx),
            [Call::Set(2, 0, vec![rgb(7, 7, 7)]), Call::Flush(2)],
            "only the sACN fixture"
        );
        engine.sink().sync();
        engine.sink().dmx(ART0, &[6, 6, 6]); // after ArtSync: next frame
        assert_eq!(
            next_writes(&rx),
            [Call::Set(1, 0, vec![rgb(5, 5, 5)]), Call::Flush(1)]
        );
        engine.sink().sync();
        assert_eq!(
            next_writes(&rx),
            [Call::Set(1, 0, vec![rgb(6, 6, 6)]), Call::Flush(1)]
        );
    }

    /// A flood of universes no fixture uses keeps no data and lists at most a few.
    #[test]
    fn unused_universes_are_listed_but_not_kept() {
        let (engine, rx) = start(false, vec![fixture("a", 1, 0, 1)]);
        for universe in 100..1100 {
            engine.sink().dmx(
                UniverseId {
                    protocol: Protocol::Artnet,
                    universe,
                },
                &[1; 512],
            );
        }
        engine.sink().dmx(ART0, &[4, 4, 4]);
        // A report from before the last packet may come first.
        let status = loop {
            if let Call::Status(s) = rx.recv_timeout(Duration::from_secs(3)).unwrap()
                && s.universes.first().is_some_and(|u| u.id == ART0)
            {
                break s;
            }
        };
        assert_eq!(status.universes.len(), 1 + MAX_OTHER_UNIVERSES);
        assert_eq!(status.universes[0].head, Some([4, 4, 4]));
        assert!(status.universes[1..].iter().all(|u| u.head.is_none()));
        assert_eq!(engine.shared.lock().store.universes().len(), 1);
    }

    /// Stopping runs on OpenRGB's GUI thread: it must not hang it noticeably.
    /// Regression: at startup the fixtures' devices may not exist yet, so their universes were
    /// first seen as unused, and stayed listed twice once the fixtures arrived.
    #[test]
    fn a_universe_that_becomes_used_is_listed_once() {
        let (engine, rx) = start(false, Vec::new());
        engine.sink().dmx(ART0, &[1, 1, 1]);
        engine.set_fixtures(vec![fixture("a", 1, 0, 1)]);
        engine.sink().dmx(ART0, &[2, 2, 2]);
        let status = loop {
            if let Call::Status(s) = rx.recv_timeout(Duration::from_secs(3)).unwrap()
                && s.universes.iter().any(|u| u.head.is_some())
            {
                break s;
            }
        };
        assert_eq!(status.universes.len(), 1, "{:?}", status.universes);
        assert_eq!(status.universes[0].head, Some([2, 2, 2]));
    }

    #[test]
    fn stopping_takes_about_one_poll_interval_at_most() {
        let (engine, rx) = start(true, Vec::new()); // with an Art-Net input
        let _ = rx.recv_timeout(Duration::from_secs(3));
        let started = Instant::now();
        drop(engine);
        let took = started.elapsed();
        assert!(took < crate::input::POLL * 3, "stopping took {took:?}");
    }

    #[test]
    fn status_counts_packets_and_lists_universes() {
        let (engine, rx) = start(false, vec![fixture("a", 1, 0, 1)]);
        engine.sink().dmx(ART0, &[1, 2, 3]);
        engine.sink().dmx(ART0, &[1, 2, 4]);
        engine.sink().error("boom".into());
        engine.sink().error("boom".into());
        // The first report comes at once and may fall between the two packets: add them up.
        let mut packets = 0;
        let status = loop {
            if let Call::Status(s) = rx.recv_timeout(Duration::from_secs(3)).unwrap() {
                packets += s.packets_per_second;
                if packets >= 2 {
                    break s;
                }
            }
        };
        assert_eq!(packets, 2);
        assert_eq!(status.errors, ["boom"]);
        assert_eq!(status.universes[0].id, ART0);
        assert_eq!(status.universes[0].head, Some([1, 2, 4]));
    }

    #[test]
    fn new_fixtures_are_written_without_new_data() {
        let (engine, rx) = start(false, vec![fixture("old", 9, 0, 1)]);
        engine.sink().dmx(ART0, &[3, 2, 1]);
        engine.set_fixtures(vec![fixture("a", 4, 2, 1)]);
        let calls = next_writes(&rx);
        assert_eq!(calls.last(), Some(&Call::Flush(4)));
        assert!(
            calls.contains(&Call::Set(4, 2, vec![rgb(3, 2, 1)])),
            "{calls:?}"
        );
    }

    #[test]
    fn art_net_reaches_the_sink_over_udp() {
        let socket = artnet::bind(0).unwrap();
        let port = socket.local_addr().unwrap().port();
        let (engine, rx) = start(false, vec![fixture("a", 1, 0, 1)]);
        next_writes(&rx);
        let own = OwnPort::default();
        // Frames from the plugin's own sender port are not input.
        #[cfg(feature = "output")]
        {
            let own_sender = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
            own.set(own_sender.local_addr().unwrap().port());
            own_sender
                .send_to(
                    &artnet::tests::art_dmx(0, &[1, 1, 1, 0]),
                    ("127.0.0.1", port),
                )
                .unwrap();
        }
        let shared = engine.shared.clone();
        let input = std::thread::spawn(move || {
            artnet::run(&socket, shared.as_ref(), &shared.stop, &own);
        });
        let sender = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        sender
            .send_to(
                &artnet::tests::art_dmx(0, &[7, 8, 9, 0]),
                ("127.0.0.1", port),
            )
            .unwrap();
        // Only the other sender's frame counts: the first write is 7, 8, 9, never 1, 1, 1.
        assert_eq!(
            next_writes(&rx),
            [Call::Set(1, 0, vec![rgb(7, 8, 9)]), Call::Flush(1)]
        );
        drop(engine);
        input.join().unwrap();
    }
}
