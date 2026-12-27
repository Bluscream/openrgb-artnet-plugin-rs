<p align="center">
  <a href="https://github.com/Bluscream/openrgb-artnet-plugin-rs/releases/latest"><img src="https://img.shields.io/github/v/release/Bluscream/openrgb-artnet-plugin-rs" alt="Latest release"></a>
  <a href="https://github.com/Bluscream/openrgb-artnet-plugin-rs/releases"><img src="https://img.shields.io/github/downloads/Bluscream/openrgb-artnet-plugin-rs/total" alt="Downloads"></a>
  <a href="LICENSE"><img src="https://img.shields.io/github/license/Bluscream/openrgb-artnet-plugin-rs" alt="Licence"></a>
  <a href="https://github.com/Bluscream/openrgb-artnet-plugin-rs/commits/main"><img src="https://img.shields.io/github/last-commit/Bluscream/openrgb-artnet-plugin-rs" alt="Last commit"></a>
  <a href="https://www.rust-lang.org"><img src="https://img.shields.io/badge/Rust-2024_edition-CE422B?logo=rust" alt="Rust"></a>
  <a href="https://openrgb.org"><img src="https://img.shields.io/badge/OpenRGB_plugin_API-5-5B2C83" alt="OpenRGB plugin API 5"></a>
  <a href="#install"><img src="https://img.shields.io/badge/platform-Windows_x64_(Linux_pending)-0078D6" alt="Platform: Windows x64, Linux pending"></a>
</p>

# Art-Net Rust Plugin for OpenRGB

DMX both ways, inside OpenRGB:

- **DMX in**: drive OpenRGB devices from a lighting console, a DMX app or anything else that
  sends **Art-Net** or **sACN (E1.31)**. Patch a keyboard, a RAM stick or an LED strip like a
  lighting fixture: pick the device (or one zone), the universe and the first channel.
- **DMX out**: add **output devices**, virtual OpenRGB devices whose colours go out as Art-Net
  to real DMX lights (pars, pixel bars, an Art-Net node). Effects, profiles and other plugins
  drive them like any other device, the way OpenRGB's own E1.31 and serial DMX devices work.

