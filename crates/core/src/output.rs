//! Output devices: a virtual OpenRGB device whose colours go out as Art-Net DMX.

use crate::artnet::DEFAULT_PORT;
use crate::dmx::{Protocol, UNIVERSE_SIZE};
use crate::fixture::{ColorOrder, Rgb, min_channels_per_led};
use artnet_protocol::{ArtCommand, Output as ArtDmx, PortAddress};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::net::{Ipv4Addr, SocketAddr, ToSocketAddrs};

/// An output device as the user set it up.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct OutputDevice {
    /// Device name in OpenRGB; identifies the output in the tab.
    pub name: String,
    /// LEDs (DMX fixtures or pixels) the device has.
    pub leds: u32,
    /// Where frames go: an IP address or host name, optionally with `:port`; empty for the
    /// local network's broadcast address.
    pub target: String,
    /// First Art-Net universe; channels past 512 continue in the next one.
    pub universe: u16,
    /// Channel of LED 1 (1-based).
    pub dmx_start: u32,
    /// Channels each LED takes.
    pub channels_per_led: u32,
    /// Position of the first colour channel within an LED's channels (1-based).
    pub color_at: u32,
    /// Position of a dimmer channel within an LED's channels (1-based); sent at full.
    pub dimmer_at: Option<u32>,
    /// Value for an LED's other channels (shutter, strobe, ...).
    pub others: u8,
    /// Order of the colour channels.
    pub color_order: ColorOrder,
    /// Create the device and send; off removes it.
    pub enabled: bool,
}

impl Default for OutputDevice {
    fn default() -> Self {
        Self {
            name: String::new(),
            leds: 1,
            target: String::new(),
            universe: 0,
            dmx_start: 1,
            channels_per_led: 3,
            color_at: 1,
            dimmer_at: None,
            others: 0,
            color_order: ColorOrder::default(),
            enabled: true,
        }
    }
}

/// Where frames go when no target is set: the limited broadcast address.
const BROADCAST: Ipv4Addr = Ipv4Addr::BROADCAST;

/// DMX levels per universe, merged from every device sending there.
pub type Universes = BTreeMap<u16, [u8; UNIVERSE_SIZE]>;

impl OutputDevice {
    /// Channels per LED, raised to what the colour and dimmer positions need.
    #[must_use]
    pub fn stride(&self) -> u32 {
        self.channels_per_led
            .max(min_channels_per_led(self.color_at, self.dimmer_at))
    }

    /// The address frames go to when it needs no name lookup (empty, an IPv4 address, or one
    /// with `:port`); `None` for a host name.
    #[must_use]
    pub fn literal_address(&self) -> Option<SocketAddr> {
        let target = self.target.trim();
        if target.is_empty() {
            return Some(SocketAddr::from((BROADCAST, DEFAULT_PORT)));
        }
        if let Ok(ip) = target.parse::<Ipv4Addr>() {
            return Some(SocketAddr::from((ip, DEFAULT_PORT)));
        }
        target
            .parse::<SocketAddr>()
            .ok()
            .filter(SocketAddr::is_ipv4)
    }

    /// The address frames go to, looking up a host name (which may take a while).
    ///
    /// # Errors
    /// A sentence for the tab when the target is not an address or name that resolves.
    pub fn address(&self) -> Result<SocketAddr, String> {
        let target = self.target.trim();
        if target.is_empty() {
            return Ok(SocketAddr::from((BROADCAST, DEFAULT_PORT)));
        }
        let with_port = if target.contains(':') {
            target.to_owned()
        } else {
            format!("{target}:{DEFAULT_PORT}")
        };
        with_port
            .to_socket_addrs()
            .ok()
            .and_then(|mut a| a.find(SocketAddr::is_ipv4))
            .ok_or_else(|| format!("\"{}\": {target} is not a reachable address.", self.name))
    }

    /// Writes the levels for `colors` (one per LED) into `universes`, leaving channels outside
    /// this device as they are.
    pub fn write(&self, colors: &[Rgb], universes: &mut Universes) {
        let stride = self.stride();
        let size = u32::try_from(UNIVERSE_SIZE).unwrap_or(u32::MAX);
        for led in 0..self.leds {
            let color = usize::try_from(led)
                .ok()
                .and_then(|i| colors.get(i))
                .copied()
                .unwrap_or_default();
            let encoded = self.color_order.encode(color);
            let block = self
                .dmx_start
                .max(1)
                .saturating_add(led.saturating_mul(stride));
            for position in 1..=stride {
                let value = match position.checked_sub(self.color_at) {
                    Some(i @ 0..=2) => encoded[usize::try_from(i).unwrap_or(0)],
                    _ if self.dimmer_at == Some(position) => u8::MAX,
                    _ => self.others,
                };
                let index = block.saturating_add(position - 1) - 1;
                let Some(universe) = u16::try_from(index / size)
                    .ok()
                    .and_then(|u| self.universe.checked_add(u))
                    .filter(|u| *u <= Protocol::Artnet.max_universe())
                else {
                    return;
                };
                let offset = usize::try_from(index % size).unwrap_or(0);
                universes.entry(universe).or_insert([0; UNIVERSE_SIZE])[offset] = value;
            }
        }
    }

