//! Persisted settings, stored in `OpenRGB.json` under `ArtnetPlugin`.

#[cfg(feature = "dmx-out")]
use artnet_core::OutputDevice;
use artnet_core::engine::MAX_FPS;
use artnet_core::fixture::min_channels_per_led;
use artnet_core::{ArtnetConfig, Config, Fixture, Protocol, SacnConfig, artnet};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeSet;
use std::net::Ipv4Addr;

const DEFAULT_FPS: u32 = 30;
/// Most LEDs an output device can have: 32 universes of RGB pixels.
#[cfg(feature = "dmx-out")]
pub const MAX_OUTPUT_LEDS: u32 = 170 * 32;

/// Output devices as stored. Without "DMX out" they are kept as read and saved back
/// untouched, so a build without the feature does not lose them.
#[cfg(feature = "dmx-out")]
pub type StoredOutput = OutputDevice;
#[cfg(not(feature = "dmx-out"))]
pub type StoredOutput = Value;
/// Highest channel a layout may start at or use: the last channel of 64 universes.
const MAX_CHANNEL: u32 = 512 * 64;
/// Most channels one LED can take: a whole universe.
const MAX_PER_LED: u32 = 512;
/// Most universes one fixture may list.
const MAX_UNIVERSES: usize = 64;
/// Most entries of a custom patch.
const MAX_PIXELS: usize = 16_384;

// Each bool is an independent checkbox of the tab, stored as a JSON boolean; enums would only
// rename them and change the stored format.
#[allow(clippy::struct_excessive_bools)]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Drive the fixtures' LEDs at all; off leaves every device alone.
    pub active: bool,
    pub artnet: bool,
    pub artnet_port: u16,
    /// Show Art-Net frames only when `ArtSync` arrives.
    pub artnet_sync: bool,
    pub sacn: bool,
    /// IPv4 address of the interface to receive sACN multicast on; empty for the default one.
    pub sacn_interface: String,
    /// Highest number of LED updates per second.
    pub max_fps: u32,
    pub fixtures: Vec<Fixture>,
    /// Virtual devices whose colours go out as Art-Net.
    pub outputs: Vec<StoredOutput>,
    /// Tab layout: widths of the settings column and the tables, as last dragged.
    pub tab_columns: Vec<u32>,
    /// Tab layout: heights of the Fixtures and Live panes, as last dragged.
    pub tab_rows: Vec<u32>,
    /// "DMX out" page layout: widths of the editor and the device list.
    pub out_columns: Vec<u32>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            active: true,
            artnet: true,
            artnet_port: artnet::DEFAULT_PORT,
            artnet_sync: false,
            sacn: true,
            sacn_interface: String::new(),
            max_fps: DEFAULT_FPS,
            fixtures: Vec::new(),
            outputs: Vec::new(),
            tab_columns: Vec::new(),
            tab_rows: Vec::new(),
            out_columns: Vec::new(),
        }
    }
}

/// Parses a comma-separated universe list for `protocol`, keeping its order and dropping
/// repeats.
///
/// # Errors
/// A sentence for the tab naming the first entry that is not a valid universe.
pub fn parse_universes(text: &str, protocol: Protocol) -> Result<Vec<u16>, String> {
    let range = protocol.min_universe()..=protocol.max_universe();
    let mut out = Vec::new();
    for part in text.split(',').map(str::trim).filter(|p| !p.is_empty()) {
        match part.parse::<u16>() {
            Ok(u) if range.contains(&u) => {
                if !out.contains(&u) {
                    out.push(u);
                }
            }
            _ => {
                return Err(format!(
                    "\"{part}\" is not a {} universe ({}-{}).",
                    protocol.label(),
                    range.start(),
                    range.end()
                ));
            }
        }
    }
    if out.is_empty() {
        return Err("Enter at least one universe.".into());
    }
    Ok(out)
}

/// Removes leading and trailing whitespace without reallocating.
fn trim_in_place(s: &mut String) {
    let end = s.trim_end().len();
    s.truncate(end);
    let start = s.len() - s.trim_start().len();
    s.drain(..start);
}

/// Things identified by their name in the tab: fixtures and output devices.
pub trait Named {
    fn name(&self) -> &str;
    fn name_mut(&mut self) -> &mut String;
}

impl Named for Fixture {
    fn name(&self) -> &str {
        &self.name
    }
    fn name_mut(&mut self) -> &mut String {
        &mut self.name
    }
}

