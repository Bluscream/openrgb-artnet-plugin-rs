//! The settings tab: inputs and the fixture editor on the left, the fixture list and the live
//! monitor on the right, with draggable dividers.

use crate::devices;
#[cfg(feature = "dmx-out")]
use crate::out_tab;
use crate::settings::{Settings, universes_text};
use artnet_core::engine::{MAX_FPS, Status};
use artnet_core::{ColorOrder, Fixture, Mapping, Pixel, Protocol};
use openrgb_plugin::Controller;
use openrgb_plugin::ui::{Combo, Form, Item, Panel, Row, Split, TextArea, Update};
#[cfg(feature = "dmx-out")]
use openrgb_plugin::ui::{Page, Tabs};
use serde_json::Value;
use std::fmt::Write as _;
use std::time::Duration;

pub const ACTIVE: &str = "active";
pub const ARTNET: &str = "artnet";
pub const ARTNET_PORT: &str = "artnet_port";
pub const ARTNET_SYNC: &str = "artnet_sync";
pub const SACN: &str = "sacn";
pub const SACN_INTERFACE: &str = "sacn_interface";
pub const MAX_FPS_ID: &str = "max_fps";
pub const SAVE: &str = "save";
pub const STATUS: &str = "status";

pub const FX_NAME: &str = "fx_name";
pub const FX_DEVICE: &str = "fx_device";
pub const FX_ZONE: &str = "fx_zone";
pub const FX_PROTOCOL: &str = "fx_protocol";
pub const FX_UNIVERSES: &str = "fx_universes";
pub const FX_START: &str = "fx_start";
pub const FX_STRIDE: &str = "fx_stride";
pub const FX_COLOR_AT: &str = "fx_color_at";
pub const FX_DIMMER_AT: &str = "fx_dimmer_at";
pub const FX_ORDER: &str = "fx_order";
pub const FX_MAPPING: &str = "fx_mapping";
pub const FX_PIXELS: &str = "fx_pixels";
pub const FX_SAVE: &str = "fx_save";
pub const FX_REMOVE: &str = "fx_remove";
pub const FX_NEW: &str = "fx_new";
pub const FX_FILL: &str = "fx_fill";
pub const FX_STATUS: &str = "fx_status";

pub const FIXTURES: &str = "fixtures";
pub const NOTES: &str = "notes";
pub const LIVE: &str = "live";
pub const UNIVERSES: &str = "universes";

/// The "DMX in" / "DMX out" pages.
#[cfg(feature = "dmx-out")]
pub const PAGES: &str = "pages";
/// Splitter between the left column and the tables.
pub const COLUMNS: &str = "columns";
/// Splitter between the fixture list and the live monitor.
pub const ROWS: &str = "rows";
const MIN_COLUMNS: [u32; 2] = [300, 360];
const MIN_ROWS: [u32; 2] = [110, 110];

/// Highest DMX start channel: the last channel of 64 universes.
const MAX_START: i64 = 512 * 64;
/// Most channels one LED can take: a whole universe.
pub(crate) const MAX_PER_LED: i64 = 512;

/// The first device entry, for "no device chosen".
const NO_DEVICE: &str = "Choose a device";

pub(crate) fn check(id: &str, label: &str, value: bool, tooltip: &str) -> Item {
    Item::Check {
        id: id.into(),
        label: label.into(),
        value,
        tooltip: tooltip.into(),
    }
}

pub(crate) fn combo(id: &str, label: &str, options: Vec<String>, value: usize) -> Item {
    Item::Combo(Combo {
        id: id.into(),
        label: label.into(),
        options,
        value: i64::try_from(value).unwrap_or(0),
        tooltip: String::new(),
    })
}

pub(crate) fn button(id: &str, label: &str) -> Item {
    Item::Button {
        id: id.into(),
        label: label.into(),
    }
}

pub(crate) fn label(id: &str, text: &str) -> Item {
    Item::Label {
        id: id.into(),
        text: text.into(),
    }
}

