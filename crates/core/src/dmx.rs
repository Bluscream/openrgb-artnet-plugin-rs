//! The latest DMX frame of every universe that has sent one.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::time::Instant;

/// Channels in one DMX universe.
pub const UNIVERSE_SIZE: usize = 512;

/// Where DMX data comes from. Art-Net and sACN universes are separate even when their numbers
/// match.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Default, Serialize, Deserialize,
)]
#[serde(rename_all = "lowercase")]
pub enum Protocol {
    /// Art-Net `ArtDmx`; universes are 15-bit port addresses (0-32767).
    #[default]
    Artnet,
    /// sACN (ANSI E1.31); universes 1-63999.
    Sacn,
}

impl Protocol {
    /// Both, in the order the tab lists them.
    pub const ALL: [Self; 2] = [Self::Artnet, Self::Sacn];

    /// Name for the tab and the log.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Artnet => "Art-Net",
            Self::Sacn => "sACN",
        }
    }

    /// Lowest valid universe.
    #[must_use]
    pub const fn min_universe(self) -> u16 {
        match self {
            Self::Artnet => 0,
            Self::Sacn => 1,
        }
    }

    /// Highest valid universe.
    #[must_use]
    pub const fn max_universe(self) -> u16 {
        match self {
            Self::Artnet => 32_767,
            Self::Sacn => 63_999,
        }
    }

    /// The universe a new fixture starts with.
    #[must_use]
    pub const fn default_universe(self) -> u16 {
        self.min_universe()
    }
}

/// A universe of one protocol.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct UniverseId {
    /// Protocol
    pub protocol: Protocol,
    /// Universe number
    pub universe: u16,
}

#[derive(Debug, Clone)]
struct Frame {
    data: [u8; UNIVERSE_SIZE],
    at: Instant,
}

/// The latest frame per universe.
#[derive(Debug, Default)]
pub struct DmxStore {
    frames: HashMap<UniverseId, Frame>,
}

impl DmxStore {
    /// Stores a frame. Channels past the end of a short frame read as 0, as sACN specifies and
    /// as Art-Net senders expect when they shorten frames.
    pub fn set(&mut self, id: UniverseId, data: &[u8], at: Instant) {
        let len = data.len().min(UNIVERSE_SIZE);
        let mut frame = [0; UNIVERSE_SIZE];
        frame[..len].copy_from_slice(&data[..len]);
        self.frames.insert(id, Frame { data: frame, at });
    }

    /// Value of a 1-based channel counted across `universes`: channel 513 is channel 1 of the
    /// second universe. 0 for channel 0, channels past the listed universes and universes
    /// nothing was received on.
    #[must_use]
    pub fn channel(&self, protocol: Protocol, universes: &[u16], channel: u32) -> u8 {
        let Some(index) = channel.checked_sub(1) else {
            return 0;
        };
        let size = u32::try_from(UNIVERSE_SIZE).unwrap_or(u32::MAX);
        let Some(&universe) = usize::try_from(index / size)
            .ok()
            .and_then(|i| universes.get(i))
        else {
            return 0;
        };
        let offset = usize::try_from(index % size).unwrap_or(0);
        self.frames
            .get(&UniverseId { protocol, universe })
            .map_or(0, |f| f.data[offset])
    }

    /// Keeps only the universes `keep` accepts.
    pub fn retain(&mut self, mut keep: impl FnMut(&UniverseId) -> bool) {
        self.frames.retain(|id, _| keep(id));
    }

    /// Takes over every frame of `other` (newer data replaces older), leaving it empty.
    pub fn absorb(&mut self, other: &mut Self) {
        self.frames.extend(other.frames.drain());
    }