#[cfg(feature = "dmx-out")]
impl Named for OutputDevice {
    fn name(&self) -> &str {
        &self.name
    }
    fn name_mut(&mut self) -> &mut String {
        &mut self.name
    }
}

/// Adds `item`, or replaces the one with its name (or `replacing`'s, keeping the position on
/// a rename). Renaming onto another item's name replaces that item.
fn upsert<T: Named>(list: &mut Vec<T>, replacing: Option<&str>, item: T) {
    let position = |list: &[T], name: &str| list.iter().position(|x| x.name() == name);
    let at = replacing
        .and_then(|old| position(list, old))
        .or_else(|| position(list, item.name()));
    let name = item.name().to_owned();
    let keep = if let Some(i) = at {
        list[i] = item;
        i
    } else {
        list.push(item);
        list.len() - 1
    };
    let mut i = 0;
    list.retain(|x| {
        let kept = i == keep || x.name() != name;
        i += 1;
        kept
    });
}

fn remove<T: Named>(list: &mut Vec<T>, name: &str) -> bool {
    let before = list.len();
    list.retain(|x| x.name() != name);
    list.len() != before
}

/// Trims names and drops empty or repeated ones (the last of a repeated name wins).
fn unique_names<T: Named>(list: Vec<T>) -> Vec<T> {
    let mut seen = BTreeSet::new();
    let mut out: Vec<T> = list
        .into_iter()
        .rev()
        .filter_map(|mut x| {
            trim_in_place(x.name_mut());
            (!x.name().is_empty() && seen.insert(x.name().to_owned())).then_some(x)
        })
        .collect();
    out.reverse();
    out
}

/// The readable entries of a stored list; the others are named in `problems`.
fn items<T: serde::de::DeserializeOwned>(
    value: Option<&Value>,
    what: &str,
    problems: &mut Vec<String>,
) -> Vec<T> {
    let Some(value) = value else {
        return Vec::new();
    };
    let Some(list) = value.as_array() else {
        problems.push(format!("{what}: not a list"));
        return Vec::new();
    };
    list.iter()
        .enumerate()
        .filter_map(|(i, v)| {
            serde_json::from_value(v.clone())
                .map_err(|e| problems.push(format!("{what}[{i}]: {e}")))
                .ok()
        })
        .collect()
}

/// A channel layout within bounds: first channel 1-[`MAX_CHANNEL`], colour position
/// 1-[`MAX_PER_LED`]-2, dimmer position 1-[`MAX_PER_LED`] (0 for none), channels per LED up to
/// [`MAX_PER_LED`] and at least what the positions need.
fn layout(
    start: u32,
    per_led: u32,
    color_at: u32,
    dimmer_at: Option<u32>,
) -> (u32, u32, u32, Option<u32>) {
    let color_at = color_at.clamp(1, MAX_PER_LED - 2);
    let dimmer_at = dimmer_at.filter(|d| (1..=MAX_PER_LED).contains(d));
    let per_led = per_led
        .min(MAX_PER_LED)
        .max(min_channels_per_led(color_at, dimmer_at));
    (start.clamp(1, MAX_CHANNEL), per_led, color_at, dimmer_at)
}

/// Universes as the tab shows them: `0, 1`.
pub fn universes_text(universes: &[u16]) -> String {
    universes
        .iter()
        .map(u16::to_string)
        .collect::<Vec<_>>()
        .join(", ")
}

impl Settings {
    /// Clamps numbers, drops fixtures without a name (the last of a repeated name wins) and
    /// universes outside their protocol's range.
    #[must_use]
    pub fn normalized(mut self) -> Self {
        self.max_fps = self.max_fps.clamp(1, MAX_FPS);
        if self.artnet_port == 0 {
            self.artnet_port = artnet::DEFAULT_PORT;
        }
        trim_in_place(&mut self.sacn_interface);
        self.fixtures = unique_names(std::mem::take(&mut self.fixtures));
        for f in &mut self.fixtures {
            let range = f.protocol.min_universe()..=f.protocol.max_universe();
            let mut universes = Vec::new();
            for &u in &f.universes {
                if range.contains(&u) && !universes.contains(&u) {
                    universes.push(u);
                }
            }
            if universes.is_empty() {
                universes.push(f.protocol.default_universe());
            }
            universes.truncate(MAX_UNIVERSES);
            f.universes = universes;
            let (start, per_led, color, dimmer) =
                layout(f.dmx_start, f.channels_per_led, f.color_at, f.dimmer_at);
            (f.dmx_start, f.channels_per_led, f.color_at, f.dimmer_at) =
                (start, per_led, color, dimmer);
            f.pixels.truncate(MAX_PIXELS);
            f.pixels.retain(|p| {
                p.channels
                    .iter()
                    .chain(p.dimmer.iter())
                    .all(|c| (1..=MAX_CHANNEL).contains(c))
            });
        }
        #[cfg(feature = "dmx-out")]
        self.normalize_outputs();
        self
    }

