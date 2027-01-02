//! The demo's Logitech, Razer, Corsair, SteelSeries, HyperX, Wooting, Keychron and small makers' devices that are not
//! in the device base: made up, they keep what the window gives them and nothing else.

use rigsapp_ipc::{
    ButtonAction, CORSAIR_BUTTONS, CORSAIR_DIAL_LEFT, CORSAIR_DIAL_RIGHT, CORSAIR_KEYS, ControlJob, DeviceControl,
    DeviceDepth, DeviceLight, DeviceLighting, DeviceSetting, KEPT_FN_KEYS, KEPT_KEYS, KeyTravel, LightingEffect,
    LogitechDetails, LogitechDevice, LogitechEdit, RAZER_BUTTONS, RAZER_HYPERSHIFT, RAZER_KEYS, RECORD_KEY, ReplyBody,
    RequestBody, SMALL_BUTTONS, STEELSERIES_BUTTONS, SettingKind, THUMB_WHEEL, game_key,
};

fn setting(id: &str, kind: SettingKind) -> DeviceSetting {
    DeviceSetting {
        setting: id.to_owned(),
        detail: 0,
        kind,
    }
}

fn switch(id: &str, on: bool) -> DeviceSetting {
    setting(id, SettingKind::Switch { on })
}

fn choice(id: &str, values: &[i32], value: i32) -> DeviceSetting {
    let values = values.to_vec();
    setting(id, SettingKind::Choice { values, value })
}

fn range(id: &str, (min, max, step): (i32, i32, i32), value: i32) -> DeviceSetting {
    setting(id, SettingKind::Range { min, max, step, value })
}

fn device(name: &str, kind: &str, settings: Vec<DeviceSetting>, controls: Vec<DeviceControl>) -> LogitechDetails {
    LogitechDetails {
        device: LogitechDevice {
            key: format!("demo-{}", name.to_lowercase().replace(' ', "-")),
            maker: "Logitech".to_owned(),
            name: name.to_owned(),
            kind: Some(kind.to_owned()),
            base: None,
            connected: true,
        },
        settings,
        controls,
        lighting: None,
        depth: None,
        keeps: false,
        clicks_only: false,
        single_keys: false,
        guessed: false,
        read_only: false,
        actions: Vec::new(),
        vendor_app: None,
        pending: false,
        not_written: None,
    }
}

fn mx_master() -> LogitechDetails {
    let control = |control, gestures| DeviceControl {
        control,
        gestures,
        job: None,
    };
    let mut controls = vec![
        control(0x52, true),
        control(0x53, true),
        control(0x56, true),
        control(0xC3, true),
        control(0xC4, false),
        control(0x1A0, true),
        control(THUMB_WHEEL, false),
    ];
    controls[2].job = Some(ControlJob {
        press: Some(ButtonAction::Key {
            usage: 0x06,
            modifiers: 1,
        }),
        ..ControlJob::default()
    });
    device(
        "MX Master 4",
        "mouse",
        vec![
            range("dpi", (200, 8000, 50), 1000),
            choice("wheel-mode", &[1, 2], 2),
            range("wheel-release", (0, 50, 1), 16),
            range("wheel-force", (1, 100, 1), 75),
            switch("wheel-high-resolution", true),
            switch("wheel-invert", false),
            switch("thumb-wheel-invert", false),
            range("haptic", (0, 100, 1), 60),
            switch("haptic-battery-saving", true),
            choice("change-host", &[0, 1, 2], 0),
        ],
        controls,
    )
}

/// What the mouse of the mouse page has beyond its profiles.
fn g502_x() -> LogitechDetails {
    let mut mouse = device(
        "G502 X LIGHTSPEED",
        "mouse",
        vec![
            choice("wheel-mode", &[1, 2], 2),
            switch("wheel-invert", false),
            switch("hybrid-switches", true),
        ],
        Vec::new(),
    );
    mouse.device.base = Some("g502x".to_owned());
    mouse
}

fn mx_keys() -> LogitechDetails {
    let control = |control| DeviceControl {
        control,
        gestures: false,
        job: None,
    };
    device(
        "MX Keys S",
        "keyboard",
        vec![
            switch("fn-lock", false),
            choice("backlight", &[255, 1, 3], 1),
            range("backlight-level", (0, 7, 1), 4),
            range("backlight-hands-away", (5, 600, 5), 30),
            range("backlight-hands-near", (5, 600, 5), 60),
            range("backlight-plugged-in", (5, 600, 5), 300),
            switch("disable-caps-lock", false),
            switch("disable-insert", true),
            switch("disable-windows", false),
            choice("os", &[1, 0x20, 0x40, 0x10, 8, 4], 1),
            choice("change-host", &[0, 1, 2], 0),
        ],
        [0xD4, 0xE0, 0x6E, 0x0A, 0x103, 0x108, 0x10A, 0x11C]
            .map(control)
            .to_vec(),
    )
}

