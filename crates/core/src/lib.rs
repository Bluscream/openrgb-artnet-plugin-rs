//! DMX input (Art-Net, sACN) and fixture-to-LED mapping for openrgb-artnet-plugin-rs.
//!
//! No Qt and no OpenRGB here: the plugin supplies the devices as [`fixture::Target`]s and
//! receives colours through [`engine::Output`], so everything in this crate runs and tests on
//! its own.

pub mod artnet;
pub mod dmx;
pub mod e131;
pub mod engine;
pub mod fixture;
pub mod input;
#[cfg(feature = "output")]
pub mod output;
pub mod problems;
#[cfg(feature = "output")]
pub mod sender;

pub use dmx::{Protocol, UniverseId};
pub use engine::{ArtnetConfig, Config, Engine, Output, SacnConfig, Status};
pub use fixture::{ColorOrder, Compiled, Fixture, Mapping, Pixel, Rgb, Target};
#[cfg(feature = "output")]
pub use output::OutputDevice;
#[cfg(feature = "output")]
pub use sender::{SendStatus, Sender};