    #[cfg(feature = "dmx-out")]
    fn normalize_outputs(&mut self) {
        self.outputs = unique_names(std::mem::take(&mut self.outputs));
        for o in &mut self.outputs {
            trim_in_place(&mut o.target);
            o.leds = o.leds.clamp(1, MAX_OUTPUT_LEDS);
            o.universe = o.universe.min(Protocol::Artnet.max_universe());
            let (start, per_led, color, dimmer) =
                layout(o.dmx_start, o.channels_per_led, o.color_at, o.dimmer_at);
            (o.dmx_start, o.channels_per_led, o.color_at, o.dimmer_at) =
                (start, per_led, color, dimmer);
        }
    }

    /// Reads stored settings field by field: a field (or one fixture or output device) that
    /// does not fit keeps its default and is named in the returned problems, instead of the
    /// whole settings falling back to the defaults.
    pub fn from_stored(value: &Value) -> (Self, Vec<String>) {
        let mut s = Self::default();
        let mut problems = Vec::new();
        let Some(map) = value.as_object() else {
            if !value.is_null() {
                problems.push("the settings are not a JSON object".to_owned());
            }
            return (s, problems);
        };
        macro_rules! field {
            ($($name:ident),*) => {$(
                if let Some(v) = map.get(stringify!($name)) {
                    match serde_json::from_value(v.clone()) {
                        Ok(x) => s.$name = x,
                        Err(e) => problems.push(format!("{}: {e}", stringify!($name))),
                    }
                }
            )*};
        }
        field!(
            active,
            artnet,
            artnet_port,
            artnet_sync,
            sacn,
            sacn_interface,
            max_fps,
            tab_columns,
            tab_rows,
            out_columns
        );
        s.fixtures = items(map.get("fixtures"), "fixtures", &mut problems);
        s.outputs = items(map.get("outputs"), "outputs", &mut problems);
        (s.normalized(), problems)
    }

    pub fn fixture(&self, name: &str) -> Option<&Fixture> {
        self.fixtures.iter().find(|f| f.name == name)
    }

    /// Adds `fixture`, or replaces the one with the same name (or `replacing`'s, on a rename).
    pub fn upsert_fixture(&mut self, replacing: Option<&str>, fixture: Fixture) {
        upsert(&mut self.fixtures, replacing, fixture);
    }

    /// Removes a fixture; false if there was none.
    pub fn remove_fixture(&mut self, name: &str) -> bool {
        remove(&mut self.fixtures, name)
    }

    pub fn set_fixture_enabled(&mut self, name: &str, enabled: bool) {
        if let Some(f) = self.fixtures.iter_mut().find(|f| f.name == name) {
            f.enabled = enabled;
        }
    }

    #[cfg(feature = "dmx-out")]
    pub fn output(&self, name: &str) -> Option<&OutputDevice> {
        self.outputs.iter().find(|o| o.name == name)
    }

    /// Adds an output device, or replaces the one with its name (or `replacing`'s).
    #[cfg(feature = "dmx-out")]
    pub fn upsert_output(&mut self, replacing: Option<&str>, output: OutputDevice) {
        upsert(&mut self.outputs, replacing, output);
    }

    /// Removes an output device; false if there was none.
    #[cfg(feature = "dmx-out")]
    pub fn remove_output(&mut self, name: &str) -> bool {
        remove(&mut self.outputs, name)
    }

    #[cfg(feature = "dmx-out")]
    pub fn set_output_enabled(&mut self, name: &str, enabled: bool) {
        if let Some(o) = self.outputs.iter_mut().find(|o| o.name == name) {
            o.enabled = enabled;
        }
    }