fn g733() -> LogitechDetails {
    let light = |zone: u8, detail, color: &str| DeviceSetting {
        detail,
        ..setting(
            &format!("light-{zone}"),
            SettingKind::Light {
                effects: ["off", "fixed", "cycle", "breathing"].map(str::to_owned).to_vec(),
                effect: LightingEffect::Fixed {
                    color: color.to_owned(),
                },
            },
        )
    };
    let bands = [(80, 2), (240, 0), (750, -1), (2200, 1), (6600, 3)];
    let bands = (0u8..).zip(bands).map(|(band, (hertz, gain))| DeviceSetting {
        detail: hertz,
        ..range(&format!("equalizer-{band}"), (-12, 12, 1), gain)
    });
    let mut settings = vec![
        range("sidetone", (0, 100, 1), 20),
        range("auto-off", (0, 255, 1), 30),
        light(0, 3, "7353F0"),
        light(1, 4, "00D2FF"),
    ];
    settings.extend(bands);
    device("G733 Gaming Headset", "headset", settings, Vec::new())
}

fn g915() -> LogitechDetails {
    let control = |control| DeviceControl {
        control,
        gestures: false,
        job: None,
    };
    let keys = (1..=3).flat_map(|set| (1..=5).map(move |key| game_key(set, key)));
    let mut details = device(
        "G915 LIGHTSPEED",
        "keyboard",
        Vec::new(),
        keys.chain([RECORD_KEY]).map(control).collect(),
    );
    let mut light = DeviceLight::Fixed {
        color: "1E5BFF".to_owned(),
        keys: std::collections::BTreeMap::new(),
    };
    // W, A, S and D by their place.
    light.paint(&[23, 1, 19, 4], "FF6A00");
    details.lighting = Some(DeviceLighting {
        effects: ["off", "fixed", "breathing", "cycle", "wave", "ripple"]
            .map(str::to_owned)
            .to_vec(),
        paced: true,
        keys: (1..=45)
            .chain(47..=98)
            .chain(104..=111)
            .chain(153..=158)
            .chain(180..=184)
            .chain([210])
            .collect(),
        country: Some(4),
        light: Some(light),
    });
    details
}

fn made_by(maker: &str, name: &str, kind: &str, settings: Vec<DeviceSetting>, controls: Vec<u16>) -> LogitechDetails {
    let control = |control| DeviceControl {
        control,
        gestures: false,
        job: None,
    };
    let mut details = device(name, kind, settings, controls.into_iter().map(control).collect());
    details.device.maker = maker.to_owned();
    details
}

fn razer(name: &str, kind: &str, settings: Vec<DeviceSetting>, controls: Vec<u16>) -> LogitechDetails {
    made_by("Razer", name, kind, settings, controls)
}

fn razer_lights(keys: Vec<u8>, light: Option<DeviceLight>) -> DeviceLighting {
    DeviceLighting {
        effects: ["off", "fixed", "breathing", "cycle", "wave", "reactive", "starlight"]
            .map(str::to_owned)
            .to_vec(),
        paced: false,
        keys,
        country: None,
        light,
    }
}

fn basilisk() -> LogitechDetails {
    const BUTTONS: [u16; 10] = [2, 3, 4, 5, 0x0F, 0x34, 0x35, 0x60, 0x6A, 0x0E];
    let dpi = |id: &str, value| range(id, (100, 30000, 50), value);
    let settings = vec![
        dpi("dpi", 1600),
        dpi("dpi-vertical", 1600),
        range("dpi-steps", (1, 5, 1), 3),
        dpi("dpi-step-1", 800),
        dpi("dpi-step-2", 1600),
        dpi("dpi-step-3", 3200),
        choice("report-rate", &[125, 500, 1000], 1000),
        range("lift-height", (2, 26, 1), 2),
        range("landing-height", (1, 25, 1), 1),
        range("rotation", (-44, 44, 1), 0),
        choice("dynamic-sensitivity", &[0, 1, 2, 3, 4], 4),
        range("speed-curve-1", (10, 150, 5), 30),
        range("speed-curve-2", (10, 150, 5), 45),
        range("speed-curve-3", (10, 150, 5), 75),
        range("speed-curve-4", (10, 150, 5), 110),
        range("speed-curve-5", (10, 150, 5), 125),
        choice("wheel-mode", &[1, 2], 2),
        switch("wheel-acceleration", false),
        switch("smart-reel", true),
        range("brightness", (0, 100, 1), 80),
        range("auto-sleep", (60, 900, 60), 300),
        range("low-battery", (5, 25, 5), 15),
    ];
    let layers = [RAZER_BUTTONS, RAZER_HYPERSHIFT].into_iter();
    let controls = layers.flat_map(|layer| BUTTONS.map(|button| layer + button)).collect();
    let mut details = razer("Basilisk V3 Pro", "mouse", settings, controls);
    details.lighting = Some(razer_lights(
        Vec::new(),
        Some(DeviceLight::Cycle {
            period_ms: 5000,
            brightness: 100,
        }),
    ));
    details
}

