//! The plugin against a fake OpenRGB: tab events in, settings, UI updates and LED writes out.

use super::*;
use openrgb_plugin::Backend;
use serde_json::{Value, json};
use std::sync::Arc;
use std::time::{Duration, Instant};

#[derive(Default)]
struct Fake {
    settings: Mutex<String>,
    ui: Mutex<Vec<String>>,
    modes: Mutex<Vec<(u64, String)>>,
    leds: Mutex<Vec<(u64, u32, Vec<u32>)>>,
    /// Devices the plugin created: (rust id, spec JSON).
    created: Mutex<Vec<(u64, String)>>,
    /// Host ids of removed devices.
    removed: Mutex<Vec<u64>>,
    /// What every created device reports as its colours.
    device_colors: Mutex<Vec<u32>>,
    /// Host ids of redescribed devices.
    updated: Mutex<Vec<u64>>,
}

/// Host ids handed out for created devices: the rust id plus this.
const HOST_ID_OFFSET: u64 = 1000;

struct FakeBackend(Arc<Fake>);

/// A keyboard (id 5, 10 LEDs: "Keys" 0-5, "Logo" 6-9) in its Static mode.
const CONTROLLERS: &str = r#"[{"id":5,"name":"Keyboard","location":"HID: kbd","leds":10,
    "modes":["Static","Direct"],"active_mode":0,
    "zones":[{"name":"Keys","start":0,"leds":6},{"name":"Logo","start":6,"leds":4}]}]"#;

impl Backend for FakeBackend {
    fn log(&self, _: LogLevel, _: &str) {}
    fn settings(&self) -> String {
        let s = self.0.settings.lock().unwrap().clone();
        if s.is_empty() { "{}".into() } else { s }
    }
    fn set_settings(&self, json: &str) {
        json.clone_into(&mut self.0.settings.lock().unwrap());
    }
    fn device_create(&self, spec: &str, rust_id: u64) -> Option<u64> {
        self.0
            .created
            .lock()
            .unwrap()
            .push((rust_id, spec.to_owned()));
        Some(rust_id + HOST_ID_OFFSET)
    }
    fn device_update(&self, id: u64, _: &str) {
        self.0.updated.lock().unwrap().push(id);
    }
    fn device_remove(&self, id: u64) {
        self.0.removed.lock().unwrap().push(id);
    }
    fn device_colors(&self, _: u64) -> Vec<u32> {
        self.0.device_colors.lock().unwrap().clone()
    }
    fn device_set_colors(&self, _: u64, _: &[u32]) {}
    fn ui_update(&self, json: &str) {
        self.0.ui.lock().unwrap().push(json.to_owned());
    }
    fn controllers(&self) -> String {
        CONTROLLERS.into()
    }
    fn controller_set_mode(&self, id: u64, name: &str) -> bool {
        self.0.modes.lock().unwrap().push((id, name.to_owned()));
        true
    }
    fn controller_set_leds(&self, id: u64, start: u32, colors: &[u32]) {
        self.0
            .leds
            .lock()
            .unwrap()
            .push((id, start, colors.to_vec()));
    }
}

/// A loaded plugin on a free Art-Net port, with sACN off so no multicast group is joined.
fn loaded() -> (ArtnetPlugin, Arc<Fake>) {
    let fake = Arc::new(Fake::default());
    let port = std::net::UdpSocket::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    *fake.settings.lock().unwrap() = json!({"sacn": false, "artnet_port": port}).to_string();
    let plugin = ArtnetPlugin::default();
    plugin.load(Host::new(Box::new(FakeBackend(fake.clone()))));
    (plugin, fake)
}

fn event(id: &str, kind: &str, extra: &Value) -> Event {
    let mut e = json!({"id": id, "event": kind, "values": {}});
    if let (Some(e), Some(extra)) = (e.as_object_mut(), extra.as_object()) {
        e.extend(extra.clone());
    }
    serde_json::from_value(e).unwrap()
}

