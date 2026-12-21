//! The "DMX out" page: output devices (virtual OpenRGB devices sent out as Art-Net), their
//! editor and the sender's status.

use crate::State;
use crate::form::{MAX_PER_LED, button, combo, int, label};
use crate::settings::{MAX_OUTPUT_LEDS, Settings};
use artnet_core::fixture::min_channels_per_led;
use artnet_core::{ColorOrder, OutputDevice, Protocol};
use openrgb_plugin::ui::{Event, Item, Panel, Row, Split, Update};

pub const OUT_NAME: &str = "out_name";
pub const OUT_LEDS: &str = "out_leds";
pub const OUT_TARGET: &str = "out_target";
pub const OUT_UNIVERSE: &str = "out_universe";
pub const OUT_START: &str = "out_start";
pub const OUT_STRIDE: &str = "out_stride";
pub const OUT_COLOR_AT: &str = "out_color_at";
pub const OUT_DIMMER_AT: &str = "out_dimmer_at";
pub const OUT_OTHERS: &str = "out_others";
pub const OUT_ORDER: &str = "out_order";
pub const OUT_SAVE: &str = "out_save";
pub const OUT_REMOVE: &str = "out_remove";
pub const OUT_NEW: &str = "out_new";
pub const OUT_STATUS: &str = "out_status";
pub const OUTPUTS: &str = "outputs";
pub const OUT_LIVE: &str = "out_live";
/// Splitter between the editor and the device list.
pub const OUT_COLUMNS: &str = "out_columns";
const MIN_COLUMNS: [u32; 2] = [300, 360];

fn editor() -> Item {
    let text = |id: &str, label: &str, placeholder: &str, tooltip: &str| Item::Text {
        id: id.into(),
        label: label.into(),
        value: String::new(),
        placeholder: placeholder.into(),
        tooltip: tooltip.into(),
    };
    let max_universe = i64::from(Protocol::Artnet.max_universe());
    Item::Group {
        title: "Add or change an output device".into(),
        form: true,
        stretch: false,
        items: vec![
            text(OUT_NAME, "Name", "Par", "The device's name in OpenRGB"),
            int(
                OUT_LEDS,
                "LEDs",
                (1, 1, i64::from(MAX_OUTPUT_LEDS)),
                "Fixtures or pixels the device has; each is one LED in OpenRGB",
            ),
            text(
                OUT_TARGET,
                "Send to",
                "the node's IP address, or e.g. 192.168.2.255",
                "IP address or host name of the Art-Net node, or your network's broadcast \
                 address, optionally with :port. Empty sends to 255.255.255.255, which Windows \
                 puts out on one network adapter only.",
            ),
            int(
                OUT_UNIVERSE,
                "Universe",
                (0, 0, max_universe),
                "Art-Net universe (port address); channels past 512 continue in the next one",
            ),
            int(
                OUT_START,
                "First channel",
                (1, 1, MAX_PER_LED),
                "Channel of LED 1",
            ),
            int(
                OUT_STRIDE,
                "Channels per LED",
                (3, 3, MAX_PER_LED),
                "3 for plain RGB; 5 for a Dimmer, R, G, B, Shutter par",
            ),
            int(
                OUT_COLOR_AT,
                "Colour from",
                (1, 1, MAX_PER_LED - 2),
                "Position of the red (first colour) channel within an LED's channels",
            ),
            int(
                OUT_DIMMER_AT,
                "Dimmer at",
                (0, 0, MAX_PER_LED),
                "Position of a dimmer channel, sent at full; 0 for none",
            ),
            int(
                OUT_OTHERS,
                "Other channels",
                (0, 0, 255),
                "Value for an LED's remaining channels (shutter, strobe, ...); often 255 opens \
                 the shutter",
            ),
            combo(
                OUT_ORDER,
                "Colour order",
                ColorOrder::ALL
                    .iter()
                    .map(|o| o.label().to_owned())
                    .collect(),
                0,
            ),
            Item::Panel(Panel {
                horizontal: true,
                items: vec![
                    button(OUT_SAVE, "Save device"),
                    button(OUT_REMOVE, "Remove"),
                    button(OUT_NEW, "New"),
                ],
                ..Panel::default()
            }),
            label(OUT_STATUS, ""),
        ],
    }
}

