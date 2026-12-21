//! Fixtures: which DMX channels drive which LEDs of an OpenRGB device or zone.

use crate::dmx::{DmxStore, Protocol, UNIVERSE_SIZE};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// A colour sent to an LED.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Rgb {
    /// Red
    pub r: u8,
    /// Green
    pub g: u8,
    /// Blue
    pub b: u8,
}

/// The order of a pixel's three channels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
#[allow(missing_docs)] // the variant names are the documentation
pub enum ColorOrder {
    #[default]
    Rgb,
    Rbg,
    Grb,
    Gbr,
    Brg,
    Bgr,
}

impl ColorOrder {
    /// All orders, in the order the tab lists them.
    pub const ALL: [Self; 6] = [
        Self::Rgb,
        Self::Rbg,
        Self::Grb,
        Self::Gbr,
        Self::Brg,
        Self::Bgr,
    ];

    /// Name for the tab.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Rgb => "RGB",
            Self::Rbg => "RBG",
            Self::Grb => "GRB",
            Self::Gbr => "GBR",
            Self::Brg => "BRG",
            Self::Bgr => "BGR",
        }
    }

    /// Which of the three channel values is red, green and blue. (artnet-to-openrgb swaps GBR
    /// and BRG; these follow the names: GBR sends green, blue, red.)
    const fn positions(self) -> [usize; 3] {
        match self {
            Self::Rgb => [0, 1, 2],
            Self::Rbg => [0, 2, 1],
            Self::Grb => [1, 0, 2],
            Self::Gbr => [2, 0, 1],
            Self::Brg => [1, 2, 0],
            Self::Bgr => [2, 1, 0],
        }
    }

    /// The colour three channel values in this order describe.
    #[must_use]
    pub const fn apply(self, values: [u8; 3]) -> Rgb {
        let [r, g, b] = self.positions();
        Rgb {
            r: values[r],
            g: values[g],
            b: values[b],
        }
    }
}

/// How LEDs get their channels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mapping {
    /// LED `i` uses channels `start + 3i`, `+1` and `+2`.
    #[default]
    Linear,
    /// Channels listed per LED in [`Fixture::pixels`]; LEDs without an entry stay black.
    Custom,
}

impl Mapping {
    /// Both, in the order the tab lists them.
    pub const ALL: [Self; 2] = [Self::Linear, Self::Custom];

    /// Name for the tab.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Linear => "Linear",
            Self::Custom => "Custom (per LED)",
        }
    }
}

/// One LED of a custom mapping.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pixel {
    /// LED index within the fixture (0 = the zone's or device's first LED).
    pub led: u32,
    /// Three 1-based channels counted across the fixture's universes, in the fixture's colour
    /// order.
    pub channels: [u32; 3],
}

/// A fixture as the user set it up.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Fixture {
    /// Name; identifies the fixture in the tab.
    pub name: String,
    /// The device's identity across restarts (`Controller::stable_key`).
    pub device: String,
    /// The device's name, shown while the device is missing.
    pub device_name: String,
    /// Zone index within the device; `None` drives every LED of the device.
    pub zone: Option<u32>,
    /// Protocol the channels come from.
    pub protocol: Protocol,
    /// Universes, in order: channel 513 is channel 1 of the second.
    pub universes: Vec<u16>,
    /// First channel of a linear mapping (1-based).
    pub dmx_start: u32,
    /// Order of each pixel's channels.
    pub color_order: ColorOrder,
    /// Linear or custom.
    pub mapping: Mapping,
    /// Per-LED channels of a custom mapping.
    pub pixels: Vec<Pixel>,
    /// Drive the LEDs; off leaves them alone.
    pub enabled: bool,
}

impl Default for Fixture {
    fn default() -> Self {
        Self {
            name: String::new(),
            device: String::new(),
            device_name: String::new(),
            zone: None,
            protocol: Protocol::default(),
            universes: vec![Protocol::default().default_universe()],
            dmx_start: 1,
            color_order: ColorOrder::default(),
            mapping: Mapping::default(),
            pixels: Vec::new(),
            enabled: true,
        }
    }
}

impl Fixture {
    /// The linear patch for `leds` LEDs from [`Fixture::dmx_start`], as custom pixels: the
    /// starting point for editing a custom mapping.
    #[must_use]
    pub fn linear_pixels(&self, leds: u32) -> Vec<Pixel> {
        (0..leds)
            .map(|led| {
                let base = self.dmx_start.saturating_add(led.saturating_mul(3));
                Pixel {
                    led,
                    channels: [base, base.saturating_add(1), base.saturating_add(2)],
                }
            })
            .collect()
    }
}