fn stored(fake: &Fake) -> Value {
    serde_json::from_str(&fake.settings.lock().unwrap()).unwrap()
}

fn ui(fake: &Fake) -> String {
    fake.ui.lock().unwrap().join("\n")
}

/// The editor's values for a keyboard "Logo" fixture on Art-Net universe 0.
fn logo_values() -> Value {
    json!({"fx_name": "Logo", "fx_device": 1, "fx_zone": 2, "fx_protocol": 0,
           "fx_universes": "0", "fx_start": 4, "fx_order": 2, "fx_mapping": 0, "fx_pixels": ""})
}

#[test]
fn saving_a_fixture_stores_it_sets_direct_mode_and_drives_the_zone() {
    let (plugin, fake) = loaded();
    plugin.on_ui_event(event(
        form::FX_SAVE,
        "clicked",
        &json!({"values": logo_values()}),
    ));

    let s = stored(&fake);
    let f = &s["fixtures"][0];
    assert_eq!(f["name"], "Logo");
    assert_eq!(f["device"], "Keyboard|HID: kbd|");
    assert_eq!(f["zone"], 1);
    assert_eq!(f["dmx_start"], 4);
    assert_eq!(f["color_order"], "GRB");
    assert!(ui(&fake).contains(r#"Saved \"Logo\"."#), "{}", ui(&fake));
    assert!(fake.modes.lock().unwrap().contains(&(5, "Direct".into())));

    // The engine paints the zone (LEDs 6-9) black at once.
    let deadline = Instant::now() + Duration::from_secs(3);
    while fake.leds.lock().unwrap().is_empty() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    let leds = fake.leds.lock().unwrap().clone();
    assert_eq!(leds.first(), Some(&(5, 6, vec![0; 4])));
    plugin.unload();
}

#[test]
fn invalid_fixtures_are_refused_with_a_reason() {
    let (plugin, fake) = loaded();
    let mut values = logo_values();
    values["fx_name"] = json!(" ");
    plugin.on_ui_event(event(form::FX_SAVE, "clicked", &json!({"values": values})));
    let mut values = logo_values();
    values["fx_device"] = json!(0);
    plugin.on_ui_event(event(form::FX_SAVE, "clicked", &json!({"values": values})));
    let mut values = logo_values();
    values["fx_pixels"] = json!("[{\"led\": 1}]");
    plugin.on_ui_event(event(form::FX_SAVE, "clicked", &json!({"values": values})));
    let text = ui(&fake);
    assert!(text.contains("Enter a name."), "{text}");
    assert!(text.contains("Choose a device."), "{text}");
    assert!(text.contains("The custom patch is not valid"), "{text}");
    assert_eq!(stored(&fake).get("fixtures"), None, "nothing was saved");
    plugin.unload();
}

#[test]
fn clicking_toggling_and_removing_fixtures() {
    let (plugin, fake) = loaded();
    plugin.on_ui_event(event(
        form::FX_SAVE,
        "clicked",
        &json!({"values": logo_values()}),
    ));
    plugin.on_ui_event(event(form::FIXTURES, "clicked", &json!({"key": "Logo"})));
    assert!(ui(&fake).contains(r#"Editing \"Logo\"."#));

    // Renaming the fixture being edited keeps one fixture.
    let mut values = logo_values();
    values["fx_name"] = json!("Badge");
    plugin.on_ui_event(event(form::FX_SAVE, "clicked", &json!({"values": values})));
    assert_eq!(stored(&fake)["fixtures"].as_array().unwrap().len(), 1);
    assert_eq!(stored(&fake)["fixtures"][0]["name"], "Badge");

    plugin.on_ui_event(event(
        form::FIXTURES,
        "toggled",
        &json!({"key": "Badge", "checked": false}),
    ));
    assert_eq!(stored(&fake)["fixtures"][0]["enabled"], false);

    plugin.on_ui_event(event(
        form::FX_REMOVE,
        "clicked",
        &json!({"values": {"fx_name": "Badge"}}),
    ));
    assert_eq!(stored(&fake)["fixtures"], json!([]));
    plugin.unload();
}

#[test]
fn five_channel_pars_save_and_fill_with_their_dimmer() {
    let (plugin, fake) = loaded();
    let mut values = logo_values();
    values["fx_stride"] = json!(5);
    values["fx_color_at"] = json!(2);
    values["fx_dimmer_at"] = json!(1);
    plugin.on_ui_event(event(form::FX_SAVE, "clicked", &json!({"values": values})));
    let f = &stored(&fake)["fixtures"][0];
    assert_eq!(
        (&f["channels_per_led"], &f["color_at"], &f["dimmer_at"]),
        (&json!(5), &json!(2), &json!(1))
    );
    assert!(
        ui(&fake).contains("from 4, 5 per LED, dimmer"),
        "{}",
        ui(&fake)
    );

    values["fx_start"] = json!(1);
    plugin.on_ui_event(event(form::FX_FILL, "clicked", &json!({"values": values})));
    assert!(
        ui(&fake).contains(r#"{\"led\":1,\"channels\":[7,8,9],\"dimmer\":6}"#),
        "{}",
        ui(&fake)
    );

    // A dimmer on a colour channel, or too few channels per LED, is refused.
    values["fx_dimmer_at"] = json!(3);
    plugin.on_ui_event(event(form::FX_SAVE, "clicked", &json!({"values": values})));
    values["fx_dimmer_at"] = json!(1);
    values["fx_stride"] = json!(3);
    plugin.on_ui_event(event(form::FX_SAVE, "clicked", &json!({"values": values})));
    let text = ui(&fake);
    assert!(text.contains("The dimmer cannot be one of the three colour channels."));
    assert!(
        text.contains("Channels per LED must be at least 4"),
        "{text}"
    );
    assert_eq!(stored(&fake)["fixtures"][0]["channels_per_led"], 5);
    plugin.unload();
}

#[test]
fn fill_writes_the_linear_patch_of_the_chosen_zone() {
    let (plugin, fake) = loaded();
    plugin.on_ui_event(event(
        form::FX_FILL,
        "clicked",
        &json!({"values": {"fx_device": 1, "fx_zone": 2, "fx_start": 10}}),
    ));
    let text = ui(&fake);
    assert!(
        text.contains(r#"{\"led\":3,\"channels\":[19,20,21]}"#),
        "{text}"
    );
    assert!(text.contains("Filled 4 LEDs from channel 10."), "{text}");
    plugin.unload();
}

#[test]
fn device_and_protocol_choices_update_the_editor() {
    let (plugin, fake) = loaded();
    plugin.on_ui_event(event(form::FX_DEVICE, "changed", &json!({"value": 1})));
    assert!(ui(&fake).contains(r#""options":["Whole device","Keys (6 LEDs)","Logo (4 LEDs)"]"#));
    plugin.on_ui_event(event(
        form::FX_PROTOCOL,
        "changed",
        &json!({"value": 1, "values": {"fx_universes": "0"}}),
    ));
    assert!(
        ui(&fake).contains(r#"{"id":"fx_universes","value":"1"}"#),
        "{}",
        ui(&fake)
    );
    plugin.unload();
}

#[test]
fn splitters_and_inputs_are_saved() {
    let (plugin, fake) = loaded();
    plugin.on_ui_event(event(
        form::COLUMNS,
        "resized",
        &json!({"value": [400, 900]}),
    ));
    plugin.on_ui_event(event(form::ROWS, "resized", &json!({"value": [200, 300]})));
    plugin.on_ui_event(event(
        form::SAVE,
        "clicked",
        &json!({"values": {"active": false, "max_fps": 500, "sacn_interface": "nope"}}),
    ));
    let s = stored(&fake);
    assert_eq!(s["tab_columns"], json!([400, 900]));
    assert_eq!(s["tab_rows"], json!([200, 300]));
    assert_eq!(s["active"], false);
    assert_eq!(s["max_fps"], 120);
    let text = ui(&fake);
    assert!(text.contains("Paused"), "{text}");
    assert!(text.contains("is not an IPv4 address"), "{text}");

    #[cfg(feature = "dmx-out")]
    let input = {
        plugin.on_ui_event(event(
            out_tab::OUT_COLUMNS,
            "resized",
            &json!({"value": [350, 700]}),
        ));
        assert_eq!(stored(&fake)["out_columns"], json!([350, 700]));
        let form = serde_json::to_value(plugin.ui().unwrap()).unwrap();
        let pages = &form["items"][0]["pages"];
        assert_eq!(pages[1]["title"], "DMX out");
        assert_eq!(pages[1]["items"][0]["sizes"], json!([350, 700]));
        pages[0]["items"][0].clone()
    };
    // Without "DMX out" the tab is the "DMX in" page alone.
    #[cfg(not(feature = "dmx-out"))]
    let input = serde_json::to_value(plugin.ui().unwrap()).unwrap()["items"][0].clone();
    assert_eq!(input["sizes"], json!([400, 900]));
    assert_eq!(input["items"][1]["sizes"], json!([200, 300]));
    plugin.unload();
}

/// The grandMA2 par as an output device, sent to a socket of this test.
#[cfg(feature = "dmx-out")]
fn par_values(port: u16) -> Value {
    json!({"out_name": "Par", "out_leds": 2, "out_target": format!("127.0.0.1:{port}"),
           "out_universe": 3, "out_start": 1, "out_stride": 5, "out_color_at": 2,
           "out_dimmer_at": 1, "out_others": 255, "out_order": 0})
}

#[cfg(feature = "dmx-out")]
#[test]
fn output_devices_appear_in_openrgb_and_send_their_colours() {
    let rx = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    rx.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
    let port = rx.local_addr().unwrap().port();
    let (plugin, fake) = loaded();
    plugin.on_ui_event(event(
        out_tab::OUT_SAVE,
        "clicked",
        &json!({"values": par_values(port)}),
    ));
    assert!(ui(&fake).contains(r#"Saved \"Par\"."#), "{}", ui(&fake));
    let s = stored(&fake);
    assert_eq!(s["outputs"][0]["name"], "Par");
    assert_eq!(s["outputs"][0]["dimmer_at"], 1);
    let created = fake.created.lock().unwrap().clone();
    assert_eq!(created.len(), 1);
    assert!(
        created[0].1.contains(r#""serial":"artnet-out:Par""#),
        "{}",
        created[0].1
    );

    // OpenRGB (an effect, a profile, another plugin) sets the two LEDs.
    *fake.device_colors.lock().unwrap() = vec![
        Color::new(10, 20, 30).to_openrgb(),
        Color::new(40, 50, 60).to_openrgb(),
    ];
    let host = plugin.state().host.clone().unwrap();
    host.device_changed(created[0].0);

    let deadline = Instant::now() + Duration::from_secs(3);
    let mut buf = [0u8; 1024];
    loop {
        let (n, _) = rx.recv_from(&mut buf).unwrap();
        let Some(artnet_core::artnet::Packet::Dmx { universe, data }) =
            artnet_core::artnet::parse(&buf[..n])
        else {
            continue;
        };
        assert_eq!(universe, 3);
        // Dimmer, R, G, B, shutter for each par.
        if data[..10] == [255, 10, 20, 30, 255, 255, 40, 50, 60, 255] {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "colours never sent: {:?}",
            &data[..10]
        );
    }

    // Unticking removes the device from OpenRGB.
    plugin.on_ui_event(event(
        out_tab::OUTPUTS,
        "toggled",
        &json!({"key": "Par", "checked": false}),
    ));
    assert_eq!(
        *fake.removed.lock().unwrap(),
        [created[0].0 + HOST_ID_OFFSET]
    );
    assert_eq!(stored(&fake)["outputs"][0]["enabled"], false);
    plugin.unload();
}

/// Regression: any change to one output device recreated all of them (black, new handles).
#[cfg(feature = "dmx-out")]
#[test]
fn changing_one_output_leaves_the_others_and_updates_in_place() {
    let (plugin, fake) = loaded();
    let save = |values: Value| {
        plugin.on_ui_event(event(
            out_tab::OUT_SAVE,
            "clicked",
            &json!({"values": values}),
        ));
    };
    let mut bar = par_values(16_999);
    bar["out_name"] = json!("Bar");
    save(par_values(16_999));
    plugin.on_ui_event(event(out_tab::OUT_NEW, "clicked", &json!({})));
    save(bar.clone());
    assert_eq!(fake.created.lock().unwrap().len(), 2);

    // A new universe for "Bar": redescribed in place, "Par" untouched, nothing removed.
    bar["out_universe"] = json!(9);
    plugin.on_ui_event(event(out_tab::OUTPUTS, "clicked", &json!({"key": "Bar"})));
    save(bar);
    assert_eq!(fake.created.lock().unwrap().len(), 2, "nothing recreated");
    assert_eq!(*fake.removed.lock().unwrap(), Vec::<u64>::new());
    let bar_id = fake.created.lock().unwrap()[1].0 + HOST_ID_OFFSET;
    assert_eq!(*fake.updated.lock().unwrap(), [bar_id]);

    // A new update rate changes no device.
    plugin.on_ui_event(event(
        form::SAVE,
        "clicked",
        &json!({"values": {"max_fps": 10}}),
    ));
    assert_eq!(fake.created.lock().unwrap().len(), 2);
    assert_eq!(fake.updated.lock().unwrap().len(), 1);
    plugin.unload();
    assert_eq!(fake.removed.lock().unwrap().len(), 2, "unload removes both");
}

#[cfg(feature = "dmx-out")]
#[test]
fn output_editor_refuses_bad_input_and_loads_devices() {
    let (plugin, fake) = loaded();
    let mut values = par_values(6454);
    values["out_dimmer_at"] = json!(2);
    plugin.on_ui_event(event(
        out_tab::OUT_SAVE,
        "clicked",
        &json!({"values": values}),
    ));
    let mut values = par_values(6454);
    values["out_target"] = json!("two words");
    plugin.on_ui_event(event(
        out_tab::OUT_SAVE,
        "clicked",
        &json!({"values": values}),
    ));
    let text = ui(&fake);
    assert!(text.contains("The dimmer cannot be one of the three colour channels."));
    assert!(
        text.contains(r#"\"two words\" is not an address."#),
        "{text}"
    );
    assert_eq!(stored(&fake).get("outputs"), None, "nothing was saved");

    plugin.on_ui_event(event(
        out_tab::OUT_SAVE,
        "clicked",
        &json!({"values": par_values(6454)}),
    ));
    plugin.on_ui_event(event(out_tab::OUTPUTS, "clicked", &json!({"key": "Par"})));
    assert!(
        ui(&fake).contains(r#"{"id":"out_stride","value":5}"#),
        "{}",
        ui(&fake)
    );
    plugin.on_ui_event(event(
        out_tab::OUT_REMOVE,
        "clicked",
        &json!({"values": {"out_name": "Par"}}),
    ));
    assert_eq!(stored(&fake)["outputs"], json!([]));
    plugin.unload();
}

#[test]
fn profiles_switch_fixtures() {
    let (plugin, fake) = loaded();
    plugin.on_ui_event(event(
        form::FX_SAVE,
        "clicked",
        &json!({"values": logo_values()}),
    ));
    let saved = plugin.on_profile_save();
    assert_eq!(saved["enabled"], json!(["Logo"]));
    plugin.on_profile_load(json!({"version": 1, "active": true, "enabled": []}));
    assert_eq!(stored(&fake)["fixtures"][0]["enabled"], false);
    plugin.on_profile_load(saved);
    assert_eq!(stored(&fake)["fixtures"][0]["enabled"], true);
    plugin.on_profile_load(Value::Null);
    plugin.unload();
}