pub fn rows(s: &Settings) -> Vec<Row> {
    s.outputs
        .iter()
        .map(|o| Row {
            key: o.name.clone(),
            checked: Some(o.enabled),
            cells: vec![
                o.name.clone(),
                o.leds.to_string(),
                if o.target.is_empty() {
                    "broadcast".into()
                } else {
                    o.target.clone()
                },
                if o.universe_count() > 1 {
                    format!(
                        "{}-{}",
                        o.universe,
                        u32::from(o.universe) + o.universe_count() - 1
                    )
                } else {
                    o.universe.to_string()
                },
                format!(
                    "from {}, {} per LED{}",
                    o.dmx_start,
                    o.stride(),
                    if o.dimmer_at.is_some() {
                        ", dimmer"
                    } else {
                        ""
                    }
                ),
                o.color_order.label().to_owned(),
            ],
            tooltip: "Untick to remove the device from OpenRGB and stop sending".into(),
        })
        .collect()
}

fn list(s: &Settings) -> Item {
    Item::Group {
        title: "Output devices".into(),
        form: false,
        stretch: true,
        items: vec![
            label(
                "",
                "Each output device is a virtual OpenRGB device: effects, profiles and other \
                 plugins drive it like any other, and its colours go out as Art-Net.",
            ),
            Item::Table {
                id: OUTPUTS.into(),
                columns: [
                    "Use", "Device", "LEDs", "Send to", "Universe", "Channels", "Order",
                ]
                .map(String::from)
                .to_vec(),
                rows: rows(s),
                stretch: true,
            },
            label(OUT_LIVE, ""),
        ],
    }
}

/// The page.
pub fn page(s: &Settings) -> Item {
    Item::Split(Split::panes(
        OUT_COLUMNS,
        editor(),
        list(s),
        false,
        &s.out_columns,
        MIN_COLUMNS,
    ))
}

fn index_of(order: ColorOrder) -> i64 {
    ColorOrder::ALL
        .iter()
        .position(|o| *o == order)
        .and_then(|i| i64::try_from(i).ok())
        .unwrap_or(0)
}

/// Fills the editor with `o`.
fn edit(o: &OutputDevice, status: String) -> Vec<Update> {
    vec![
        Update::value(OUT_NAME, o.name.clone()),
        Update::value(OUT_LEDS, i64::from(o.leds)),
        Update::value(OUT_TARGET, o.target.clone()),
        Update::value(OUT_UNIVERSE, i64::from(o.universe)),
        Update::value(OUT_START, i64::from(o.dmx_start)),
        Update::value(OUT_STRIDE, i64::from(o.channels_per_led)),
        Update::value(OUT_COLOR_AT, i64::from(o.color_at)),
        Update::value(OUT_DIMMER_AT, i64::from(o.dimmer_at.unwrap_or(0))),
        Update::value(OUT_OTHERS, i64::from(o.others)),
        Update::value(OUT_ORDER, index_of(o.color_order)),
        Update::text(OUT_STATUS, status),
    ]
}

fn number(event: &Event, id: &str, default: u32) -> u32 {
    event
        .int(id)
        .and_then(|v| u32::try_from(v).ok())
        .unwrap_or(default)
}