    /// Whether nothing was received.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.frames.is_empty()
    }

    /// Every universe that has sent data, with the time of its latest frame, sorted.
    #[must_use]
    pub fn universes(&self) -> Vec<(UniverseId, Instant)> {
        let mut out: Vec<_> = self.frames.iter().map(|(id, f)| (*id, f.at)).collect();
        out.sort_by_key(|(id, _)| *id);
        out
    }

    /// The first `N` channels of a universe (zeros before the first frame).
    #[must_use]
    pub fn head<const N: usize>(&self, id: UniverseId) -> [u8; N] {
        let mut out = [0; N];
        if let Some(f) = self.frames.get(&id) {
            let n = N.min(UNIVERSE_SIZE);
            out[..n].copy_from_slice(&f.data[..n]);
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ART0: UniverseId = UniverseId {
        protocol: Protocol::Artnet,
        universe: 0,
    };
    const ART1: UniverseId = UniverseId {
        protocol: Protocol::Artnet,
        universe: 1,
    };

    #[test]
    fn channels_span_universes_in_listed_order() {
        let mut s = DmxStore::default();
        let now = Instant::now();
        s.set(ART0, &[10, 20, 30], now);
        let mut second = vec![0; UNIVERSE_SIZE];
        second[0] = 7;
        second[511] = 9;
        s.set(ART1, &second, now);

        assert_eq!(s.channel(Protocol::Artnet, &[0, 1], 1), 10);
        assert_eq!(s.channel(Protocol::Artnet, &[0, 1], 3), 30);
        assert_eq!(
            s.channel(Protocol::Artnet, &[0, 1], 4),
            0,
            "short frame pads with 0"
        );
        assert_eq!(s.channel(Protocol::Artnet, &[0, 1], 513), 7);
        assert_eq!(s.channel(Protocol::Artnet, &[0, 1], 1024), 9);
        assert_eq!(
            s.channel(Protocol::Artnet, &[1, 0], 1),
            7,
            "list order counts"
        );
        assert_eq!(
            s.channel(Protocol::Artnet, &[0, 1], 1025),
            0,
            "past the list"
        );
        assert_eq!(s.channel(Protocol::Artnet, &[0, 1], 0), 0);
        assert_eq!(
            s.channel(Protocol::Sacn, &[0], 1),
            0,
            "protocols are separate"
        );
        assert_eq!(s.channel(Protocol::Artnet, &[5], 1), 0, "nothing received");
    }

    #[test]
    fn a_shorter_frame_clears_the_rest() {
        let mut s = DmxStore::default();
        let now = Instant::now();
        s.set(ART0, &[1, 2, 3, 4], now);
        s.set(ART0, &[5], now);
        assert_eq!(s.head::<4>(ART0), [5, 0, 0, 0]);
        s.set(ART0, &[1; 600], now);
        assert_eq!(
            s.channel(Protocol::Artnet, &[0], 512),
            1,
            "long frames are cut"
        );
    }

    #[test]
    fn retain_and_absorb() {
        let now = Instant::now();
        let mut main = DmxStore::default();
        main.set(ART0, &[1], now);
        main.set(ART1, &[1], now);
        main.retain(|id| *id == ART0);
        assert_eq!(main.universes().len(), 1);

        let mut staged = DmxStore::default();
        staged.set(ART0, &[9], now);
        main.absorb(&mut staged);
        assert!(staged.is_empty());
        assert_eq!(main.head::<1>(ART0), [9]);
    }

    #[test]
    fn universes_are_listed_sorted() {
        let mut s = DmxStore::default();
        let now = Instant::now();
        let sacn = UniverseId {
            protocol: Protocol::Sacn,
            universe: 1,
        };
        s.set(sacn, &[1], now);
        s.set(ART1, &[1], now);
        s.set(ART0, &[1], now);
        let ids: Vec<_> = s.universes().into_iter().map(|(id, _)| id).collect();
        assert_eq!(ids, [ART0, ART1, sacn]);
        assert_eq!(s.head::<2>(sacn), [1, 0]);
    }

    #[test]
    fn protocol_ranges() {
        assert_eq!(Protocol::Artnet.default_universe(), 0);
        assert_eq!(Protocol::Sacn.default_universe(), 1);
        assert_eq!(Protocol::Sacn.max_universe(), 63_999);
        assert_eq!(serde_json::to_string(&Protocol::Sacn).unwrap(), r#""sacn""#);
    }
}