fn huntsman() -> LogitechDetails {
    let keys: Vec<u8> = (1..=45).chain(47..=79).chain([97]).chain(104..=111).collect();
    let settings = vec![
        choice("report-rate", &[125, 500, 1000], 1000),
        choice("last-key-wins", &[0, 1, 2, 3, 4], 0),
        switch("rapid-trigger-continuous", false),
        range("brightness", (0, 100, 1), 100),
    ];
    let controls = keys.iter().map(|&key| RAZER_KEYS + u16::from(key)).collect();
    let mut details = razer("Huntsman V3 Pro TKL", "keyboard", settings, controls);
    details.depth = Some(DeviceDepth {
        travel: 40,
        keys: keys
            .iter()
            .map(|&key| KeyTravel {
                key,
                press: 20,
                rapid: 0,
            })
            .collect(),
    });
    details.lighting = Some(razer_lights(keys, None));
    details
}

fn blackshark() -> LogitechDetails {
    let settings = vec![
        range("sidetone", (0, 15, 1), 3),
        range("auto-off", (0, 60, 5), 15),
        switch("bass-boost", false),
        switch("do-not-disturb", false),
        choice("dongle-light", &[0, 1, 2, 3], 1),
        choice("equalizer-preset", &[0, 7, 8, 9, 255], 8),
    ];
    razer("BlackShark V2 HyperSpeed", "headset", settings, Vec::new())
}

fn corsair_lights(keys: Vec<u8>, light: Option<DeviceLight>) -> DeviceLighting {
    DeviceLighting {
        effects: ["off", "fixed", "breathing", "cycle", "wave"]
            .map(str::to_owned)
            .to_vec(),
        paced: true,
        keys,
        country: None,
        light,
    }
}

fn scimitar() -> LogitechDetails {
    let dpi = |id: &str, value| range(id, (100, 18000, 50), value);
    let settings = vec![
        dpi("dpi", 1600),
        range("dpi-steps", (1, 5, 1), 3),
        dpi("dpi-step-1", 800),
        dpi("dpi-step-2", 1600),
        dpi("dpi-step-3", 3200),
        choice("report-rate", &[125, 250, 500, 1000], 1000),
        choice("lift-off", &[1, 2, 3], 1),
        switch("angle-snapping", false),
        switch("quick-clicks", true),
        range("brightness", (0, 100, 5), 100),
        range("auto-sleep", (60, 3600, 60), 900),
    ];
    // Right, wheel, DPI, profile, and the twelve under the thumb.
    let controls = [2, 3, 6, 10]
        .into_iter()
        .chain(19..=30)
        .map(|role| CORSAIR_BUTTONS + role);
    let mut details = made_by(
        "Corsair",
        "SCIMITAR ELITE WIRELESS",
        "mouse",
        settings,
        controls.collect(),
    );
    details.lighting = Some(corsair_lights(vec![203, 206, 210], None));
    details
}

fn k70_max() -> LogitechDetails {
    let keys: Vec<u8> = (1..=98)
        .chain(104..=110)
        .chain([153, 155, 156, 157, 158, 159, 163, 170])
        .collect();
    let settings = vec![
        choice("report-rate", &[125, 250, 500, 1000, 2000, 4000, 8000], 1000),
        range("brightness", (0, 100, 5), 100),
        switch("disable-windows", false),
        switch("disable-alt-tab", false),
        switch("disable-alt-f4", true),
        switch("disable-shift-tab", false),
    ];
    let controls = keys.iter().map(|&key| CORSAIR_KEYS + u16::from(key));
    let controls = controls.chain([CORSAIR_DIAL_LEFT, CORSAIR_DIAL_RIGHT]).collect();
    let mut details = made_by("Corsair", "K70 MAX", "keyboard", settings, controls);
    details.depth = Some(DeviceDepth {
        travel: 40,
        keys: (keys.iter().filter(|key| **key < 100))
            .map(|&key| KeyTravel {
                key,
                press: 20,
                rapid: 0,
            })
            .collect(),
    });
    details.lighting = Some(corsair_lights(
        keys.into_iter().chain([208]).collect(),
        Some(DeviceLight::Wave {
            period_ms: 5000,
            brightness: 100,
            direction: "right".to_owned(),
        }),
    ));
    details
}