/// The LEDs a fixture drives, as found in OpenRGB.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Target {
    /// Opaque device handle for the output.
    pub device: u64,
    /// Index of the first LED within the device.
    pub start: u32,
    /// Number of LEDs.
    pub leds: u32,
}

/// A fixture resolved against its device, ready to map frames.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Compiled {
    /// The fixture's name.
    pub name: String,
    /// Where the colours go.
    pub target: Target,
    protocol: Protocol,
    universes: Vec<u16>,
    order: ColorOrder,
    /// Channels per LED; `None` for unmapped LEDs.
    channels: Vec<Option<[u32; 3]>>,
}

impl Compiled {
    /// Resolves `fixture` for `target`. A custom mapping without pixels falls back to the
    /// linear one, so a fresh fixture lights up before its patch is edited.
    #[must_use]
    pub fn new(fixture: &Fixture, target: Target) -> Self {
        let leds = usize::try_from(target.leds).unwrap_or(0);
        let channels = if fixture.mapping == Mapping::Custom && !fixture.pixels.is_empty() {
            let mut channels = vec![None; leds];
            for p in &fixture.pixels {
                if let Some(slot) = usize::try_from(p.led)
                    .ok()
                    .and_then(|i| channels.get_mut(i))
                {
                    *slot = Some(p.channels);
                }
            }
            channels
        } else {
            fixture
                .linear_pixels(target.leds)
                .into_iter()
                .map(|p| Some(p.channels))
                .collect()
        };
        Self {
            name: fixture.name.clone(),
            target,
            protocol: fixture.protocol,
            universes: fixture.universes.clone(),
            order: fixture.color_order,
            channels,
        }
    }

    /// The colours the current frames give, one per LED.
    #[must_use]
    pub fn map(&self, store: &DmxStore) -> Vec<Rgb> {
        self.channels
            .iter()
            .map(|c| match c {
                Some(ch) => self
                    .order
                    .apply(ch.map(|ch| store.channel(self.protocol, &self.universes, ch))),
                None => Rgb::default(),
            })
            .collect()
    }

    /// Highest channel used (0 for none).
    #[must_use]
    pub fn last_channel(&self) -> u32 {
        self.channels
            .iter()
            .flatten()
            .flat_map(|c| c.iter().copied())
            .max()
            .unwrap_or(0)
    }

    /// Universes the channels need: `ceil(last_channel / 512)`, at least 1.
    #[must_use]
    pub fn universes_needed(&self) -> usize {
        let size = u32::try_from(UNIVERSE_SIZE).unwrap_or(u32::MAX);
        usize::try_from(self.last_channel().div_ceil(size))
            .unwrap_or(usize::MAX)
            .max(1)
    }
}