fn input_group(s: &Settings) -> Item {
    Item::Group {
        title: "Input".into(),
        form: true,
        stretch: false,
        items: vec![
            check(
                ACTIVE,
                "Drive the fixtures' LEDs",
                s.active,
                "Off leaves every device alone",
            ),
            check(ARTNET, "Receive Art-Net", s.artnet, ""),
            Item::Int {
                id: ARTNET_PORT.into(),
                label: "Art-Net port".into(),
                value: i64::from(s.artnet_port),
                min: 1,
                max: i64::from(u16::MAX),
                step: 1,
                suffix: String::new(),
                tooltip: "UDP port; Art-Net uses 6454".into(),
            },
            check(
                ARTNET_SYNC,
                "Wait for ArtSync before showing a frame",
                s.artnet_sync,
                "For consoles that send ArtSync after each set of universes",
            ),
            check(
                SACN,
                "Receive sACN (E1.31)",
                s.sacn,
                "Joins the universes of the sACN fixtures",
            ),
            Item::Text {
                id: SACN_INTERFACE.into(),
                label: "sACN interface".into(),
                value: s.sacn_interface.clone(),
                placeholder: "default (or this PC's IPv4 address)".into(),
                tooltip: "Network interface to receive sACN multicast on".into(),
            },
            Item::Int {
                id: MAX_FPS_ID.into(),
                label: "Most updates".into(),
                value: i64::from(s.max_fps),
                min: 1,
                max: i64::from(MAX_FPS),
                step: 1,
                suffix: " per second".into(),
                tooltip: "Upper limit of LED updates; frames in between are merged".into(),
            },
            button(SAVE, "Save && restart"),
            label(STATUS, ""),
        ],
    }
}

fn fixture_group(choices: &[Controller]) -> Item {
    let mut devices = vec![NO_DEVICE.to_owned()];
    devices.extend(choices.iter().map(devices::label));
    Item::Group {
        title: "Add or change a fixture".into(),
        form: true,
        stretch: true,
        items: vec![
            Item::Text {
                id: FX_NAME.into(),
                label: "Name".into(),
                value: String::new(),
                placeholder: "Keyboard".into(),
                tooltip: "Saving under an existing name changes that fixture".into(),
            },
            combo(FX_DEVICE, "Device", devices, 0),
            combo(FX_ZONE, "Zone", devices::zone_labels(None), 0),
            combo(
                FX_PROTOCOL,
                "Protocol",
                Protocol::ALL.iter().map(|p| p.label().to_owned()).collect(),
                0,
            ),
            Item::Text {
                id: FX_UNIVERSES.into(),
                label: "Universes".into(),
                value: Protocol::Artnet.default_universe().to_string(),
                placeholder: "0 or 0, 1".into(),
                tooltip: "Comma-separated, in order: channel 513 is channel 1 of the second".into(),
            },
            int(
                FX_START,
                "First channel",
                (1, 1, MAX_START),
                "Where LED 1's channels start (linear mapping)",
            ),
            int(
                FX_STRIDE,
                "Channels per LED",
                (3, 3, MAX_PER_LED),
                "3 for plain RGB; 5 for a Dimmer, R, G, B, Shutter par",
            ),
            int(
                FX_COLOR_AT,
                "Colour from",
                (1, 1, MAX_PER_LED - 2),
                "Position of the red (first colour) channel within an LED's channels",
            ),
            int(
                FX_DIMMER_AT,
                "Dimmer at",
                (0, 0, MAX_PER_LED),
                "Position of a dimmer channel within an LED's channels that scales the colour; \
                 0 for none",
            ),
            combo(
                FX_ORDER,
                "Colour order",
                ColorOrder::ALL
                    .iter()
                    .map(|o| o.label().to_owned())
                    .collect(),
                0,
            ),
            combo(
                FX_MAPPING,
                "Mapping",
                Mapping::ALL.iter().map(|m| m.label().to_owned()).collect(),
                0,
            ),
            Item::TextArea(TextArea {
                id: FX_PIXELS.into(),
                label: "Custom patch".into(),
                placeholder: "One entry per LED: {\"led\":0,\"channels\":[1,2,3]} (LED 0 is the \
                              first LED of the zone). \"Fill\" writes the linear patch here."
                    .into(),
                monospace: true,
                stretch: true,
                ..TextArea::default()
            }),
            Item::Panel(Panel {
                horizontal: true,
                items: vec![
                    button(FX_SAVE, "Save fixture"),
                    button(FX_REMOVE, "Remove"),
                    button(FX_NEW, "New"),
                    // Writes the linear patch into the custom patch, to edit from there.
                    button(FX_FILL, "Fill patch"),
                ],
                ..Panel::default()
            }),
            label(FX_STATUS, ""),
        ],
    }
}

/// Describes where a fixture's colours come from, for the list.
fn channels_text(f: &Fixture) -> String {
    if f.mapping == Mapping::Custom && !f.pixels.is_empty() {
        return format!("custom, {} LEDs", f.pixels.len());
    }
    let mut text = format!("from {}", f.dmx_start);
    if f.channels_per_led != 3 || f.color_at != 1 {
        // Writing to a String cannot fail.
        let _ = write!(text, ", {} per LED", f.channels_per_led);
    }
    if f.dimmer_at.is_some() {
        text.push_str(", dimmer");
    }
    text
}