fn maya_x() -> LogitechDetails {
    let colour = |step: u8, color: &str| {
        let effect = LightingEffect::Fixed {
            color: color.to_owned(),
        };
        let effects = vec!["fixed".to_owned()];
        setting(&format!("dpi-colour-{step}"), SettingKind::Light { effects, effect })
    };
    let dpi = |id: &str, value| range(id, (50, 26000, 50), value);
    let settings = vec![
        choice("profile", &[1, 2, 3, 4], 1),
        choice("dpi-active", &[1, 2, 3], 2),
        dpi("dpi-step-1", 800),
        dpi("dpi-step-2", 1600),
        dpi("dpi-step-3", 3200),
        choice("report-rate", &[125, 250, 500, 1000, 2000, 4000, 8000], 1000),
        range("dpi-steps", (1, 8, 1), 3),
        colour(1, "FF0000"),
        colour(2, "1E5BFF"),
        colour(3, "00C853"),
        choice("lift-off-mm", &[7, 10, 20], 10),
        range("debounce", (0, 30, 1), 4),
        choice("sensor-mode", &[0, 1, 2], 1),
        switch("motion-sync", false),
        switch("angle-snapping", false),
        switch("ripple-control", false),
        range("rotation", (-30, 30, 1), 0),
        choice("auto-sleep", &[30, 60, 120, 300, 600, 1800], 60),
        choice("dpi-light", &[0, 1, 2], 1),
        range("dpi-light-brightness", (1, 10, 1), 5),
        switch("long-range", false),
    ];
    let controls = (1..=6).map(|role| SMALL_BUTTONS + role).collect();
    let mut details = made_by("Lamzu", "Maya X", "mouse", settings, controls);
    let special = |name: &str| ButtonAction::Special { name: name.to_owned() };
    let clicks = (0..5).map(|button| ButtonAction::Mouse { buttons: 1 << button });
    details.actions = clicks.chain(["dpi-up", "dpi-down", "dpi-cycle"].map(special)).collect();
    (details.keeps, details.clicks_only) = (true, true);
    details
}

fn all_at(keys: &[u8], press: u8, travel: u8) -> DeviceDepth {
    DeviceDepth {
        travel,
        keys: keys.iter().map(|&key| KeyTravel { key, press, rapid: 0 }).collect(),
    }
}

/// The keys of a keyboard without a numeric pad, by their numbers.
fn without_pad() -> Vec<u8> {
    (1..=45).chain(47..=79).chain(104..=111).collect()
}

fn wooting_80he() -> LogitechDetails {
    let keys = without_pad();
    let settings = vec![
        choice("profile", &[1, 2, 3, 4], 1),
        switch("tachyon", false),
        choice("opposite-left-right", &[0, 1, 2, 3, 4, 5], 1),
        choice("opposite-up-down", &[0, 1, 2, 3, 4, 5], 0),
        range("brightness", (0, 100, 1), 100),
        switch("lights-sleep", true),
        range("lights-dim-minutes", (1, 60, 1), 5),
        range("lights-off-minutes", (1, 60, 1), 10),
        switch("invert-num-lock", false),
        switch("debounce-filter", true),
    ];
    let mut details = made_by("Wooting", "80HE", "keyboard", settings, Vec::new());
    details.depth = Some(all_at(&keys, 15, 40));
    details.lighting = Some(DeviceLighting {
        effects: ["off", "fixed", "breathing", "cycle", "wave"]
            .map(str::to_owned)
            .to_vec(),
        paced: false,
        keys,
        country: Some(1),
        light: Some(DeviceLight::Fixed {
            color: "1E5BFF".to_owned(),
            keys: [("FF0000".to_owned(), vec![23, 1, 19, 4])].into(),
        }),
    });
    details.keeps = true;
    details
}

fn keychron_k2_he() -> LogitechDetails {
    let keys = without_pad();
    let settings = vec![
        choice("profile", &[1, 2, 3], 1),
        range("brightness", (0, 100, 1), 80),
        choice("light-effect", &(0..=24).collect::<Vec<i32>>(), 10),
        range("light-speed", (0, 100, 1), 50),
    ];
    let layers = [KEPT_KEYS, KEPT_FN_KEYS].into_iter();
    let controls = layers.flat_map(|layer| keys.iter().map(move |&key| layer + u16::from(key)));
    let controls = controls.collect();
    let mut details = made_by("Keychron", "K2 HE", "keyboard", settings, controls);
    details.depth = Some(all_at(&keys, 20, 33));
    details.lighting = Some(DeviceLighting {
        effects: ["off", "fixed", "breathing", "cycle", "wave", "ripple", "reactive"]
            .map(str::to_owned)
            .to_vec(),
        paced: false,
        keys: Vec::new(),
        country: None,
        light: Some(DeviceLight::Unknown),
    });
    details.keeps = true;
    details
}

fn aerox_5() -> LogitechDetails {
    let dpi = |id: &str, value| range(id, (100, 18000, 100), value);
    let settings = vec![
        range("dpi-steps", (1, 5, 1), 3),
        dpi("dpi-step-1", 800),
        dpi("dpi-step-2", 1600),
        dpi("dpi-step-3", 3200),
        choice("dpi-first", &[1, 2, 3], 1),
        choice("report-rate", &[125, 250, 500, 1000], 1000),
        range("brightness", (0, 100, 1), 100),
        range("lights-dim-seconds", (0, 1200, 30), 30),
        range("auto-sleep", (0, 1200, 60), 300),
    ];
    let controls = (1..=6).chain(19..=21).map(|role| STEELSERIES_BUTTONS + role);
    let mut details = made_by("SteelSeries", "Aerox 5 Wireless", "mouse", settings, controls.collect());
    let clicks = (0..5).map(|button| ButtonAction::Mouse { buttons: 1 << button });
    let cycle = ButtonAction::Special {
        name: "dpi-cycle".to_owned(),
    };
    details.actions = clicks.chain([cycle]).collect();
    (details.single_keys, details.guessed) = (true, true);
    details.lighting = Some(DeviceLighting {
        effects: ["off", "fixed", "cycle", "reactive"].map(str::to_owned).to_vec(),
        paced: false,
        keys: Vec::new(),
        country: None,
        light: Some(DeviceLight::Cycle {
            period_ms: 5000,
            brightness: 100,
        }),
    });
    details
}