    /// The sACN interface; `Err` with a sentence when it is not an IPv4 address.
    pub fn sacn_interface(&self) -> Result<Ipv4Addr, String> {
        if self.sacn_interface.is_empty() {
            return Ok(Ipv4Addr::UNSPECIFIED);
        }
        self.sacn_interface.parse().map_err(|_| {
            format!(
                "The sACN interface \"{}\" is not an IPv4 address; using the default interface.",
                self.sacn_interface
            )
        })
    }

    /// What the engine should listen to: Art-Net if enabled, sACN if enabled and an enabled
    /// fixture uses it (joining only those universes).
    pub fn engine_config(&self) -> Config {
        let mut sacn_universes = Vec::new();
        for f in self
            .fixtures
            .iter()
            .filter(|f| f.enabled && f.protocol == Protocol::Sacn)
        {
            for u in &f.universes {
                if !sacn_universes.contains(u) {
                    sacn_universes.push(*u);
                }
            }
        }
        sacn_universes.sort_unstable();
        Config {
            artnet: self.artnet.then_some(ArtnetConfig {
                port: self.artnet_port,
                wait_for_sync: self.artnet_sync,
            }),
            sacn: (self.sacn && !sacn_universes.is_empty()).then(|| SacnConfig {
                interface: self.sacn_interface().unwrap_or(Ipv4Addr::UNSPECIFIED),
                universes: sacn_universes,
            }),
            max_fps: self.max_fps,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn fixture(name: &str, protocol: Protocol, universes: &[u16]) -> Fixture {
        Fixture {
            name: name.into(),
            protocol,
            universes: universes.to_vec(),
            ..Fixture::default()
        }
    }

    #[test]
    fn universes_parse_per_protocol() {
        assert_eq!(
            parse_universes("0, 1,1 ,2", Protocol::Artnet),
            Ok(vec![0, 1, 2])
        );
        assert_eq!(parse_universes("3,1", Protocol::Sacn), Ok(vec![3, 1]));
        assert!(
            parse_universes("0", Protocol::Sacn)
                .unwrap_err()
                .contains("\"0\" is not a sACN universe (1-63999)")
        );
        assert!(parse_universes("40000", Protocol::Artnet).is_err());
        assert!(parse_universes("x", Protocol::Artnet).is_err());
        assert_eq!(
            parse_universes(" , ", Protocol::Artnet),
            Err("Enter at least one universe.".into())
        );
        assert_eq!(universes_text(&[0, 1]), "0, 1");
    }

    #[test]
    fn normalizing_cleans_stored_values() {
        let s: Settings = serde_json::from_value(json!({
            "max_fps": 0, "artnet_port": 0, "sacn_interface": " 10.0.0.2 ",
            "fixtures": [
                {"name": " A ", "universes": [0, 0, 40000], "dmx_start": 0},
                {"name": ""},
                {"name": "S", "protocol": "sacn", "universes": [0]},
                {"name": "A", "dmx_start": 7}
            ]
        }))
        .unwrap();
        let s = s.normalized();
        assert_eq!(s.max_fps, 1);
        assert_eq!(s.artnet_port, 6454);
        assert_eq!(s.sacn_interface, "10.0.0.2");
        let names: Vec<_> = s.fixtures.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(names, ["S", "A"], "nameless dropped, the last \"A\" wins");
        assert_eq!(s.fixtures[0].universes, [1], "sACN 0 is invalid: default");
        assert_eq!(s.fixtures[1].dmx_start, 7);
        assert_eq!(
            serde_json::from_value::<Settings>(json!({})).unwrap(),
            Settings::default()
        );
    }

    /// Regression: one unreadable field used to reset every setting, and the next save
    /// overwrote the user's fixtures.
    #[test]
    fn one_bad_field_or_entry_keeps_the_rest() {
        let (s, problems) = Settings::from_stored(&json!({
            "max_fps": "fast",
            "artnet_sync": true,
            "fixtures": [{"name": "Good", "dmx_start": 7}, {"name": "Bad", "dmx_start": "x"}],
            "outputs": [{"name": "Par", "leds": 2}]
        }));
        assert_eq!(problems.len(), 2, "{problems:?}");
        assert!(problems[0].starts_with("max_fps:"));
        assert!(problems[1].starts_with("fixtures[1]:"));
        assert_eq!(s.max_fps, Settings::default().max_fps);
        assert!(s.artnet_sync);
        assert_eq!(s.fixtures.len(), 1);
        assert_eq!(s.fixtures[0].dmx_start, 7);
        #[cfg(feature = "dmx-out")]
        assert_eq!(s.outputs[0].leds, 2);
        // Without "DMX out" output devices are kept as stored, to be saved back untouched.
        #[cfg(not(feature = "dmx-out"))]
        assert_eq!(s.outputs[0], json!({"name": "Par", "leds": 2}));
        assert_eq!(
            Settings::from_stored(&Value::Null),
            (Settings::default(), vec![])
        );
        assert_eq!(Settings::from_stored(&json!(5)).1.len(), 1);
    }

    /// Regression: huge hand-edited layouts made every frame enormous.
    #[test]
    fn layouts_are_capped() {
        let (s, _) = Settings::from_stored(&json!({
            "fixtures": [{"name": "F", "channels_per_led": 4_294_967_295u32, "color_at": 9999,
                          "dimmer_at": 9999, "dmx_start": 4_000_000_000u32,
                          "universes": (0..100).collect::<Vec<u16>>(),
                          "pixels": [{"led": 0, "channels": [1, 2, 3]},
                                     {"led": 1, "channels": [0, 2, 3]},
                                     {"led": 2, "channels": [1, 2, 99999]}]}],
            "outputs": [{"name": "O", "channels_per_led": 4_294_967_295u32, "leds": 1_000_000,
                         "dmx_start": 4_000_000_000u32}]
        }));
        let f = &s.fixtures[0];
        assert_eq!(
            (f.channels_per_led, f.color_at, f.dimmer_at, f.dmx_start),
            (512, 510, None, 512 * 64)
        );
        assert_eq!(f.universes.len(), 64);
        assert_eq!(
            f.pixels.len(),
            1,
            "channels 0 and past the last are dropped"
        );
        #[cfg(feature = "dmx-out")]
        {
            let o = &s.outputs[0];
            assert_eq!(
                (o.channels_per_led, o.leds, o.dmx_start),
                (512, MAX_OUTPUT_LEDS, 512 * 64)
            );
        }
    }

    #[test]
    fn upsert_renames_and_replaces() {
        let mut s = Settings::default();
        s.upsert_fixture(None, fixture("A", Protocol::Artnet, &[0]));
        s.upsert_fixture(None, fixture("B", Protocol::Artnet, &[1]));
        s.upsert_fixture(None, fixture("A", Protocol::Artnet, &[5]));
        assert_eq!(s.fixtures.len(), 2);
        assert_eq!(s.fixture("A").unwrap().universes, [5], "same name replaces");

        s.upsert_fixture(Some("A"), fixture("C", Protocol::Artnet, &[0]));
        let names: Vec<_> = s.fixtures.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(names, ["C", "B"], "rename keeps the position");

        s.upsert_fixture(Some("C"), fixture("B", Protocol::Artnet, &[9]));
        assert_eq!(s.fixtures.len(), 1, "renaming onto B replaces B");
        assert_eq!(s.fixture("B").unwrap().universes, [9]);

        s.set_fixture_enabled("B", false);
        assert!(!s.fixtures[0].enabled);
        assert!(s.remove_fixture("B"));
        assert!(!s.remove_fixture("B"));
    }

    #[test]
    fn engine_config_joins_only_used_sacn_universes() {
        let mut off = fixture("off", Protocol::Sacn, &[9]);
        off.enabled = false;
        let s = Settings {
            artnet_sync: true,
            sacn_interface: "not an address".into(),
            fixtures: vec![
                fixture("a", Protocol::Sacn, &[3, 1]),
                fixture("b", Protocol::Sacn, &[1]),
                fixture("c", Protocol::Artnet, &[2]),
                off,
            ],
            ..Settings::default()
        };
        let c = s.engine_config();
        assert_eq!(
            c.artnet,
            Some(ArtnetConfig {
                port: 6454,
                wait_for_sync: true
            })
        );
        let sacn = c.sacn.unwrap();
        assert_eq!(sacn.universes, [1, 3]);
        assert_eq!(sacn.interface, Ipv4Addr::UNSPECIFIED);
        assert!(
            s.sacn_interface()
                .unwrap_err()
                .contains("not an IPv4 address")
        );

        let none = Settings {
            sacn: true,
            artnet: false,
            ..Settings::default()
        };
        assert_eq!(none.engine_config().artnet, None);
        assert_eq!(
            none.engine_config().sacn,
            None,
            "no sACN fixture: no receiver"
        );
    }
}