It runs inside OpenRGB, written in safe Rust with
[openrgb-plugin-rs](https://github.com/Bluscream/openrgb-plugin-rs): no SDK server to enable, no
second program, no web UI. It is a port of
[artnet-to-openrgb](https://github.com/naileclevrai/artnet-to-openrgb) (MIT), a Node.js bridge
that talks to OpenRGB's SDK server.

> [!NOTE]
> This project was written largely by AI coding agents (Anthropic's Claude) under the maintainer's direction and review. It has unit tests and was run in a separate OpenRGB 1.1 on Windows with demo devices and DMX over loopback. It has not been tried with a real lighting console, Art-Net node or DMX light, so expect rough edges; issues and reports are welcome.

<details><summary><b>Click to show the screenshots</b></summary>

<table>
<tr><td width="50%" valign="top"><sub>DMX in</sub><br><b>Fixtures on demo devices, with live Art-Net and sACN</b><br><a href="docs/screenshots/tab-artnet.png"><img src="docs/screenshots/tab-artnet.png" alt="The DMX in page" width="100%"></a></td><td width="50%" valign="top"><sub>DMX out</sub><br><b>Output devices: a par and a pixel bar</b><br><a href="docs/screenshots/tab-artnet-out.png"><img src="docs/screenshots/tab-artnet-out.png" alt="The DMX out page" width="100%"></a></td></tr>
<tr><td width="50%" valign="top"><sub>OpenRGB</sub><br><b>Output devices in OpenRGB's device list</b><br><a href="docs/screenshots/devices.png"><img src="docs/screenshots/devices.png" alt="Output devices in the device list" width="100%"></a></td><td width="50%" valign="top"><sub>OpenRGB</sub><br><b>The plugin's entry in Settings > Plugins</b><br><a href="docs/screenshots/plugin-list.png"><img src="docs/screenshots/plugin-list.png" alt="The plugin's entry in Settings > Plugins" width="100%"></a></td></tr>
</table>

Regenerate with `pwsh tools/screenshots.ps1 -ExtraPlugins <path to openrgb_kitchen_sink_plugin.dll>` after a release build. It runs a separate OpenRGB with a throwaway configuration, the kitchen-sink plugin's demo devices and placeholder fixtures, and feeds it test DMX over loopback (`tools/screenshots/dmx-sender.ps1`), so nothing personal shows up and no real device changes.

</details>

## What it does

- **Inputs**: Art-Net `ArtDmx` on UDP 6454 (port configurable), optionally shown only on
  `ArtSync`; sACN on UDP 5568, joining the universes your sACN fixtures use (multicast and
  unicast; priorities, sequence numbers, merging and E1.31 synchronisation are handled by the
  [`sacn`](https://crates.io/crates/sacn) crate). Both sockets use address reuse, so other DMX
  software on the PC can listen on the same ports. On Windows that shares broadcast and
  multicast traffic only: Art-Net sent *unicast* to this PC reaches just one of the programs
  listening, so point the sender at broadcast, or keep one Art-Net receiver per PC. Only the
  universes your fixtures use are kept; others are listed in the live monitor (up to 16) but
  their data is dropped.
- **Fixtures**: a device or one of its zones, a protocol, one or more universes (channel 513 is
  channel 1 of the second), a first channel, a colour order (RGB, RBG, GRB, GBR, BRG, BGR) and
  a mapping:
  - *Linear*: each LED takes *Channels per LED* channels from the first channel on (3 for plain
    RGB). *Colour from* is where red sits among them, *Dimmer at* an optional dimmer channel
    that scales the colour. A console fixture with Dimmer, R, G, B, Shutter is 5 per LED, colour
    from 2, dimmer at 1; shutter and strobe channels are ignored.
  - *Custom*: a list of `{"led": n, "channels": [r, g, b]}` per LED, optionally with
    `"dimmer": channel` (LED 0 is the first LED of the zone). "Fill the custom patch from the
    first channel" writes the linear patch there to start from. LEDs without an entry stay
    black.
- **Output**: devices are switched to their Direct mode once; colours are written at most
  *Most updates* times a second (default 30), only for fixtures whose colours changed, with
  one hardware update per device and frame.
- **The tab**: inputs and the fixture editor on the left; the fixture list and a live monitor
  (packets and updates per second, the universes that send, their first channels, problems) on
  the right. Both dividers drag, and the layout is kept. Click a fixture to edit it, untick it
  to leave its LEDs alone. Notes under the list name fixtures whose device is missing, fixtures
  that need more universes than they list and channels two fixtures share.
- Devices are found again by name, location and serial after OpenRGB restarts or rescans.

### Output devices ("DMX out")

- Each one has a name, a number of LEDs (one per fixture or pixel), a target, a universe and a
  first channel, and the
  same channel layout as fixtures: channels per LED, colour position, an optional dimmer channel
  (sent at full) and a value for the remaining channels (shutter, strobe: often 255 opens the
  shutter). The grandMA2-style Dimmer, R, G, B, Shutter par is 5 per LED, colour from 2,
  dimmer at 1, other channels 255.
- The target is the node's IP address (best), your network's broadcast address (e.g.
  `192.168.1.255`), or a host name, each optionally with `:port`. Host names are looked up in
  the background and retried every 15 seconds until they resolve; IP addresses are used at
  once. An empty target sends to `255.255.255.255`, which Windows puts out on one network
  adapter only (possibly a VPN's): prefer the node's address or your network's broadcast
  address.
- Channels past 512 continue in the next universe. Devices sending to the same target and
  universe share one frame, so two pars on one universe do not blank each other.
- Frames go out when the colours change (at most *Most updates* per second) and again every
  second without changes, as Art-Net nodes expect. The page shows how many frames go out.
- Output devices appear in OpenRGB with the vendor "Art-Net" and the serial
  `artnet-out:<name>`; unticking one removes it. They are not offered as fixture devices, and
  the Art-Net input ignores the plugin's own frames, so DMX in cannot feed back into DMX out.

## Profiles

Tick the plugin under "Include In Profile" when saving an OpenRGB profile and the profile stores
whether DMX drives the LEDs and which fixtures are on:
`{"version":1,"active":true,"enabled":["Keyboard"]}`. Loading it switches those (fixtures added
later are switched off). The patch and the network settings stay in the plugin settings.

## Install

From the latest release (Windows x64 builds only so far; on other systems the script says so and
stops):

```powershell
# PowerShell (Windows PowerShell 5.1 or PowerShell 7)
irm https://raw.githubusercontent.com/Bluscream/openrgb-artnet-plugin-rs/main/tools/install.ps1 | iex
```

```sh
# sh (Git Bash / MSYS2 on Windows; Linux and macOS once builds exist)
curl -fsSL https://raw.githubusercontent.com/Bluscream/openrgb-artnet-plugin-rs/main/tools/install.sh | sh
```

The scripts verify the download against the release's `SHA256SUMS` and copy the DLL into OpenRGB's
plugins folder (`%APPDATA%\OpenRGB\plugins`, elsewhere `$XDG_CONFIG_HOME/OpenRGB/plugins` or
`~/.config/OpenRGB/plugins`). If OpenRGB is running they ask whether to restart it (default no).
Options: `-PluginsDir <dir>` / `--plugins-dir <dir>`, `-Yes` / `--yes` (restart without asking),
`-NoRestart` / `--no-restart`.

Or by hand: download
**[openrgb_artnet_plugin-windows-x64.zip](https://github.com/Bluscream/openrgb-artnet-plugin-rs/releases/latest/download/openrgb_artnet_plugin-windows-x64.zip)**,
copy `openrgb_artnet_plugin.dll` into the plugins folder and restart OpenRGB.

Needs OpenRGB **1.1** (plugin API 5). The release is built with Qt 6.8.3 and MSVC, like official
OpenRGB 1.1 for Windows.

## Settings

Everything is set in the tab and stored in `OpenRGB.json` under `ArtnetPlugin`:

| Key | Default | Meaning |
|---|---|---|
| `active` | `true` | drive the fixtures' LEDs; off leaves every device alone |
| `artnet`, `artnet_port` | `true`, `6454` | receive Art-Net, and its UDP port |
| `artnet_sync` | `false` | show Art-Net frames only when `ArtSync` arrives |
| `sacn`, `sacn_interface` | `true`, empty | receive sACN, and the IPv4 address of the interface to do it on (empty: the default one) |
| `max_fps` | `30` | most LED updates and output frames per second (1-120) |
| `fixtures` | `[]` | the "DMX in" fixtures |
| `outputs` | `[]` | the "DMX out" devices |

The tab's column and row sizes are stored there too. Stored settings that cannot be read are copied
to an `ArtnetPlugin-unreadable-<time>.json` file next to OpenRGB's configuration.

## Limits

- Not tried with real DMX hardware or a lighting console, only with test frames on one PC.
- DMX out sends Art-Net only, not sACN.
- Shutter and strobe channels are ignored on input; colours are 8-bit RGB (no white, amber or 16-bit
  channels).
- Windows x64 builds only. The Linux build is untested.

## Differences from artnet-to-openrgb

- Runs in OpenRGB: no SDK server, reconnect loop, web server or `config.json`; settings live in
  OpenRGB's settings and the tab replaces the web UI.
- Devices are matched by name, location and serial, not by their position in OpenRGB's list,
  which changes when hardware is added.
- A universe nothing was received on reads as 0. artnet-to-openrgb falls back to the latest
  universe of the protocol, which hides a wrong universe number; here the live monitor shows
  which universes arrive.
- GBR and BRG follow their names (GBR = green, blue, red channels); artnet-to-openrgb has the
  two swapped.
- The Art-Net universe filter and the sACN universe list are gone: each fixture names its
  universes, and sACN joins exactly those.
- Custom patches use LED numbers within the zone, not within the device.
- Added: output devices (artnet-to-openrgb only receives).
- Not ported: the patch editor's grid and JSON import/export (the custom patch is edited as
  JSON in the tab), Docker files and the device-listing CLI (the device dropdown shows the
  devices and zones).

## Build

Needs the MSVC Rust toolchain on Windows (GCC/Clang on Linux) and **Qt 6 matching your OpenRGB**
(official OpenRGB 1.1 for Windows: Qt 6.8.3, `win64_msvc2022_64`):

```sh
QMAKE=/path/to/Qt/6.8.3/<kit>/bin/qmake cargo build --release
```

The plugin is `target/release/openrgb_artnet_plugin.dll` (Linux: `libopenrgb_artnet_plugin.so`).

"DMX out" is the cargo feature `dmx-out`, on by default. For a plugin that only receives DMX,
build with `--no-default-features`: the output devices, the sender, the "DMX out" page and the
filter for the plugin's own frames are left out, and the tab shows the "DMX in" page alone.
Output devices stored by a full build are kept in the settings untouched.

Checks: `cargo fmt --all --check`, `cargo clippy --workspace --all-targets` (pedantic, zero
warnings) and `cargo test --workspace`, each also with `--no-default-features`. The plugin's tests link the Qt shim, so put Qt's `bin`
directory on `PATH` when running them on Windows. `crates/core` (DMX input, mapping and the
engine, no Qt or OpenRGB) builds and tests on its own.

## Logos and trademarks

The plugin icon (`docs/icon.png`, regenerated by `tools/icon/make-icon.ps1`) combines:

- The OpenRGB logo (256 px image of `qt/OpenRGB.ico` from [OpenRGB](https://gitlab.com/CalcProgrammer1/OpenRGB), GPL-2.0), unmodified apart from scaling. It belongs to the OpenRGB project and is used here only to identify what the plugin is for.
- The [Rust logo](https://github.com/rust-lang/rust-artwork/tree/master/logo) (`rust-logo.svg`) by the Rust Foundation, licensed [CC-BY 4.0](https://creativecommons.org/licenses/by/4.0/); changed: recoloured to Rust orange (#CE422B), rotated and scaled (`tools/icon/make-badge.ps1`). Rust and the Rust logo are trademarks of the Rust Foundation; this project is not official or endorsed by the Rust Project.

## License

The source is [0BSD](LICENSE): use it for anything, no attribution needed. The logos in `tools/icon` and `docs/icon.png` keep their own licences (see *Logos and trademarks*). The behaviour follows [artnet-to-openrgb](https://github.com/naileclevrai/artnet-to-openrgb) (MIT); no code was copied from it.

Built plugins are a different matter: the DLL / .so links OpenRGB's GPL-2.0-or-later plugin interface (vendored in [openrgb-plugin-rs](https://github.com/Bluscream/openrgb-plugin-rs)) and Qt (LGPL-3.0), and is loaded into OpenRGB (GPL-2.0-or-later). Whoever distributes a built plugin should treat the binary as GPL-2.0-or-later and comply with the Qt licence. This is a summary, not legal advice.