/// A number field; `range` is (value, min, max).
pub(crate) fn int(id: &str, label: &str, range: (i64, i64, i64), tooltip: &str) -> Item {
    Item::Int {
        id: id.into(),
        label: label.into(),
        value: range.0,
        min: range.1,
        max: range.2,
        step: 1,
        suffix: String::new(),
        tooltip: tooltip.into(),
    }
}

pub fn fixture_rows(s: &Settings, choices: &[Controller]) -> Vec<Row> {
    s.fixtures
        .iter()
        .map(|f| {
            let device = choices.iter().find(|c| c.stable_key() == f.device);
            let zone = match (f.zone, device) {
                (None, _) => "whole device".to_owned(),
                (Some(z), Some(c)) => usize::try_from(z)
                    .ok()
                    .and_then(|i| c.zones.get(i))
                    .map_or_else(|| format!("zone {}", z + 1), |zone| zone.name.clone()),
                (Some(z), None) => format!("zone {}", z + 1),
            };
            Row {
                key: f.name.clone(),
                checked: Some(f.enabled),
                cells: vec![
                    f.name.clone(),
                    device.map_or_else(
                        || format!("{} (missing)", f.device_name),
                        |c| c.name.clone(),
                    ),
                    zone,
                    format!("{} {}", f.protocol.label(), universes_text(&f.universes)),
                    channels_text(f),
                    f.color_order.label().to_owned(),
                ],
                tooltip: "Untick to leave this fixture's LEDs alone".into(),
            }
        })
        .collect()
}

fn fixtures_group(s: &Settings, choices: &[Controller]) -> Item {
    Item::Group {
        title: "Fixtures".into(),
        form: false,
        stretch: false,
        items: vec![
            Item::Table {
                id: FIXTURES.into(),
                columns: [
                    "Use", "Fixture", "Device", "Zone", "Input", "Channels", "Order",
                ]
                .map(String::from)
                .to_vec(),
                rows: fixture_rows(s, choices),
                stretch: true,
            },
            label(NOTES, ""),
        ],
    }
}

fn live_group() -> Item {
    Item::Group {
        title: "Live".into(),
        form: false,
        stretch: true,
        items: vec![
            label(LIVE, "Starting..."),
            Item::Table {
                id: UNIVERSES.into(),
                columns: ["Protocol", "Universe", "Last frame", "Channels 1-3"]
                    .map(String::from)
                    .to_vec(),
                rows: Vec::new(),
                stretch: true,
            },
        ],
    }
}

/// The "DMX in" page: inputs, fixture editor, fixture list and live monitor.
fn input_page(s: &Settings, choices: &[Controller]) -> Item {
    let left = Item::Stack {
        stretch: false,
        items: vec![input_group(s), fixture_group(choices)],
    };
    let right = Split::panes(
        ROWS,
        fixtures_group(s, choices),
        live_group(),
        true,
        &s.tab_rows,
        MIN_ROWS,
    );
    Item::Split(Split::panes(
        COLUMNS,
        left,
        Item::Split(right),
        false,
        &s.tab_columns,
        MIN_COLUMNS,
    ))
}

/// The whole tab: "DMX in" (OpenRGB devices follow incoming DMX) and "DMX out" (virtual
/// devices sent out as Art-Net).
#[cfg(feature = "dmx-out")]
pub fn build(s: &Settings, choices: &[Controller]) -> Form {
    Form {
        items: vec![Item::Tabs(Tabs {
            id: PAGES.into(),
            pages: vec![
                Page {
                    key: "in".into(),
                    title: "DMX in".into(),
                    items: vec![input_page(s, choices)],
                    ..Page::default()
                },
                Page {
                    key: "out".into(),
                    title: "DMX out".into(),
                    items: vec![out_tab::page(s)],
                    ..Page::default()
                },
            ],
            current: "in".into(),
            stretch: true,
            ..Tabs::default()
        })],
    }
}

/// The whole tab, without "DMX out": the "DMX in" page alone.
#[cfg(not(feature = "dmx-out"))]
pub fn build(s: &Settings, choices: &[Controller]) -> Form {
    Form {
        items: vec![input_page(s, choices)],
    }
}

/// The custom patch as the editor shows it: one LED per line.
pub fn pixels_text(pixels: &[Pixel]) -> String {
    if pixels.is_empty() {
        return String::new();
    }
    let lines: Vec<String> = pixels
        .iter()
        .map(|p| format!("  {}", serde_json::to_string(p).unwrap_or_default()))
        .collect();
    format!("[\n{}\n]", lines.join(",\n"))
}