fn nova_pro() -> LogitechDetails {
    let settings = vec![
        choice("noise-mode", &[0, 1, 2], 2),
        range("transparency", (1, 10, 1), 5),
        range("sidetone", (0, 3, 1), 1),
        range("microphone-volume", (1, 10, 1), 8),
        range("microphone-light", (1, 10, 1), 6),
        switch("high-gain", false),
        choice("auto-off", &[0, 1, 5, 10, 15, 30, 60], 30),
        switch("long-range", false),
        switch("bluetooth-on", false),
        choice("bluetooth-call", &[0, 1, 2], 1),
        choice("line-out", &[1, 2], 1),
        range("stream-pc", (0, 100, 1), 100),
        range("stream-aux", (0, 100, 1), 60),
        range("stream-microphone", (0, 100, 1), 80),
        range("station-brightness", (1, 10, 1), 8),
        switch("station-simple", false),
    ];
    let bands = [32, 64, 125, 250, 500, 1000, 2000, 4000, 8000, 16000];
    let bands = bands.into_iter().enumerate().map(|(band, detail)| DeviceSetting {
        detail,
        ..range(&format!("equalizer-{band}"), (-10, 10, 1), 0)
    });
    let settings = settings.into_iter().chain(bands).collect();
    made_by(
        "SteelSeries",
        "Arctis Nova Pro Wireless",
        "headset",
        settings,
        Vec::new(),
    )
}

fn cloud_3s() -> LogitechDetails {
    let settings = vec![
        switch("sidetone", false),
        switch("microphone-muted", false),
        switch("voice-prompts", true),
        range("auto-off", (0, 60, 1), 20),
    ];
    made_by("HyperX", "Cloud III S Wireless", "headset", settings, Vec::new())
}

fn haste_2() -> LogitechDetails {
    let light = |id: &str, effects: &[&str], effect| {
        let effects = effects.iter().map(|&effect| effect.to_owned()).collect();
        setting(id, SettingKind::Light { effects, effect })
    };
    let color = "FF2A2A".to_owned();
    let dpi = |id: &str, value| range(id, (200, 26000, 50), value);
    let settings = vec![
        range("dpi-steps", (1, 5, 1), 3),
        choice("dpi-active", &[1, 2, 3], 2),
        dpi("dpi-step-1", 800),
        dpi("dpi-step-2", 1600),
        dpi("dpi-step-3", 3200),
        choice("report-rate", &[125, 250, 500, 1000], 1000),
        choice("lift-off-mm", &[10, 20], 10),
        switch("angle-snapping", false),
        light(
            "light",
            &["off", "fixed", "breathing", "cycle"],
            LightingEffect::Fixed { color },
        ),
        light("reactive-light", &["off", "fixed"], LightingEffect::Off),
        range("brightness", (0, 100, 5), 80),
    ];
    let controls = (1..=6).map(|role| SMALL_BUTTONS + role).collect();
    let mut details = made_by("HyperX", "Pulsefire Haste 2 Wireless", "mouse", settings, controls);
    details.keeps = true;
    details
}

fn harpe() -> LogitechDetails {
    let dpi = |id: &str, value| range(id, (100, 42000, 50), value);
    let settings = vec![
        choice("profile", &[1, 2, 3, 4, 5], 1),
        range("dpi-steps", (1, 4, 1), 2),
        dpi("dpi-step-1", 800),
        dpi("dpi-step-2", 1600),
        choice("report-rate", &[125, 250, 500, 1000], 1000),
        choice("debounce", &[12, 16, 20, 24, 28, 32], 12),
        choice("lift-off", &[1, 3], 1),
        switch("angle-snapping", false),
        range("rotation", (-30, 30, 1), 0),
        range("acceleration", (0, 9, 1), 0),
        range("deceleration", (0, 9, 1), 0),
        switch("zone-mode", false),
        choice("zone-rate", &[125, 250, 500, 1000], 1000),
        dpi("zone-dpi", 1600),
        one_light("wheel-light", "00E5FF"),
        range("brightness", (0, 100, 25), 75),
        choice("light-effect", &[300, 303, 304, 305, 306], 305),
        one_light("effect-colour", "FF2A2A"),
        switch("light-backwards", false),
        choice("auto-sleep", &[60, 120, 180, 300, 600, 0], 300),
        range("low-battery", (0, 50, 10), 0),
    ];
    let controls = (1..=6).map(|role| SMALL_BUTTONS + role).collect();
    let mut details = made_by("ASUS", "ROG Harpe II Ace", "mouse", settings, controls);
    details.keeps = true;
    details
}