    /// Universes this device sends to.
    #[must_use]
    pub fn universe_count(&self) -> u32 {
        let size = u32::try_from(UNIVERSE_SIZE).unwrap_or(u32::MAX);
        let last = self
            .dmx_start
            .max(1)
            .saturating_add(self.leds.saturating_mul(self.stride()))
            .saturating_sub(1);
        last.div_ceil(size).max(1)
    }
}

/// An `ArtDmx` datagram with all 512 channels of `levels`.
#[must_use]
pub fn art_dmx(universe: u16, sequence: u8, levels: &[u8; UNIVERSE_SIZE]) -> Option<Vec<u8>> {
    ArtCommand::Output(ArtDmx {
        sequence,
        port_address: PortAddress::try_from(universe).ok()?,
        data: levels.to_vec().into(),
        ..ArtDmx::default()
    })
    .write_to_buffer()
    .ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::artnet::{Packet, parse};

    /// The grandMA2 "Par": Dimmer, R, G, B, Shutter.
    fn par() -> OutputDevice {
        OutputDevice {
            name: "Par".into(),
            leds: 2,
            dmx_start: 11,
            channels_per_led: 5,
            color_at: 2,
            dimmer_at: Some(1),
            others: 200,
            color_order: ColorOrder::Grb,
            ..OutputDevice::default()
        }
    }

    #[test]
    fn pars_get_dimmer_colour_and_other_channels() {
        let mut u = Universes::new();
        let colors = [Rgb { r: 1, g: 2, b: 3 }, Rgb { r: 4, g: 5, b: 6 }];
        par().write(&colors, &mut u);
        let levels = u[&0];
        assert_eq!(&levels[..10], &[0; 10], "before the start: untouched");
        // Par 1 at 11: dimmer, G, R, B, shutter; par 2 at 16.
        assert_eq!(&levels[10..20], &[255, 2, 1, 3, 200, 255, 5, 4, 6, 200]);
        assert_eq!(levels[20], 0);
        assert_eq!(par().universe_count(), 1);
    }

    #[test]
    fn devices_on_one_universe_merge_and_long_ones_continue_in_the_next() {
        let mut u = Universes::new();
        let first = OutputDevice {
            leds: 1,
            ..OutputDevice::default()
        };
        let strip = OutputDevice {
            leds: 200, // 600 channels from 4: up to channel 603, into universe 1
            dmx_start: 4,
            ..OutputDevice::default()
        };
        first.write(&[Rgb { r: 9, g: 9, b: 9 }], &mut u);
        strip.write(&[Rgb { r: 7, g: 8, b: 6 }; 200], &mut u);
        assert_eq!(&u[&0][..6], &[9, 9, 9, 7, 8, 6]);
        // LED 170 starts at channel 4 + 169 * 3 = 511: red 511, green 512, blue 513.
        assert_eq!(u[&0][511], 8, "channel 512: LED 170's green");
        assert_eq!(&u[&1][..2], &[6, 7], "channels 513-514 in universe 1");
        assert_eq!(u[&1][90], 6, "channel 603, the last");
        assert_eq!(u[&1][91], 0);
        assert_eq!(strip.universe_count(), 2);
    }

    #[test]
    fn missing_colours_send_black() {
        let mut u = Universes::new();
        OutputDevice {
            leds: 2,
            ..OutputDevice::default()
        }
        .write(&[Rgb { r: 5, g: 5, b: 5 }], &mut u);
        assert_eq!(&u[&0][..6], &[5, 5, 5, 0, 0, 0]);
    }

    #[test]
    fn addresses_default_to_broadcast_and_port_6454() {
        let mut d = OutputDevice::default();
        assert_eq!(d.address(), Ok("255.255.255.255:6454".parse().unwrap()));
        d.target = "192.168.2.50".into();
        assert_eq!(d.address(), Ok("192.168.2.50:6454".parse().unwrap()));
        d.target = "10.0.0.1:7000".into();
        assert_eq!(d.address(), Ok("10.0.0.1:7000".parse().unwrap()));
        d.target = "not an address".into();
        assert!(d.address().is_err());
        assert_eq!(d.literal_address(), None);
        d.target = "node.local".into();
        assert_eq!(d.literal_address(), None, "names need a lookup");
        d.target = "192.168.2.255".into();
        assert_eq!(
            d.literal_address(),
            Some("192.168.2.255:6454".parse().unwrap())
        );
        d.target = String::new();
        assert_eq!(
            d.literal_address(),
            Some("255.255.255.255:6454".parse().unwrap())
        );
    }

    #[test]
    fn frames_parse_back() {
        let mut levels = [0; UNIVERSE_SIZE];
        levels[0] = 42;
        levels[511] = 7;
        let datagram = art_dmx(3, 9, &levels).unwrap();
        let Some(Packet::Dmx { universe, data }) = parse(&datagram) else {
            panic!("not ArtDmx");
        };
        assert_eq!(universe, 3);
        assert_eq!(data.len(), UNIVERSE_SIZE);
        assert_eq!((data[0], data[511]), (42, 7));
        assert_eq!(datagram[12], 9, "sequence");
        assert!(art_dmx(40_000, 1, &levels).is_none());
    }

    #[test]
    fn encode_inverts_apply() {
        let c = Rgb { r: 1, g: 2, b: 3 };
        for o in ColorOrder::ALL {
            assert_eq!(o.apply(o.encode(c)), c, "{}", o.label());
        }
    }
}