/// Reads the custom patch editor.
///
/// # Errors
/// A sentence for the tab when the text is not a list of `{"led":..,"channels":[..]}`.
pub fn parse_pixels(text: &str) -> Result<Vec<Pixel>, String> {
    if text.trim().is_empty() {
        return Ok(Vec::new());
    }
    serde_json::from_str(text).map_err(|e| format!("The custom patch is not valid: {e}."))
}

fn index_of<T: PartialEq>(all: &[T], value: &T) -> i64 {
    all.iter()
        .position(|v| v == value)
        .and_then(|i| i64::try_from(i).ok())
        .unwrap_or(0)
}

/// Combo entries as an update.
pub fn options(id: &str, entries: Vec<String>, value: i64) -> Update {
    Update {
        id: id.into(),
        options: Some(entries.into_iter().map(Value::String).collect()),
        value: Some(Value::from(value)),
        ..Update::default()
    }
}

/// The device dropdown for `choices`, with `selected` chosen (0 = none).
pub fn device_options(choices: &[Controller], selected: i64) -> Update {
    let mut entries = vec![NO_DEVICE.to_owned()];
    entries.extend(choices.iter().map(devices::label));
    options(FX_DEVICE, entries, selected)
}

/// Fills the editor with `f`.
pub fn edit(f: &Fixture, choices: &[Controller]) -> Vec<Update> {
    let device = choices.iter().position(|c| c.stable_key() == f.device);
    let zone = f.zone.map_or(0, |z| i64::from(z) + 1);
    vec![
        Update::value(FX_NAME, f.name.clone()),
        device_options(
            choices,
            device.map_or(0, |i| i64::try_from(i + 1).unwrap_or(0)),
        ),
        options(
            FX_ZONE,
            devices::zone_labels(device.and_then(|i| choices.get(i))),
            zone,
        ),
        Update::value(FX_PROTOCOL, index_of(&Protocol::ALL, &f.protocol)),
        Update::value(FX_UNIVERSES, universes_text(&f.universes)),
        Update::value(FX_START, i64::from(f.dmx_start)),
        Update::value(FX_STRIDE, i64::from(f.channels_per_led)),
        Update::value(FX_COLOR_AT, i64::from(f.color_at)),
        Update::value(FX_DIMMER_AT, i64::from(f.dimmer_at.unwrap_or(0))),
        Update::value(FX_ORDER, index_of(&ColorOrder::ALL, &f.color_order)),
        Update::value(FX_MAPPING, index_of(&Mapping::ALL, &f.mapping)),
        Update::value(FX_PIXELS, pixels_text(&f.pixels)),
        Update::text(
            FX_STATUS,
            if device.is_some() {
                format!("Editing \"{}\".", f.name)
            } else {
                format!(
                    "Editing \"{}\"; its device ({}) is missing, choose another.",
                    f.name, f.device_name
                )
            },
        ),
    ]
}

/// Empties the editor for a new fixture.
pub fn new_fixture(choices: &[Controller]) -> Vec<Update> {
    let mut updates = edit(&Fixture::default(), choices);
    updates.pop();
    updates.push(Update::text(FX_STATUS, ""));
    updates
}

fn age_text(age: Duration) -> String {
    if age < Duration::from_secs(1) {
        "now".into()
    } else {
        format!("{} s ago", age.as_secs())
    }
}

/// The live monitor for `status`.
pub fn live(status: &Status) -> Vec<Update> {
    let listening = if status.listening.is_empty() {
        "Not listening.".to_owned()
    } else {
        format!("Listening: {}.", status.listening.join("; "))
    };
    let mut text = format!(
        "{listening}\n{} DMX packets/s, {} LED updates/s.",
        status.packets_per_second, status.frames_per_second
    );
    for e in &status.errors {
        text.push('\n');
        text.push_str(e);
    }
    let rows = status
        .universes
        .iter()
        .map(|u| Row {
            key: format!("{:?}:{}", u.id.protocol, u.id.universe),
            checked: None,
            cells: vec![
                u.id.protocol.label().to_owned(),
                u.id.universe.to_string(),
                age_text(u.age),
                u.head.map_or_else(
                    || "not used by a fixture".to_owned(),
                    |h| format!("{} {} {}", h[0], h[1], h[2]),
                ),
            ],
            tooltip: String::new(),
        })
        .collect();
    vec![Update::text(LIVE, text), Update::rows(UNIVERSES, rows)]
}

/// Why the engine is idle, for the live monitor while it does not run.
pub fn idle(reason: &str) -> Vec<Update> {
    vec![
        Update::text(LIVE, reason),
        Update::rows(UNIVERSES, Vec::new()),
    ]
}