fn azoth() -> LogitechDetails {
    let settings = vec![
        choice("profile", &[1, 2, 3, 4, 5, 6], 1),
        choice(
            "light-effect",
            &[320, 321, 322, 323, 324, 325, 326, 327, 328, 329, 335],
            326,
        ),
        range("brightness", (0, 100, 5), 80),
        range("light-speed", (0, 100, 50), 50),
        switch("rainbow-light", false),
        one_light("effect-colour", "FF2A2A"),
        one_light("effect-colour-2", "2A6BFF"),
        choice("auto-sleep", &[60, 120, 180, 300, 600, 0], 300),
        range("low-battery", (0, 50, 10), 20),
        switch("screen", true),
        range("screen-brightness", (0, 100, 25), 100),
        choice("screen-animation", &[1, 2, 3, 4, 5, 6], 1),
    ];
    let keys = without_pad();
    let controls = keys.iter().map(|&key| KEPT_KEYS + u16::from(key)).collect();
    let mut details = made_by("ASUS", "ROG Azoth", "keyboard", settings, controls);
    details.lighting = Some(DeviceLighting {
        effects: ["off", "fixed", "breathing", "cycle", "wave", "reactive", "starlight"]
            .map(str::to_owned)
            .to_vec(),
        paced: false,
        keys,
        country: None,
        light: Some(DeviceLight::Unknown),
    });
    (details.keeps, details.guessed) = (true, true);
    details
}

fn inzone() -> LogitechDetails {
    let settings = vec![
        range("headset-volume", (0, 30, 1), 18),
        range("mix", (0, 255, 1), 128),
        range("sidetone-volume", (0, 10, 1), 3),
        switch("microphone-muted", false),
        range("microphone-volume", (0, 50, 1), 40),
        choice("noise-mode", &[0, 1, 2], 2),
        range("transparency", (1, 20, 1), 12),
        switch("voice-focus", false),
        choice("noise-button", &[7, 6, 3, 5], 6),
        choice("noise-start", &[3, 0, 1, 2], 3),
        switch("bluetooth-on", true),
        switch("bluetooth-switch", true),
        choice("auto-off", &[0, 5, 30, 60, 180], 30),
        switch("voice-prompts", true),
        choice("prompt-language", &[0, 1, 2, 3], 1),
    ];
    let mut details = made_by("Sony", "INZONE H9 II", "headset", settings, Vec::new());
    details.keeps = true;
    details
}

fn akko() -> LogitechDetails {
    let settings = vec![
        choice("profile", &[1, 2, 3, 4], 1),
        choice(
            "light-effect",
            &[340, 341, 342, 343, 344, 345, 346, 347, 348, 349, 350, 351, 352, 353],
            344,
        ),
        range("brightness", (0, 4, 1), 3),
        range("light-speed", (0, 100, 25), 50),
        switch("rainbow-light", true),
        choice("report-rate", &[125, 250, 500, 1000, 8000], 8000),
        range("rapid-steady", (0, 125, 25), 0),
        switch("wasd-swap", false),
        choice("auto-sleep", &[60, 120, 300, 600, 0], 300),
    ];
    let keys = without_pad();
    let controls = keys.iter().map(|&key| KEPT_KEYS + u16::from(key)).collect();
    let mut details = made_by("Akko", "MOD007B-HE", "keyboard", settings, controls);
    details.keeps = true;
    details
}

fn kone_xp() -> LogitechDetails {
    let dpi = |id: &str, value| range(id, (50, 19000, 50), value);
    let settings = vec![
        choice("profile", &[1, 2, 3, 4, 5], 1),
        range("dpi-steps", (1, 5, 1), 2),
        dpi("dpi-step-1", 800),
        dpi("dpi-step-2", 1600),
        choice("report-rate", &[125, 250, 500, 1000], 1000),
        choice("lift-off", &[0, 1], 0),
        choice("light-effect", &[900, 901, 902, 903, 904, 905, 906], 906),
        range("brightness", (0, 100, 5), 80),
        one_light("wheel-light", "00E5FF"),
        one_light("left-light", "FF2A2A"),
        one_light("right-light", "2A6BFF"),
        one_light("dpi-button-light", "FFFFFF"),
    ];
    let controls = (1..=6).map(|role| SMALL_BUTTONS + role).collect();
    let mut details = made_by("ROCCAT", "Kone XP", "mouse", settings, controls);
    details.keeps = true;
    details
}

fn vigor() -> LogitechDetails {
    let settings = vec![
        choice("light-effect", &[1000, 1001, 1002, 1004, 1005, 1006], 1004),
        range("brightness", (0, 3, 1), 2),
        range("light-speed", (0, 2, 1), 1),
        choice("light-direction", &[0, 1, 2, 3], 0),
        switch("rainbow-light", false),
        one_light("effect-colour", "FF2A2A"),
    ];
    let mut details = made_by("MSI", "Vigor GK30", "keyboard", settings, Vec::new());
    (details.keeps, details.guessed) = (true, true);
    details
}

