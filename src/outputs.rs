//! Output devices: one virtual OpenRGB device per enabled output, whose colours the sender
//! puts out as Art-Net.

use crate::out_tab;
use artnet_core::sender::{Colors, Report, SendStatus};
use artnet_core::{OutputDevice, Rgb, Sender};
use openrgb_plugin::ui::Update;
use openrgb_plugin::{Color, Device, DeviceHandler, DeviceSpec, DeviceType, Host, ZoneSpec};
use std::sync::Arc;
use std::sync::atomic::AtomicU16;

/// The device's identity in OpenRGB: profiles and other plugins find it by serial, so it
/// depends on the name only (not on the universe or target, which may change).
pub fn serial(name: &str) -> String {
    format!("artnet-out:{name}")
}

/// Location shown in OpenRGB, the same for every output device.
pub const LOCATION: &str = "Art-Net output";

pub fn spec(o: &OutputDevice) -> DeviceSpec {
    let target = if o.target.is_empty() {
        "broadcast"
    } else {
        &o.target
    };
    DeviceSpec {
        name: o.name.clone(),
        vendor: "Art-Net".into(),
        description: format!(
            "Art-Net output to {target}, universe {} from channel {}",
            o.universe, o.dmx_start
        ),
        version: env!("CARGO_PKG_VERSION").into(),
        serial: serial(&o.name),
        location: LOCATION.into(),
        device_type: if o.leds == 1 {
            DeviceType::Light
        } else {
            DeviceType::Ledstrip
        },
        zones: vec![if o.leds == 1 {
            ZoneSpec::single(&o.name)
        } else {
            ZoneSpec::linear("LEDs", o.leds)
        }],
    }
}

/// Passes OpenRGB's colours for one device to the sender (any thread, often).
struct Handler {
    colors: Colors,
    name: String,
}

impl DeviceHandler for Handler {
    fn on_colors(&self, colors: &[Color]) {
        let colors: Vec<Rgb> = colors
            .iter()
            .map(|c| Rgb {
                r: c.r,
                g: c.g,
                b: c.b,
            })
            .collect();
        self.colors.set(&self.name, &colors);
    }
}

/// Sentences for the "DMX out" status line.
pub fn status_text(status: &SendStatus) -> String {
    let mut text = format!("Sending {} Art-Net frames/s.", status.frames_per_second);
    for e in &status.errors {
        text.push('\n');
        text.push_str(e);
    }
    text
}

/// The running output side: the sender and the devices feeding it.
pub struct Outputs {
    running: Vec<OutputDevice>,
    // Dropped before the sender (field order), so no handler outlives it.
    _devices: Vec<Device>,
    _sender: Sender,
}

impl Outputs {
    /// Creates the devices of the enabled `outputs` and starts sending. Devices OpenRGB
    /// refuses are reported in the returned problems.
    pub fn start(
        host: &Host,
        outputs: &[OutputDevice],
        max_fps: u32,
        own_port: Arc<AtomicU16>,
    ) -> (Self, Vec<String>) {
        let report_host = host.clone();
        let report: Report = Box::new(move |status| {
            report_host.update_ui(&Update::text(out_tab::OUT_LIVE, status_text(status)));
        });
        let sender = Sender::start(outputs, max_fps, own_port, report);
        let mut problems = Vec::new();
        let devices = outputs
            .iter()
            .filter(|o| o.enabled)
            .filter_map(|o| {
                let handler = Arc::new(Handler {
                    colors: sender.colors(),
                    name: o.name.clone(),
                });
                host.create_device(&spec(o), handler)
                    .map_err(|e| problems.push(format!("\"{}\": {e}", o.name)))
                    .ok()
            })
            .collect();
        let running = outputs.iter().filter(|o| o.enabled).cloned().collect();
        (
            Self {
                running,
                _devices: devices,
                _sender: sender,
            },
            problems,
        )
    }

    /// Whether these are the outputs running now (nothing to restart).
    pub fn runs(&self, outputs: &[OutputDevice]) -> bool {
        self.running.iter().eq(outputs.iter().filter(|o| o.enabled))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn specs_name_the_device_and_size_it() {
        let par = OutputDevice {
            name: "Par".into(),
            universe: 2,
            dmx_start: 6,
            ..OutputDevice::default()
        };
        let s = spec(&par);
        assert_eq!(s.serial, "artnet-out:Par");
        assert_eq!(s.location, LOCATION);
        assert_eq!(s.device_type, DeviceType::Light);
        assert_eq!(s.led_count(), 1);
        assert_eq!(
            s.description,
            "Art-Net output to broadcast, universe 2 from channel 6"
        );
        let bar = OutputDevice {
            name: "Bar".into(),
            leds: 12,
            target: "10.0.0.9".into(),
            ..OutputDevice::default()
        };
        let s = spec(&bar);
        assert_eq!(s.device_type, DeviceType::Ledstrip);
        assert_eq!(s.led_count(), 12);
        assert!(s.description.contains("10.0.0.9"));
    }

    #[test]
    fn status_lists_errors() {
        let text = status_text(&SendStatus {
            frames_per_second: 3,
            errors: vec!["boom".into()],
        });
        assert_eq!(text, "Sending 3 Art-Net frames/s.\nboom");
    }
}
