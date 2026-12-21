//! The "Add or change a fixture" editor and clicks in the fixture list.

use crate::settings::parse_universes;
use crate::{State, devices, form};
use artnet_core::fixture::min_channels_per_led;
use artnet_core::{ColorOrder, Fixture, Mapping, Protocol};
use openrgb_plugin::Controller;
use openrgb_plugin::ui::{Event, Update};

/// Ticking a fixture switches it; clicking one loads it into the editor.
pub fn on_table(state: &mut State, event: &Event) {
    let Some(name) = event.key.clone() else {
        return;
    };
    match (event.event.as_str(), event.checked) {
        ("toggled", Some(checked)) => {
            state.settings.set_fixture_enabled(&name, checked);
            state.fixtures_changed();
        }
        ("clicked", _) => {
            if let Some(f) = state.settings.fixture(&name).cloned() {
                state.update_ui(form::edit(&f, &state.choices));
                state.editing = Some(name);
            }
        }
        _ => {}
    }
}

pub fn on_event(state: &mut State, event: &Event) {
    match event.id.as_str() {
        form::FX_DEVICE => {
            let device = chosen_device(state, selected(event, form::FX_DEVICE));
            state.update_ui([form::options(
                form::FX_ZONE,
                devices::zone_labels(device),
                0,
            )]);
        }
        form::FX_PROTOCOL => protocol_chosen(state, event),
        form::FX_SAVE => {
            let status = save(state, event).unwrap_or_else(|problem| problem);
            state.update_ui([Update::text(form::FX_STATUS, status)]);
        }
        form::FX_REMOVE => {
            let status = remove(state, event);
            state.update_ui([Update::text(form::FX_STATUS, status)]);
        }
        form::FX_NEW => {
            state.editing = None;
            state.update_ui(form::new_fixture(&state.choices));
        }
        form::FX_FILL => fill(state, event),
        _ => {}
    }
}

/// The index a dropdown reports: its own change carries it in `value`, other events in
/// `values`.
fn selected(event: &Event, id: &str) -> usize {
    let value = if event.id == id {
        event.value_int().or_else(|| event.int(id))
    } else {
        event.int(id)
    };
    value.and_then(|v| usize::try_from(v).ok()).unwrap_or(0)
}

/// The device at a device-dropdown index (0 is "Choose a device").
fn chosen_device(state: &State, index: usize) -> Option<&Controller> {
    index.checked_sub(1).and_then(|i| state.choices.get(i))
}

/// Switching protocol swaps the other protocol's default universe for this one's.
fn protocol_chosen(state: &State, event: &Event) {
    let Some(&protocol) = Protocol::ALL.get(selected(event, form::FX_PROTOCOL)) else {
        return;
    };
    let text = event.text(form::FX_UNIVERSES).unwrap_or_default().trim();
    let other_default = Protocol::ALL
        .iter()
        .filter(|p| **p != protocol)
        .any(|p| text == p.default_universe().to_string());
    if text.is_empty() || other_default {
        state.update_ui([Update::value(
            form::FX_UNIVERSES,
            protocol.default_universe().to_string(),
        )]);
    }
}

fn number(event: &Event, id: &str, default: u32) -> u32 {
    event
        .int(id)
        .and_then(|v| u32::try_from(v).ok())
        .unwrap_or(default)
}

/// The channel layout fields (first channel, channels per LED, colour and dimmer positions) as
/// a fixture without device or name.
fn layout(event: &Event) -> Result<Fixture, String> {
    let color_at = number(event, form::FX_COLOR_AT, 1).max(1);
    let dimmer_at = Some(number(event, form::FX_DIMMER_AT, 0)).filter(|d| *d > 0);
    let channels_per_led = number(event, form::FX_STRIDE, 3);
    if dimmer_at.is_some_and(|d| (color_at..color_at + 3).contains(&d)) {
        return Err("The dimmer cannot be one of the three colour channels.".into());
    }
    let needed = min_channels_per_led(color_at, dimmer_at);
    if channels_per_led < needed {
        return Err(format!(
            "Channels per LED must be at least {needed} for these colour and dimmer positions."
        ));
    }
    Ok(Fixture {
        dmx_start: number(event, form::FX_START, 1).max(1),
        channels_per_led,
        color_at,
        dimmer_at,
        ..Fixture::default()
    })
}