fn delta_ii() -> LogitechDetails {
    let settings = vec![
        switch("sidetone", true),
        range("sidetone-volume", (0, 20, 1), 8),
        switch("microphone-noise", true),
        choice("microphone-noise-level", &[1, 2, 3], 2),
        choice("prompt-language", &[1, 2, 0], 1),
        choice("noise-mode", &[0, 1, 2], 2),
        switch("noise-adaptive", false),
        choice("noise-level", &[0, 1, 2, 3], 0),
        switch("dirac", true),
        choice("microphone-kind", &[0, 1, 2], 0),
        choice("auto-off", &[2, 3, 5, 10, 15, 0], 10),
        range("low-battery", (0, 50, 10), 20),
        choice("light-effect", &[310, 311, 312, 313, 314, 315, 316], 312),
        one_light("effect-colour", "FF2A2A"),
        range("brightness", (0, 100, 5), 80),
    ];
    let mut details = made_by("ASUS", "ROG Delta II", "headset", settings, Vec::new());
    details.keeps = true;
    details
}

/// A light that is steady, or out.
fn one_light(id: &str, color: &str) -> DeviceSetting {
    let effects = ["off", "fixed"].map(str::to_owned).to_vec();
    let color = color.to_owned();
    setting(
        id,
        SettingKind::Light {
            effects,
            effect: LightingEffect::Fixed { color },
        },
    )
}

fn drawn_lights(keys: Vec<u8>, light: Option<DeviceLight>) -> DeviceLighting {
    DeviceLighting {
        effects: ["off", "fixed", "breathing", "cycle", "wave"]
            .map(str::to_owned)
            .to_vec(),
        paced: true,
        keys,
        country: None,
        light,
    }
}

fn alloy_origins_core() -> LogitechDetails {
    let mut details = made_by("HyperX", "Alloy Origins Core", "keyboard", Vec::new(), Vec::new());
    let light = DeviceLight::Wave {
        period_ms: 5000,
        brightness: 100,
        direction: "right".to_owned(),
    };
    details.lighting = Some(drawn_lights(
        without_pad().into_iter().chain([170]).collect(),
        Some(light),
    ));
    details
}

fn quadcast_s() -> LogitechDetails {
    let mut details = made_by("HyperX", "QuadCast S", "microphone", Vec::new(), Vec::new());
    let light = DeviceLight::Fixed {
        color: "FF2A2A".to_owned(),
        keys: [("FF8A1E".to_owned(), vec![221])].into(),
    };
    details.lighting = Some(drawn_lights(vec![220, 221], Some(light)));
    details
}

/// The buttons of a controller, each doing `job` or its own work (0).
fn pad_buttons(names: &[&str], jobs: &[i32], changed: &[(&str, i32)]) -> Vec<DeviceSetting> {
    let button = |name: &&str| {
        let job = changed
            .iter()
            .find(|(other, _)| other == name)
            .map_or(0, |(_, job)| *job);
        choice(&format!("button-{name}"), jobs, job)
    };
    names.iter().map(button).collect()
}

fn cyclone_2() -> LogitechDetails {
    let jobs = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 99];
    let names = [
        "a", "b", "x", "y", "lb", "rb", "lt", "rt", "ls", "rs", "view", "menu", "share", "up", "down", "left", "right",
        "l4", "r4",
    ];
    let mut settings = vec![
        choice("profile", &[1, 2, 3, 4], 1),
        choice("report-rate", &[250, 500, 1000], 1000),
        range("vibration-left", (0, 100, 5), 100),
        range("vibration-right", (0, 100, 5), 80),
        switch("dpad-no-diagonal", false),
    ];
    settings.extend(pad_buttons(&names, &jobs, &[("l4", 1), ("r4", 2)]));
    settings.extend(["a", "b", "x", "y"].map(|name| switch(&format!("turbo-{name}"), false)));
    for side in ["left", "right"] {
        settings.extend([
            range(&format!("{side}-trigger-start"), (0, 95, 1), 0),
            range(&format!("{side}-trigger-end"), (5, 100, 1), 100),
            switch(&format!("{side}-trigger-hair"), side == "right"),
            range(&format!("{side}-stick-start"), (0, 95, 1), 5),
            range(&format!("{side}-stick-end"), (5, 100, 1), 100),
            choice(&format!("{side}-stick-curve"), &[0, 1, 2, 4], 0),
            switch(&format!("{side}-stick-square"), false),
            switch(&format!("{side}-stick-invert-x"), false),
            switch(&format!("{side}-stick-invert-y"), false),
            range(&format!("{side}-stick-given-start"), (0, 95, 1), 0),
            range(&format!("{side}-stick-given-end"), (5, 100, 1), 100),
        ]);
    }
    let light = SettingKind::Light {
        effects: ["off", "fixed", "breathing", "cycle"].map(str::to_owned).to_vec(),
        effect: LightingEffect::Fixed {
            color: "7A4DFF".to_owned(),
        },
    };
    settings.extend([
        choice("motion", &[0, 1, 2, 3], 1),
        choice("motion-button", &jobs[1..], 7),
        choice("motion-output", &[1, 2, 4], 2),
        switch("motion-invert-x", false),
        setting("light", light),
        switch("light-with-sound", false),
        choice("sleep-minutes", &[0, 1, 5, 10, 20], 10),
        switch("wake-when-lifted", true),
        switch("dock-on-off", true),
    ]);
    let mut details = made_by("GameSir", "Cyclone 2", "gamepad", settings, Vec::new());
    details.keeps = true;
    details
}

