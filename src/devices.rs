//! OpenRGB's devices as fixtures see them: choices for the tab and LED ranges to drive.

use artnet_core::{Compiled, Fixture, Target};
use openrgb_plugin::Controller;

/// OpenRGB's mode for software-driven colours.
pub const DIRECT: &str = "Direct";

/// Devices a fixture can drive: visible ones with LEDs, in OpenRGB's order. The plugin's own
/// output devices are left out: DMX in painting a device that sends DMX out could feed back.
pub fn choices(controllers: Vec<Controller>) -> Vec<Controller> {
    controllers
        .into_iter()
        .filter(|c| !c.hidden && !c.own && c.leds > 0)
        .collect()
}

/// Dropdown entry for a device.
pub fn label(c: &Controller) -> String {
    format!("{} ({} LEDs)", c.name, c.leds)
}

/// Dropdown entries for a device's zones, "Whole device" first.
pub fn zone_labels(c: Option<&Controller>) -> Vec<String> {
    let mut out = vec!["Whole device".to_owned()];
    if let Some(c) = c {
        out.extend(
            c.zones
                .iter()
                .map(|z| format!("{} ({} LEDs)", z.name, z.leds)),
        );
    }
    out
}

/// The LEDs `fixture` drives on `c`, or `None` when its zone no longer exists.
pub fn target(fixture: &Fixture, c: &Controller) -> Option<Target> {
    match fixture.zone {
        None => Some(Target {
            device: c.id,
            start: 0,
            leds: c.leds,
        }),
        Some(z) => {
            let zone = c.zones.get(usize::try_from(z).ok()?)?;
            Some(Target {
                device: c.id,
                start: zone.start,
                leds: zone.leds,
            })
        }
    }
}

/// The result of matching fixtures to devices.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Resolved {
    pub compiled: Vec<Compiled>,
    /// Devices (ids) the compiled fixtures drive that are not in their direct mode yet.
    pub need_direct: Vec<u64>,
    /// Sentences about fixtures that cannot be driven.
    pub problems: Vec<String>,
}

/// Matches the enabled fixtures to `controllers` by their stable keys.
pub fn resolve(fixtures: &[Fixture], controllers: &[Controller]) -> Resolved {
    let mut out = Resolved::default();
    for f in fixtures.iter().filter(|f| f.enabled) {
        let Some(c) = controllers.iter().find(|c| c.stable_key() == f.device) else {
            out.problems.push(format!(
                "\"{}\": {} is not in OpenRGB right now.",
                f.name,
                if f.device_name.is_empty() {
                    "its device"
                } else {
                    &f.device_name
                }
            ));
            continue;
        };
        let Some(target) = target(f, c) else {
            out.problems.push(format!(
                "\"{}\": {} has no zone {} any more.",
                f.name,
                c.name,
                f.zone.map_or(0, |z| z + 1)
            ));
            continue;
        };
        let in_direct = usize::try_from(c.active_mode)
            .ok()
            .and_then(|i| c.modes.get(i))
            .is_some_and(|m| m == DIRECT);
        if c.has_mode(DIRECT) && !in_direct && !out.need_direct.contains(&c.id) {
            out.need_direct.push(c.id);
        }
        out.compiled.push(Compiled::new(f, target));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use openrgb_plugin::ControllerZone;

    fn controller(id: u64, name: &str, mode: i32) -> Controller {
        Controller {
            id,
            name: name.into(),
            location: format!("loc{id}"),
            leds: 10,
            modes: vec!["Static".into(), DIRECT.into()],
            active_mode: mode,
            zones: vec![
                ControllerZone {
                    name: "Keys".into(),
                    start: 0,
                    leds: 6,
                    ..ControllerZone::default()
                },
                ControllerZone {
                    name: "Logo".into(),
                    start: 6,
                    leds: 4,
                    ..ControllerZone::default()
                },
            ],
            ..Controller::default()
        }
    }

    fn fixture(name: &str, c: &Controller, zone: Option<u32>) -> Fixture {
        Fixture {
            name: name.into(),
            device: c.stable_key(),
            device_name: c.name.clone(),
            zone,
            ..Fixture::default()
        }
    }

    #[test]
    fn fixtures_resolve_to_zones_and_ask_for_direct_mode() {
        let kbd = controller(5, "Keyboard", 0);
        let strip = controller(6, "Strip", 1); // already in Direct
        let fixtures = [
            fixture("logo", &kbd, Some(1)),
            fixture("all", &kbd, None),
            fixture("strip", &strip, None),
        ];
        let r = resolve(&fixtures, &[kbd.clone(), strip]);
        let targets: Vec<_> = r.compiled.iter().map(|c| c.target).collect();
        assert_eq!(
            targets,
            [
                Target {
                    device: 5,
                    start: 6,
                    leds: 4
                },
                Target {
                    device: 5,
                    start: 0,
                    leds: 10
                },
                Target {
                    device: 6,
                    start: 0,
                    leds: 10
                },
            ]
        );
        assert_eq!(
            r.need_direct,
            [5],
            "once per device, not when already direct"
        );
        assert_eq!(r.problems, Vec::<String>::new());
    }

    #[test]
    fn missing_devices_zones_and_disabled_fixtures_are_skipped() {
        let kbd = controller(5, "Keyboard", 1);
        let gone = controller(9, "Mouse", 1);
        let mut off = fixture("off", &kbd, None);
        off.enabled = false;
        let fixtures = [
            fixture("gone", &gone, None),
            fixture("zone", &kbd, Some(7)),
            off,
        ];
        let r = resolve(&fixtures, std::slice::from_ref(&kbd));
        assert_eq!(r.compiled, Vec::new());
        assert_eq!(
            r.problems,
            [
                "\"gone\": Mouse is not in OpenRGB right now.",
                "\"zone\": Keyboard has no zone 8 any more."
            ]
        );
    }

    #[test]
    fn choices_skip_hidden_and_empty_devices() {
        let mut hidden = controller(1, "Hidden", 0);
        hidden.hidden = true;
        let mut empty = controller(2, "Empty", 0);
        empty.leds = 0;
        let kept = choices(vec![hidden, empty, controller(3, "Kept", 0)]);
        assert_eq!(kept.len(), 1);
        assert_eq!(label(&kept[0]), "Kept (10 LEDs)");
        assert_eq!(
            zone_labels(kept.first()),
            ["Whole device", "Keys (6 LEDs)", "Logo (4 LEDs)"]
        );
        assert_eq!(zone_labels(None), ["Whole device"]);
    }
}