/// The fixture the editor describes.
fn read(state: &State, event: &Event) -> Result<Fixture, String> {
    let name = event.text(form::FX_NAME).unwrap_or_default().trim();
    if name.is_empty() {
        return Err("Enter a name.".into());
    }
    let editing = state
        .editing
        .as_deref()
        .and_then(|n| state.settings.fixture(n));
    let zone = selected(event, form::FX_ZONE);
    let (device, device_name) = match chosen_device(state, selected(event, form::FX_DEVICE)) {
        Some(c) => {
            if zone > c.zones.len() {
                return Err(format!("{} has no such zone.", c.name));
            }
            (c.stable_key(), c.name.clone())
        }
        // A fixture whose device is missing keeps it until another is chosen.
        None => match editing {
            Some(f) if !f.device.is_empty() => (f.device.clone(), f.device_name.clone()),
            _ => return Err("Choose a device.".into()),
        },
    };
    let protocol = Protocol::ALL
        .get(selected(event, form::FX_PROTOCOL))
        .copied()
        .unwrap_or_default();
    let mapping = Mapping::ALL
        .get(selected(event, form::FX_MAPPING))
        .copied()
        .unwrap_or_default();
    let layout = layout(event)?;
    Ok(Fixture {
        name: name.to_owned(),
        device,
        device_name,
        zone: zone.checked_sub(1).and_then(|z| u32::try_from(z).ok()),
        protocol,
        universes: parse_universes(event.text(form::FX_UNIVERSES).unwrap_or_default(), protocol)?,
        dmx_start: layout.dmx_start,
        channels_per_led: layout.channels_per_led,
        color_at: layout.color_at,
        dimmer_at: layout.dimmer_at,
        color_order: ColorOrder::ALL
            .get(selected(event, form::FX_ORDER))
            .copied()
            .unwrap_or_default(),
        mapping,
        pixels: form::parse_pixels(event.text(form::FX_PIXELS).unwrap_or_default())?,
        enabled: editing.is_none_or(|f| f.enabled),
    })
}

fn save(state: &mut State, event: &Event) -> Result<String, String> {
    let fixture = read(state, event)?;
    let name = fixture.name.clone();
    let custom_without_patch = fixture.mapping == Mapping::Custom && fixture.pixels.is_empty();
    let editing = state.editing.take();
    state.settings.upsert_fixture(editing.as_deref(), fixture);
    state.editing = Some(name.clone());
    state.fixtures_changed();
    Ok(if custom_without_patch {
        format!("Saved \"{name}\". The custom patch is empty, so it uses the linear one.")
    } else {
        format!("Saved \"{name}\".")
    })
}

fn remove(state: &mut State, event: &Event) -> String {
    let name = event
        .text(form::FX_NAME)
        .unwrap_or_default()
        .trim()
        .to_owned();
    if !state.settings.remove_fixture(&name) {
        return format!("No fixture is called \"{name}\".");
    }
    state.editing = None;
    state.fixtures_changed();
    format!("Removed \"{name}\".")
}

/// Writes the linear patch of the chosen device or zone into the custom patch editor.
fn fill(state: &State, event: &Event) {
    let Some(device) = chosen_device(state, selected(event, form::FX_DEVICE)) else {
        state.update_ui([Update::text(form::FX_STATUS, "Choose a device first.")]);
        return;
    };
    let leds = match selected(event, form::FX_ZONE).checked_sub(1) {
        None => device.leds,
        Some(z) => device.zones.get(z).map_or(0, |z| z.leds),
    };
    let layout = match layout(event) {
        Ok(layout) => layout,
        Err(problem) => {
            state.update_ui([Update::text(form::FX_STATUS, problem)]);
            return;
        }
    };
    let start = layout.dmx_start;
    let pixels = layout.linear_pixels(leds);
    let custom = Mapping::ALL
        .iter()
        .position(|m| *m == Mapping::Custom)
        .and_then(|i| i64::try_from(i).ok())
        .unwrap_or(1);
    state.update_ui([
        Update::value(form::FX_PIXELS, form::pixels_text(&pixels)),
        Update::value(form::FX_MAPPING, custom),
        Update::text(
            form::FX_STATUS,
            format!("Filled {leds} LEDs from channel {start}. Edit, then save the fixture."),
        ),
    ]);
}