/// The output device the editor describes.
fn read(state: &State, event: &Event) -> Result<OutputDevice, String> {
    let name = event.text(OUT_NAME).unwrap_or_default().trim();
    if name.is_empty() {
        return Err("Enter a name.".into());
    }
    let color_at = number(event, OUT_COLOR_AT, 1).max(1);
    let dimmer_at = Some(number(event, OUT_DIMMER_AT, 0)).filter(|d| *d > 0);
    if dimmer_at.is_some_and(|d| (color_at..color_at + 3).contains(&d)) {
        return Err("The dimmer cannot be one of the three colour channels.".into());
    }
    let channels_per_led = number(event, OUT_STRIDE, 3);
    let needed = min_channels_per_led(color_at, dimmer_at);
    if channels_per_led < needed {
        return Err(format!(
            "Channels per LED must be at least {needed} for these colour and dimmer positions."
        ));
    }
    let editing = state
        .editing_output
        .as_deref()
        .and_then(|n| state.settings.output(n));
    let device = OutputDevice {
        name: name.to_owned(),
        leds: number(event, OUT_LEDS, 1).clamp(1, MAX_OUTPUT_LEDS),
        target: event.text(OUT_TARGET).unwrap_or_default().trim().to_owned(),
        universe: event
            .int(OUT_UNIVERSE)
            .and_then(|v| u16::try_from(v).ok())
            .unwrap_or(0)
            .min(Protocol::Artnet.max_universe()),
        dmx_start: number(event, OUT_START, 1).max(1),
        channels_per_led,
        color_at,
        dimmer_at,
        others: event
            .int(OUT_OTHERS)
            .and_then(|v| u8::try_from(v).ok())
            .unwrap_or(0),
        color_order: event
            .int(OUT_ORDER)
            .and_then(|i| usize::try_from(i).ok())
            .and_then(|i| ColorOrder::ALL.get(i).copied())
            .unwrap_or_default(),
        enabled: editing.is_none_or(|o| o.enabled),
    };
    // Only the shape of the target is checked here; it is resolved when sending starts.
    if device.target.contains(char::is_whitespace) {
        return Err(format!("\"{}\" is not an address.", device.target));
    }
    Ok(device)
}

fn save(state: &mut State, event: &Event) -> Result<String, String> {
    let device = read(state, event)?;
    let name = device.name.clone();
    let editing = state.editing_output.take();
    state.settings.upsert_output(editing.as_deref(), device);
    state.editing_output = Some(name.clone());
    state.outputs_changed();
    Ok(format!("Saved \"{name}\"."))
}

/// Handles the page's events; false for events of other pages.
pub fn on_event(state: &mut State, event: &Event) -> bool {
    if let Some(sizes) = event.resized(OUT_COLUMNS, 2) {
        state.settings.out_columns = sizes;
        state.save();
        return true;
    }
    match event.id.as_str() {
        OUTPUTS => on_table(state, event),
        OUT_SAVE => {
            let status = save(state, event).unwrap_or_else(|problem| problem);
            state.update_ui([Update::text(OUT_STATUS, status)]);
        }
        OUT_REMOVE => {
            let name = event.text(OUT_NAME).unwrap_or_default().trim().to_owned();
            let status = if state.settings.remove_output(&name) {
                state.editing_output = None;
                state.outputs_changed();
                format!("Removed \"{name}\".")
            } else {
                format!("No output device is called \"{name}\".")
            };
            state.update_ui([Update::text(OUT_STATUS, status)]);
        }
        OUT_NEW => {
            state.editing_output = None;
            state.update_ui(edit(&OutputDevice::default(), String::new()));
            state.update_ui([Update::value(OUT_NAME, String::new())]);
        }
        _ => return false,
    }
    true
}

fn on_table(state: &mut State, event: &Event) {
    let Some(name) = event.key.clone() else {
        return;
    };
    match (event.event.as_str(), event.checked) {
        ("toggled", Some(checked)) => {
            state.settings.set_output_enabled(&name, checked);
            state.outputs_changed();
        }
        ("clicked", _) => {
            if let Some(o) = state.settings.output(&name).cloned() {
                state.update_ui(edit(&o, format!("Editing \"{name}\".")));
                state.editing_output = Some(name);
            }
        }
        _ => {}
    }
}