/// The same controller twice: what its profiles keep, and what it forgets.
fn dualsense_edge() -> [LogitechDetails; 2] {
    let names = [
        "cross",
        "circle",
        "square",
        "triangle",
        "lb",
        "rb",
        "lt",
        "rt",
        "paddle-left",
        "paddle-right",
    ];
    let mut kept = vec![choice("profile", &[1, 2, 3], 1), choice("profile-fn", &[1, 2, 3], 1)];
    kept.extend(pad_buttons(
        &names,
        &[0, 5, 6, 7, 8, 21, 22, 23, 24, 25, 99],
        &[("paddle-left", 21)],
    ));
    for side in ["left", "right"] {
        kept.extend([
            choice(&format!("{side}-stick-curve"), &[0, 1, 4, 5, 6, 7], 1),
            range(&format!("{side}-stick-curve-strength"), (0, 100, 10), 50),
            range(&format!("{side}-trigger-start"), (0, 95, 1), 0),
            range(&format!("{side}-trigger-end"), (5, 100, 1), 60),
        ]);
    }
    let bar = SettingKind::Light {
        effects: vec!["fixed".to_owned()],
        effect: LightingEffect::Fixed {
            color: "0070D1".to_owned(),
        },
    };
    let forgotten = vec![
        setting("light-bar", bar),
        choice("light-player", &[0, 1, 2, 3, 4, 5], 1),
        choice("light-player-brightness", &[0, 1, 2], 1),
        choice("light-microphone", &[0, 1, 2], 0),
        range("vibration-strength", (1, 8, 1), 8),
        range("trigger-effects-strength", (1, 8, 1), 8),
        choice("left-trigger-effect", &[0, 1, 3, 5], 0),
        choice("right-trigger-effect", &[0, 1, 3, 5], 5),
        range("right-trigger-effect-zone", (0, 9, 1), 2),
        range("right-trigger-effect-force", (1, 8, 1), 6),
        range("right-trigger-effect-hertz", (1, 60, 1), 20),
    ];
    let mut profiles = made_by("PlayStation", "DualSense Edge", "gamepad", kept, Vec::new());
    profiles.keeps = true;
    let mut lights = made_by("PlayStation", "DualSense Edge", "gamepad", forgotten, Vec::new());
    "playstation-demo".clone_into(&mut lights.device.key);
    lights.guessed = true;
    [profiles, lights]
}

pub struct DemoLogitech(Vec<LogitechDetails>);

impl DemoLogitech {
    pub fn new() -> Self {
        let [profiles, lights] = dualsense_edge();
        Self(vec![
            mx_master(),
            g502_x(),
            mx_keys(),
            g915(),
            g733(),
            basilisk(),
            huntsman(),
            blackshark(),
            scimitar(),
            k70_max(),
            maya_x(),
            wooting_80he(),
            keychron_k2_he(),
            aerox_5(),
            nova_pro(),
            cloud_3s(),
            haste_2(),
            alloy_origins_core(),
            quadcast_s(),
            harpe(),
            azoth(),
            delta_ii(),
            inzone(),
            akko(),
            kone_xp(),
            vigor(),
            cyclone_2(),
            profiles,
            lights,
        ])
    }

    pub fn devices(&self) -> Vec<LogitechDevice> {
        self.0.iter().map(|details| details.device.clone()).collect()
    }

    pub fn answer(&mut self, request: &RequestBody) -> ReplyBody {
        let (key, edit) = match request {
            RequestBody::Logitech { key } => (key, None),
            RequestBody::EditLogitech { key, edit } => (key, Some(edit)),
            _ => {
                return ReplyBody::Error {
                    message: "not for this device".to_owned(),
                };
            }
        };
        let Some(details) = self.0.iter_mut().find(|details| details.device.key == *key) else {
            return ReplyBody::Error {
                message: "no such device".to_owned(),
            };
        };
        match edit {
            Some(LogitechEdit::Setting { setting, value }) => {
                if let Some(known) = details.settings.iter_mut().find(|known| known.setting == *setting) {
                    known.kind.show(value);
                }
            }
            Some(LogitechEdit::Control { control, job }) => {
                if let Some(known) = details.controls.iter_mut().find(|known| known.control == *control) {
                    known.job.clone_from(job);
                }
            }
            Some(LogitechEdit::Lighting { light }) => {
                if let Some(lighting) = &mut details.lighting {
                    lighting.light.clone_from(light);
                }
            }
            Some(LogitechEdit::Depth { keys }) => {
                for one in details.depth.iter_mut().flat_map(|depth| &mut depth.keys) {
                    if keys.is_empty() {
                        (one.press, one.rapid) = (20, 0);
                    } else if let Some(new) = keys.iter().find(|new| new.key == one.key) {
                        *one = *new;
                    }
                }
            }
            Some(LogitechEdit::Unknown) | None => {}
        }
        ReplyBody::Logitech(details.clone())
    }
}
