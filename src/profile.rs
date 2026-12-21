//! What this plugin stores in an OpenRGB profile: whether DMX drives the LEDs, and which
//! fixtures. Fixture setup and network settings stay in the plugin settings: profiles get
//! copied and shared, and a profile should switch behaviour, not rewire the patch.

use crate::settings::Settings;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The format version written by this release.
pub const VERSION: u32 = 1;

/// `{"version":1,"active":true,"enabled":["Keyboard"]}`
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProfileData {
    pub version: u32,
    /// Drive the fixtures' LEDs.
    pub active: bool,
    /// Names of the fixtures that are on; the others are off.
    pub enabled: Vec<String>,
}

/// The payload for `settings`.
pub fn save(settings: &Settings) -> Value {
    serde_json::to_value(ProfileData {
        version: VERSION,
        active: settings.active,
        enabled: settings
            .fixtures
            .iter()
            .filter(|f| f.enabled)
            .map(|f| f.name.clone())
            .collect(),
    })
    .unwrap_or_default()
}

/// `settings` with a profile's choices applied. Fixtures the profile does not know (added
/// after it was saved) are switched off.
///
/// # Errors
/// A message for the log when the data is absent, malformed or from an unknown version.
pub fn apply(settings: &Settings, data: &Value) -> Result<Settings, String> {
    if data.is_null() {
        return Err("the profile has no data for this plugin".into());
    }
    let parsed: ProfileData =
        serde_json::from_value(data.clone()).map_err(|e| format!("invalid profile data: {e}"))?;
    if parsed.version != VERSION {
        return Err(format!("unsupported profile version {}", parsed.version));
    }
    let mut out = settings.clone();
    out.active = parsed.active;
    for f in &mut out.fixtures {
        f.enabled = parsed.enabled.contains(&f.name);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use artnet_core::Fixture;
    use serde_json::json;

    fn settings() -> Settings {
        let fixture = |name: &str, enabled| Fixture {
            name: name.into(),
            device: "secret-location".into(),
            enabled,
            ..Fixture::default()
        };
        Settings {
            fixtures: vec![fixture("Keys", true), fixture("Strip", false)],
            sacn_interface: "192.0.2.7".into(),
            ..Settings::default()
        }
    }

    #[test]
    fn round_trip_and_nothing_but_switches() {
        let s = settings();
        let saved = save(&s);
        assert_eq!(
            saved,
            json!({"version": 1, "active": true, "enabled": ["Keys"]})
        );
        assert!(!saved.to_string().contains("192.0.2.7"));
        assert!(!saved.to_string().contains("secret-location"));
        assert_eq!(apply(&s, &saved).unwrap(), s);
    }

    #[test]
    fn applies_switches_and_turns_off_unknown_fixtures() {
        let out = apply(
            &settings(),
            &json!({"version": 1, "active": false, "enabled": ["Strip"]}),
        )
        .unwrap();
        assert!(!out.active);
        assert!(!out.fixtures[0].enabled && out.fixtures[1].enabled);
    }

    #[test]
    fn invalid_data_is_rejected() {
        for bad in [
            Value::Null,
            json!(1),
            json!({}),
            json!({"version": 1, "active": true}),
            json!({"version": 2, "active": true, "enabled": []}),
        ] {
            assert!(apply(&settings(), &bad).is_err(), "accepted {bad}");
        }
    }
}