/// Problems with a set of compiled fixtures that leave LEDs dark or fighting, as sentences
/// for the tab.
#[must_use]
pub fn warnings(fixtures: &[Compiled]) -> Vec<String> {
    let mut out = Vec::new();
    let mut owners: HashMap<(Protocol, u16, usize), &str> = HashMap::new();
    let mut reported = std::collections::HashSet::new();
    for f in fixtures {
        if f.universes_needed() > f.universes.len() {
            out.push(format!(
                "\"{}\" uses channels up to {} and needs {} universes, but lists {}; LEDs past \
                 the last universe stay dark.",
                f.name,
                f.last_channel(),
                f.universes_needed(),
                f.universes.len()
            ));
        }
        for ch in f.channels.iter().flatten().flat_map(|c| c.iter().copied()) {
            let Some(index) = ch.checked_sub(1).and_then(|i| usize::try_from(i).ok()) else {
                continue;
            };
            let Some(&universe) = f.universes.get(index / UNIVERSE_SIZE) else {
                continue;
            };
            let key = (f.protocol, universe, index % UNIVERSE_SIZE);
            match owners.get(&key) {
                Some(other) if *other != f.name && reported.insert((*other, f.name.as_str())) => {
                    out.push(format!(
                        "\"{other}\" and \"{}\" share {} universe {universe} channel {}.",
                        f.name,
                        f.protocol.label(),
                        index % UNIVERSE_SIZE + 1
                    ));
                }
                Some(_) => {}
                None => {
                    owners.insert(key, &f.name);
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dmx::UniverseId;
    use std::time::Instant;

    fn target(leds: u32) -> Target {
        Target {
            device: 1,
            start: 4,
            leds,
        }
    }

    fn store(protocol: Protocol, universe: u16, data: &[u8]) -> DmxStore {
        let mut s = DmxStore::default();
        s.set(UniverseId { protocol, universe }, data, Instant::now());
        s
    }

    #[test]
    fn color_orders_pick_the_right_channels() {
        let v = [1, 2, 3];
        let got: Vec<_> = ColorOrder::ALL.iter().map(|o| o.apply(v)).collect();
        let want = [
            (1, 2, 3), // RGB
            (1, 3, 2), // RBG: channels are R, B, G
            (2, 1, 3), // GRB: G, R, B
            (3, 1, 2), // GBR: G, B, R
            (2, 3, 1), // BRG: B, R, G
            (3, 2, 1), // BGR
        ];
        for (o, (g, (r, gg, b))) in ColorOrder::ALL.iter().zip(got.iter().zip(want)) {
            assert_eq!(*g, Rgb { r, g: gg, b }, "{}", o.label());
        }
        assert_eq!(serde_json::to_string(&ColorOrder::Grb).unwrap(), r#""GRB""#);
    }

    #[test]
    fn linear_mapping_starts_at_dmx_start() {
        let f = Fixture {
            dmx_start: 4,
            color_order: ColorOrder::Grb,
            ..Fixture::default()
        };
        let c = Compiled::new(&f, target(2));
        let colors = c.map(&store(
            Protocol::Artnet,
            0,
            &[0, 0, 0, 10, 20, 30, 40, 50, 60],
        ));
        assert_eq!(
            colors,
            [
                Rgb {
                    r: 20,
                    g: 10,
                    b: 30
                },
                Rgb {
                    r: 50,
                    g: 40,
                    b: 60
                }
            ]
        );
        assert_eq!(c.last_channel(), 9);
        assert_eq!(c.universes_needed(), 1);
    }

    #[test]
    fn custom_mapping_places_listed_leds_and_ignores_the_rest() {
        let f = Fixture {
            protocol: Protocol::Sacn,
            universes: vec![1],
            mapping: Mapping::Custom,
            pixels: vec![
                Pixel {
                    led: 2,
                    channels: [1, 2, 3],
                },
                Pixel {
                    led: 9, // past the target: ignored
                    channels: [1, 2, 3],
                },
            ],
            ..Fixture::default()
        };
        let c = Compiled::new(&f, target(3));
        let colors = c.map(&store(Protocol::Sacn, 1, &[7, 8, 9]));
        assert_eq!(colors[0], Rgb::default());
        assert_eq!(colors[2], Rgb { r: 7, g: 8, b: 9 });
        assert_eq!(colors.len(), 3);
    }

    #[test]
    fn custom_without_pixels_falls_back_to_linear() {
        let f = Fixture {
            mapping: Mapping::Custom,
            ..Fixture::default()
        };
        let c = Compiled::new(&f, target(1));
        assert_eq!(
            c.map(&store(Protocol::Artnet, 0, &[1, 2, 3])),
            [Rgb { r: 1, g: 2, b: 3 }]
        );
    }

    #[test]
    fn linear_pixels_feed_the_custom_editor() {
        let f = Fixture {
            dmx_start: 10,
            ..Fixture::default()
        };
        let p = f.linear_pixels(2);
        assert_eq!(
            p[1],
            Pixel {
                led: 1,
                channels: [13, 14, 15]
            }
        );
        let json = serde_json::to_string(&p[0]).unwrap();
        assert_eq!(json, r#"{"led":0,"channels":[10,11,12]}"#);
    }

    #[test]
    fn warnings_name_missing_universes_and_shared_channels() {
        let big = Fixture {
            name: "Strip".into(),
            ..Fixture::default()
        };
        let other = Fixture {
            name: "Keys".into(),
            dmx_start: 4,
            ..Fixture::default()
        };
        let sacn = Fixture {
            name: "Elsewhere".into(),
            protocol: Protocol::Sacn,
            universes: vec![1],
            ..Fixture::default()
        };
        let fixtures = [
            Compiled::new(&big, target(200)), // 600 channels in one universe
            Compiled::new(&other, target(1)),
            Compiled::new(&sacn, target(1)),
        ];
        let w = warnings(&fixtures);
        assert_eq!(w.len(), 2, "{w:?}");
        assert!(w[0].contains("\"Strip\" uses channels up to 600 and needs 2 universes"));
        assert!(w[1].contains("\"Strip\" and \"Keys\" share Art-Net universe 0 channel 4"));
        assert_eq!(warnings(&fixtures[2..]), Vec::<String>::new());
    }

    #[test]
    fn fixtures_read_old_and_partial_json() {
        let f: Fixture = serde_json::from_str(r#"{"name":"A","color_order":"BGR"}"#).unwrap();
        assert_eq!(f.color_order, ColorOrder::Bgr);
        assert_eq!(f.universes, [0]);
        assert_eq!(f.dmx_start, 1);
        assert!(f.enabled);
    }
}
