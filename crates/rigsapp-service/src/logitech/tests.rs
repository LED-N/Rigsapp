use std::sync::Mutex;

use rigsapp_core::actions::Trigger;
use rigsapp_devices::battery::DeviceKey;
use rigsapp_devices::logitech::{Events, Maker};
use rigsapp_hid::logitech_hidpp20::options::DeviceOption;
use rigsapp_hid::logitech_hidpp20::{Control, GameKeyFeatures, GameKeys, Lights};
use rigsapp_ipc::STEELSERIES_BUTTONS;

use super::*;
use crate::devices::DeviceThread;

#[derive(Default)]
struct FakeHands {
    sent: Mutex<Vec<Stroke>>,
}

impl Hands for FakeHands {
    fn listen(&self, _: Trigger) -> Result<(), String> {
        Ok(())
    }

    fn forget(&self, _: Trigger) {}

    fn is_held(&self, _: Trigger) -> bool {
        false
    }

    fn free_modifiers(&self) {}

    fn send(&self, strokes: &[Stroke]) -> Result<(), String> {
        self.sent.lock().unwrap().extend(strokes);
        Ok(())
    }

    fn open(&self, _: &str, _: &str) -> Result<(), String> {
        Ok(())
    }
}

impl FakeHands {
    fn take(&self) -> Vec<Stroke> {
        std::mem::take(&mut self.sent.lock().unwrap())
    }
}

const NO_FILE: File = File {
    load: || Ok(Choices::default()),
    save: |_| Ok(()),
};

const CLIENT: Client = (ClientId(1), 7);
const GESTURE_BUTTON: u16 = 0xC3;
const BACK: u16 = 0x53;

fn mouse() -> Device {
    let control = |id, gestures| Control {
        id,
        task: 0,
        mapped_to: id,
        targets: Vec::new(),
        divertable: true,
        gestures,
        diverted: false,
    };
    Device {
        key: "logitech-1".to_owned(),
        maker: Maker::Logitech,
        name: "MX Master 4".to_owned(),
        kind: Some(DeviceType::Mouse),
        base: None,
        place: Place {
            endpoint: "receiver".to_owned(),
            device_index: 2,
        },
        options: vec![DeviceOption::range("dpi", (200, 8000, 50), 1000)],
        controls: vec![control(GESTURE_BUTTON, true), control(BACK, false)],
        thumb_wheel_notch: Some(6),
        events: Events {
            controls: Some(9),
            thumb_wheel: Some(8),
            status: Some(4),
            ..Events::default()
        },
        game_keys: GameKeys::default(),
        live: None,
        lights: None,
        light: None,
        remappable: Vec::new(),
        jobs: Vec::new(),
        takes_keys: true,
        can: Vec::new(),
        depths: Vec::new(),
        travel: 0,
        guessed: Vec::new(),
        read_only: false,
        refused: Vec::new(),
    }
}

fn service() -> (Logitech, Arc<FakeHands>, DeviceThread) {
    let thread = DeviceThread::start().unwrap();
    let hands = Arc::new(FakeHands::default());
    let mut service = Logitech::with(thread.queue(), Arc::new(|| {}), hands.clone(), NO_FILE);
    service.scanned(Ok(Scan {
        endpoints: vec!["receiver".to_owned()],
        devices: vec![mouse()],
        unread: Vec::new(),
    }));
    (service, hands, thread)
}

fn event(service: &mut Logitech, feature: u8, function: u8, words: &[i16]) {
    let mut report = vec![0x11, 2, feature, function << 4];
    report.extend(words.iter().flat_map(|word| word.to_be_bytes()));
    report.resize(20, 0);
    let message = Message::decode(&report).unwrap();
    service.heard(vec![LogitechNews::Event("receiver".to_owned(), message)]);
}

fn give(service: &mut Logitech, control: u16, job: ControlJob) {
    let body = service.finish(Outcome::Diverted {
        key: "logitech-1".to_owned(),
        client: CLIENT,
        control,
        job: Some(job),
        trigger: None,
        now: None,
        result: Ok(()),
    });
    assert!(matches!(body, Some((_, ReplyBody::Logitech(_)))));
}

fn key(usage: u8) -> Option<ButtonAction> {
    Some(ButtonAction::Key { usage, modifiers: 0 })
}

fn stroke(usage: u8, down: bool) -> Stroke {
    strokes::of(Step::Key { usage, down }).unwrap()
}

#[test]
fn a_button_holds_its_key_as_long_as_it_is_held() {
    let (mut service, hands, _thread) = service();
    let job = ControlJob {
        press: Some(ButtonAction::Key {
            usage: 0x06,
            modifiers: 1,
        }),
        ..ControlJob::default()
    };
    give(&mut service, BACK, job);
    event(&mut service, 9, 0, &[BACK as i16]);
    assert_eq!(hands.take(), [stroke(0xE0, true), stroke(0x06, true)]);
    event(&mut service, 9, 0, &[]);
    assert_eq!(hands.take(), [stroke(0x06, false), stroke(0xE0, false)]);

    // Lost while it is held: the key does not stay down.
    event(&mut service, 9, 0, &[BACK as i16]);
    hands.take();
    service.heard(vec![LogitechNews::Lost(DeviceKey {
        endpoint: "receiver".to_owned(),
        index: 2,
    })]);
    assert_eq!(hands.take(), [stroke(0x06, false), stroke(0xE0, false)]);
    assert!(!service.devices()[0].connected);
}

#[test]
fn a_gesture_counts_once_and_a_still_press_is_a_press() {
    let (mut service, hands, _thread) = service();
    let job = ControlJob {
        press: key(0x04),
        right: key(0x05),
        up: Some(ButtonAction::Pc {
            name: "Notes".to_owned(),
        }),
        ..ControlJob::default()
    };
    give(&mut service, GESTURE_BUTTON, job);
    let held = [GESTURE_BUTTON as i16];

    event(&mut service, 9, 0, &held);
    event(&mut service, 9, 1, &[20, -10]);
    assert!(hands.take().is_empty());
    event(&mut service, 9, 0, &[]);
    assert_eq!(hands.take(), [stroke(0x04, true), stroke(0x04, false)]);

    event(&mut service, 9, 0, &held);
    for _ in 0..5 {
        event(&mut service, 9, 1, &[100, 5]);
    }
    event(&mut service, 9, 0, &[]);
    assert_eq!(hands.take(), [stroke(0x05, true), stroke(0x05, false)]);

    event(&mut service, 9, 0, &held);
    event(&mut service, 9, 1, &[0, -400]);
    event(&mut service, 9, 0, &[]);
    assert!(hands.take().is_empty());
    assert_eq!(service.take_asked(), ["Notes"]);
}

#[test]
fn the_wheel_acts_at_each_notch() {
    let (mut service, hands, _thread) = service();
    let job = ControlJob {
        left: Some(ButtonAction::Media { usage: 0xEA }),
        right: Some(ButtonAction::Media { usage: 0xE9 }),
        ..ControlJob::default()
    };
    give(&mut service, THUMB_WHEEL, job);
    for turn in [4, 4, 4] {
        event(&mut service, 8, 0, &[turn]);
    }
    assert_eq!(hands.take().len(), 4, "two notches, each pressed and let go");
    event(&mut service, 8, 0, &[-6]);
    assert_eq!(hands.take().len(), 2);
}

#[test]
fn what_a_device_cannot_do_is_refused_before_it() {
    let (mut service, _hands, _thread) = service();
    let library = Library::default();
    let mut edit = |edit| service.edit(CLIENT.0, 1, "logitech-1", edit, &library);
    let setting = |setting: &str, value| LogitechEdit::Setting {
        setting: setting.to_owned(),
        value: SettingValue::Number(value),
    };
    let control = |control, job| LogitechEdit::Control {
        control,
        job: Some(job),
    };
    assert!(edit(setting("dpi", 9000)).is_err());
    assert!(edit(setting("backlight", 1)).is_err());
    let up = ControlJob {
        up: key(4),
        ..ControlJob::default()
    };
    assert!(edit(control(BACK, up.clone())).is_err(), "it does not follow the mouse");
    assert!(edit(control(0x50, ControlJob::default())).is_err(), "left click");
    assert!(edit(control(THUMB_WHEEL, up)).is_err());
    let missing = ControlJob {
        press: Some(ButtonAction::Pc {
            name: "Nothing".to_owned(),
        }),
        ..ControlJob::default()
    };
    assert!(edit(control(BACK, missing)).is_err());
    assert!(edit(LogitechEdit::Unknown).is_err());
    assert!(
        service
            .edit(CLIENT.0, 1, "another", setting("dpi", 800), &library)
            .is_err()
    );
}

#[test]
fn a_setting_changed_is_remembered_and_changing_computer_is_not() {
    let (mut service, _hands, _thread) = service();
    let mut set = |option: DeviceOption| {
        let value = SettingValue::Number(option.value.number().unwrap());
        service.finish(Outcome::Set {
            key: "logitech-1".to_owned(),
            client: Some(CLIENT),
            value,
            result: Ok(Changed {
                option,
                all: None,
                device: None,
            }),
        })
    };
    let Some((_, ReplyBody::Logitech(details))) = set(DeviceOption::range("dpi", (200, 8000, 50), 1600)) else {
        panic!("the device")
    };
    assert_eq!(details.settings[0].kind.value(), Some(SettingValue::Number(1600)));
    set(DeviceOption::choice("change-host", [0, 1, 2], 1));
    let wanted = &service.wanted()["logitech-1"];
    assert_eq!(wanted.options, [("dpi".to_owned(), 1600.into())]);

    // The file keeps the buttons too.
    let job = ControlJob {
        press: key(4),
        ..ControlJob::default()
    };
    give(&mut service, BACK, job);
    let text = serde_json::to_string(&service.choices).unwrap();
    assert_eq!(serde_json::from_str::<Choices>(&text).unwrap(), service.choices);
    assert_eq!(service.wanted()["logitech-1"].controls, [(BACK, false)]);
}

#[test]
fn a_device_asleep_stays_and_one_unplugged_goes() {
    let (mut service, _hands, _thread) = service();
    service.scanned(Ok(Scan {
        endpoints: vec!["receiver".to_owned()],
        devices: Vec::new(),
        unread: Vec::new(),
    }));
    // One lost answer is not sleep: it is asked once more.
    assert!(service.devices()[0].connected);
    service.finish(Outcome::Read {
        place: mouse().place,
        key: None,
        client: None,
        result: Box::new(Err("no answer".to_owned())),
    });
    assert!(!service.devices()[0].connected);
    service.scanned(Ok(Scan {
        endpoints: vec!["receiver".to_owned()],
        devices: Vec::new(),
        unread: Vec::new(),
    }));
    assert!(!service.devices()[0].connected, "asleep, it is not asked again");
    service.read_again(&mouse().place, Some(mouse()));
    assert!(service.devices()[0].connected);
    assert_eq!(service.followed().len(), 3);
    service.heard(vec![LogitechNews::Unplugged("receiver".to_owned())]);
    assert!(service.devices().is_empty());
}

/// What a page does while it is open: it reads the device each time the revision changes.
#[test]
fn a_page_that_stays_open_does_not_read_its_device_without_end() {
    let (mut service, _hands, _thread) = service();
    let answered = |service: &mut Logitech, device: Device| {
        service.finish(Outcome::Read {
            place: device.place.clone(),
            key: Some(device.key.clone()),
            client: Some(CLIENT),
            result: Box::new(Ok(Some(device))),
        })
    };
    let before = service.revision();
    assert!(answered(&mut service, mouse()).is_some());
    assert_eq!(service.revision(), before, "nothing new to read");

    // Set otherwise meanwhile: told once, and what was just read answers.
    let mut other = mouse();
    other.options = vec![DeviceOption::range("dpi", (200, 8000, 50), 1600)];
    answered(&mut service, other.clone());
    assert_eq!(service.revision(), before + 1);
    let shown = service.read(CLIENT.0, 1, "logitech-1").unwrap();
    assert!(matches!(shown, Some(ReplyBody::Logitech(_))));
    answered(&mut service, other);
    assert_eq!(service.revision(), before + 1);

    // A while later, it is asked again.
    service.known[0].said_at = Instant::now().checked_sub(FRESH);
    assert_eq!(service.read(CLIENT.0, 2, "logitech-1"), Ok(None));
}

#[test]
fn a_volume_dragged_on_a_headset_reads_nothing_and_a_refusal_does() {
    let (mut service, _hands, _thread) = service();
    let headset = Device {
        kind: Some(DeviceType::Headset),
        options: vec![DeviceOption::range("sidetone", (0, 10, 1), 0)],
        ..mouse()
    };
    service.put(headset);
    service.known[0].said_at = None;
    let mut set = |result| {
        service.finish(Outcome::Set {
            key: "logitech-1".to_owned(),
            client: Some(CLIENT),
            value: SettingValue::Number(3),
            result,
        });
        service.known[0].is_fresh()
    };
    assert!(set(Ok(Changed {
        option: DeviceOption::range("sidetone", (0, 10, 1), 3),
        all: None,
        device: None,
    })));
    assert!(!set(Err("no answer".to_owned())), "the page shows what is");
}

/// The same device, with five G keys, M1 to M3 and MR.
fn keyboard() -> (Logitech, Arc<FakeHands>, DeviceThread) {
    let (mut service, hands, thread) = service();
    let device = &mut service.known[0].device;
    device.game_keys = GameKeys {
        g: 5,
        m: 3,
        record: true,
    };
    device.events.game_keys = GameKeyFeatures {
        g: Some(10),
        m: Some(11),
        record: Some(12),
    };
    (service, hands, thread)
}

fn does(usage: u8) -> ControlJob {
    ControlJob {
        press: key(usage),
        ..ControlJob::default()
    }
}

#[test]
fn a_game_key_does_what_its_set_says() {
    let (mut service, hands, _thread) = keyboard();
    give(&mut service, game_key(1, 1), does(0x04));
    give(&mut service, game_key(2, 1), does(0x05));
    give(&mut service, RECORD_KEY, does(0x06));
    // G1, whose byte comes first.
    event(&mut service, 10, 0, &[0x0100]);
    assert_eq!(hands.take(), [stroke(0x04, true)]);
    // M2 while G1 is held: it lets go of what it pressed.
    event(&mut service, 11, 0, &[0x0200]);
    event(&mut service, 12, 0, &[0x0100]);
    assert_eq!(hands.take(), [stroke(0x06, true)], "MR, and G1 still held");
    event(&mut service, 10, 0, &[0]);
    assert_eq!(hands.take(), [stroke(0x04, false)]);
    event(&mut service, 10, 0, &[0x0100]);
    assert_eq!(hands.take(), [stroke(0x05, true)]);
    // G2 has nothing to do.
    event(&mut service, 10, 0, &[0x0300]);
    assert!(hands.take().is_empty());
}

#[test]
fn the_g_keys_are_asked_for_together() {
    let (mut service, _hands, _thread) = keyboard();
    let wanted = |service: &Logitech| service.wanted().remove("logitech-1").unwrap_or_default();
    give(&mut service, RECORD_KEY, does(0x06));
    assert_eq!(wanted(&service).game_keys, None);
    assert!(wanted(&service).controls.is_empty(), "no such button");
    give(&mut service, game_key(3, 5), does(0x04));
    assert_eq!(wanted(&service).game_keys, Some(1));
    event(&mut service, 11, 0, &[0x0400]);
    assert_eq!(wanted(&service).game_keys, Some(3), "the set in use comes back with it");
    let ReplyBody::Logitech(details) = service.details("logitech-1") else {
        panic!("no details")
    };
    // Four of the mouse's own, five for each set, MR.
    let game = details.controls.iter().filter(|known| known.control >= 0x1000);
    assert_eq!(game.count(), 16);
    let library = Library::default();
    let device = &service.known[0].device;
    assert!(check_job(device, game_key(1, 6), Some(&does(4)), &library).is_err());
    assert!(check_job(device, game_key(3, 5), Some(&does(4)), &library).is_ok());
}

#[test]
fn a_light_is_remembered_and_rests_once() {
    let (mut service, _hands, _thread) = keyboard();
    service.known[0].device.events.lights = Some(13);
    let red = DeviceLight::Fixed {
        color: "FF0000".to_owned(),
        keys: BTreeMap::from([("0000FF".to_owned(), vec![1, 2])]),
    };
    // Its own lighting: nothing to turn off.
    event(&mut service, 13, 1, &[0]);
    assert!(!service.known[0].resting);
    service.finish(Outcome::Lit {
        key: "logitech-1".to_owned(),
        client: Some(CLIENT),
        light: Some(red.clone()),
        result: Ok(None),
    });
    let blue = Rgb::new(0, 0, 0xFF);
    assert_eq!(
        service.wanted()["logitech-1"].light,
        Some(Light::Colours {
            everywhere: Rgb::new(0xFF, 0, 0),
            keys: vec![(1, blue), (2, blue)]
        })
    );
    event(&mut service, 13, 1, &[0]);
    assert!(service.known[0].resting);
    event(&mut service, 13, 1, &[0x0100]);
    assert!(!service.known[0].resting);
    // The device has no light Rigsapp could drive.
    let edit = LogitechEdit::Lighting { light: Some(red) };
    let refused = service.edit(CLIENT.0, CLIENT.1, "logitech-1", edit, &Library::default());
    assert!(refused.is_err());
}

#[test]
fn a_razer_device_is_told_what_its_buttons_do() {
    let (mut service, hands, _thread) = service();
    let button = RAZER_BUTTONS + 5;
    let mut razer = mouse();
    razer.key = "razer-1".to_owned();
    razer.maker = Maker::Razer;
    razer.place.endpoint = "razer".to_owned();
    razer.controls.clear();
    razer.thumb_wheel_notch = None;
    razer.remappable = vec![button];
    razer.travel = 40;
    razer.depths = vec![KeyDepth {
        key: 1,
        press: 20,
        rapid: 0,
    }];
    razer.options = vec![
        DeviceOption::range("dpi", (100, 30000, 50), 800),
        DeviceOption::range("dpi-vertical", (100, 30000, 50), 800),
    ];
    service.put(razer.clone());
    let set = |service: &mut Logitech, id: &str, dpi: [i32; 2]| {
        let all = vec![
            DeviceOption::range("dpi", (100, 30000, 50), dpi[0]),
            DeviceOption::range("dpi-vertical", (100, 30000, 50), dpi[1]),
        ];
        let value = dpi[usize::from(id != "dpi")];
        service.finish(Outcome::Set {
            key: "razer-1".to_owned(),
            client: Some(CLIENT),
            value: SettingValue::Number(value),
            result: Ok(Changed {
                option: all[usize::from(id != "dpi")].clone(),
                all: Some(all),
                device: None,
            }),
        });
    };
    set(&mut service, "dpi-vertical", [800, 800]);
    // Both move together: what was chosen before follows.
    set(&mut service, "dpi", [1600, 1600]);

    let mut library = Library::default();
    let open = rigsapp_core::actions::Action::Text {
        text: "hello".to_owned(),
    };
    let trigger = library.set_action("greet", open).unwrap();
    let press = ButtonAction::Pc {
        name: "greet".to_owned(),
    };
    assert_eq!(trigger_of(&press, &library), Some(trigger));
    service.finish(Outcome::Diverted {
        key: "razer-1".to_owned(),
        client: CLIENT,
        control: button,
        job: Some(ControlJob {
            press: Some(press),
            ..ControlJob::default()
        }),
        trigger: Some(trigger),
        now: None,
        result: Ok(()),
    });
    let deep = KeyTravel {
        key: 1,
        press: 5,
        rapid: 2,
    };
    let body = service.finish(Outcome::Deepened {
        key: "razer-1".to_owned(),
        client: Some(CLIENT),
        asked: vec![deep],
        result: Ok(vec![KeyDepth {
            key: 1,
            press: 5,
            rapid: 2,
        }]),
    });
    let Some((_, ReplyBody::Logitech(details))) = body else {
        panic!("{body:?}")
    };
    assert_eq!((details.device.maker.as_str(), details.controls.len()), ("Razer", 1));
    assert_eq!(details.depth.unwrap().keys, [deep]);

    let wanted = &service.wanted()["razer-1"];
    let told = Remap::Key {
        usage: trigger.usage,
        modifiers: trigger.modifiers,
    };
    assert_eq!(wanted.remaps, [(button, told)]);
    assert_eq!(
        wanted.depths,
        [KeyDepth {
            key: 1,
            press: 5,
            rapid: 2
        }]
    );
    assert_eq!(
        wanted.options,
        [
            ("dpi".to_owned(), 1600.into()),
            ("dpi-vertical".to_owned(), 1600.into())
        ]
    );
    assert!(wanted.controls.is_empty() && hands.take().is_empty());

    assert_eq!(
        remap_of(
            &ButtonAction::Key {
                usage: 0xE0,
                modifiers: 1
            },
            None
        ),
        Ok(Remap::Key { usage: 0, modifiers: 1 })
    );
    assert!(remap_of(&ButtonAction::Mouse { buttons: 3 }, None).is_err());
    let gesture = ControlJob {
        up: key(4),
        ..ControlJob::default()
    };
    assert!(check_job(&razer, button, Some(&gesture), &library).is_err());
    assert!(check_job(&razer, RAZER_BUTTONS, None, &library).is_err());
}

#[test]
fn a_corsair_device_tells_its_buttons_through_its_driver() {
    use rigsapp_devices::corsair::DIAL_RIGHT;

    let (mut service, hands, _thread) = service();
    let (side, mute) = (CORSAIR_BUTTONS + 6, 0x9000 + 156);
    let mut device = mouse();
    device.key = "corsair-1".to_owned();
    device.maker = Maker::Corsair;
    device.place.endpoint = "corsair".to_owned();
    device.controls = [side, mute, DIAL_RIGHT]
        .map(|id| Control {
            id,
            ..device.controls[1].clone()
        })
        .to_vec();
    device.thumb_wheel_notch = None;
    service.put(device.clone());

    let library = Library::default();
    let special = |name: &str| ControlJob {
        press: Some(ButtonAction::Special { name: name.to_owned() }),
        ..ControlJob::default()
    };
    assert!(check_job(&device, side, Some(&special("dpi-shift")), &library).is_ok());
    assert!(check_job(&device, side, Some(&special(HYPERSHIFT)), &library).is_err());
    let job = ControlJob {
        press: key(0x04),
        ..ControlJob::default()
    };
    service.was_diverted("corsair-1", side, Some(job), None);
    let wanted = &service.wanted()["corsair-1"];
    assert_eq!(
        (wanted.controls.as_slice(), wanted.remaps.len()),
        (&[(side, false)][..], 0)
    );

    let driven = |service: &mut Logitech, news| {
        service.finish(Outcome::Driven("corsair-1".to_owned(), news));
    };
    driven(&mut service, News::Held(vec![side]));
    assert_eq!(hands.take(), [stroke(0x04, true)]);
    // A key with no job from the user still does what is written on it.
    driven(&mut service, News::Held(vec![mute]));
    let media = |usage, down| strokes::of(Step::Media { usage, down }).unwrap();
    assert_eq!(hands.take(), [stroke(0x04, false), media(0xE2, true)]);
    // Out of reach: nothing stays held.
    driven(&mut service, News::There(false));
    assert_eq!(hands.take(), [media(0xE2, false)]);
    driven(&mut service, News::Turned(DIAL_RIGHT));
    assert_eq!(hands.take(), [media(0xE9, true), media(0xE9, false)]);
}

#[test]
fn a_small_makers_mouse_says_what_it_keeps() {
    let (mut service, _, _thread) = service();
    const BACK: u16 = SMALL_BUTTONS + 4;
    let at = |jobs| Device {
        maker: Maker::Small("VAXEE"),
        controls: Vec::new(),
        remappable: vec![BACK],
        thumb_wheel_notch: None,
        jobs,
        ..mouse()
    };
    let shown = |service: &Logitech| {
        let ReplyBody::Logitech(details) = service.details("logitech-1") else {
            panic!("details")
        };
        assert!(details.keeps && !details.clicks_only);
        details.controls[0].job.clone().and_then(|job| job.press)
    };
    service.put(at(Vec::new()));
    assert_eq!(shown(&service), None);
    service.put(at(vec![(BACK, None)]));
    assert_eq!(shown(&service), Some(ButtonAction::Unknown));
    let trigger = Trigger {
        usage: 0x68,
        modifiers: 0,
    };
    let key = Some(Remap::Key {
        usage: trigger.usage,
        modifiers: 0,
    });
    let calc = ButtonAction::Pc {
        name: "calc".to_owned(),
    };
    service.finish(Outcome::Diverted {
        key: "logitech-1".to_owned(),
        client: CLIENT,
        control: BACK,
        job: Some(ControlJob {
            press: Some(calc.clone()),
            ..ControlJob::default()
        }),
        trigger: Some(trigger),
        now: Some(Box::new(at(vec![(BACK, key)]))),
        result: Ok(()),
    });
    assert_eq!(shown(&service), Some(calc));
    // Changed elsewhere since.
    service.put(at(vec![(BACK, Some(Remap::Mouse(3)))]));
    assert_eq!(shown(&service), Some(ButtonAction::Mouse { buttons: 4 }));
    // A setting is the mouse's own: nothing to give back.
    let option = DeviceOption::range("dpi", (200, 8000, 50), 1600);
    service.was_set(
        "logitech-1",
        Changed {
            option,
            all: None,
            device: None,
        },
        SettingValue::Number(1600),
    );
    assert!(service.choices.devices["logitech-1"].settings.is_empty());
}

#[test]
fn a_keyboard_that_keeps_its_settings_is_shown_as_it_says() {
    let (mut service, _, _thread) = service();
    let red = Rgb::new(255, 0, 0);
    let keyboard = |light, press| Device {
        maker: Maker::Small("Wooting"),
        kind: Some(DeviceType::Keyboard),
        controls: Vec::new(),
        thumb_wheel_notch: None,
        light,
        depths: vec![KeyDepth {
            key: 1,
            press,
            rapid: 0,
        }],
        travel: 40,
        lights: Some(Lights::of_kinds(&[LightKind::Colours, LightKind::Off], vec![1, 4])),
        ..mouse()
    };
    let shown = |service: &Logitech| {
        let ReplyBody::Logitech(details) = service.details("logitech-1") else {
            panic!("details")
        };
        let depth = details.depth.unwrap().keys[0].press;
        (details.lighting.unwrap().light.unwrap(), depth)
    };
    service.put(keyboard(None, 15));
    assert_eq!(shown(&service), (DeviceLight::Unknown, 15));
    let light = Light::Colours {
        everywhere: Rgb::BLACK,
        keys: vec![(1, red), (4, red)],
    };
    service.finish(Outcome::Lit {
        key: "logitech-1".to_owned(),
        client: Some(CLIENT),
        light: None,
        result: Ok(Some(Box::new(keyboard(Some(light), 15)))),
    });
    let DeviceLight::Fixed { color, keys } = shown(&service).0 else {
        panic!("light")
    };
    assert_eq!((color.as_str(), &keys["FF0000"]), ("000000", &vec![1, 4]));
    service.finish(Outcome::Deepened {
        key: "logitech-1".to_owned(),
        client: Some(CLIENT),
        asked: vec![KeyTravel {
            key: 1,
            press: 5,
            rapid: 0,
        }],
        result: Ok(keyboard(None, 5).depths),
    });
    assert_eq!(shown(&service).1, 5);
    // Another profile: other depths too.
    service.finish(Outcome::Set {
        key: "logitech-1".to_owned(),
        client: Some(CLIENT),
        value: SettingValue::Number(2),
        result: Ok(Changed {
            option: DeviceOption::choice("profile", vec![1, 2], 2),
            all: None,
            device: Some(Box::new(keyboard(None, 20))),
        }),
    });
    assert_eq!(shown(&service).1, 20);
    assert!(service.choices.devices.is_empty(), "nothing to give back");
}

#[test]
fn a_slider_dragged_is_written_once_in_a_device_that_keeps_it() {
    let (mut service, _, mut thread) = service();
    // Its jobs are not to be done: there is no such device.
    thread.stop();
    let kept = |dpi| Device {
        maker: Maker::Small("VAXEE"),
        options: vec![
            DeviceOption::range("dpi", (200, 8000, 50), dpi),
            DeviceOption::choice("profile", vec![1, 2], 1),
        ],
        ..mouse()
    };
    service.put(kept(1000));
    let library = Library::default();
    let set = |setting: &str, value| LogitechEdit::Setting {
        setting: setting.to_owned(),
        value: SettingValue::Number(value),
    };
    let shown = |body: ReplyBody| {
        let ReplyBody::Logitech(details) = body else {
            panic!("details")
        };
        let dpi = details.settings[0].kind.value();
        (dpi, details.pending, details.not_written)
    };
    let number = |value| Some(SettingValue::Number(value));
    for dpi in [1050, 1100, 1150] {
        let body = service.edit(CLIENT.0, 1, "logitech-1", set("dpi", dpi), &library);
        assert_eq!(shown(body.unwrap().unwrap()), (number(dpi), true, None));
    }
    assert_eq!(service.held.len(), 1);
    assert!(
        service
            .edit(CLIENT.0, 1, "logitech-1", set("dpi", 9000), &library)
            .is_err()
    );
    service.write_held();
    assert!(service.held[0].writing);
    // Moved again while it is written: shown, and written next.
    let body = service.edit(CLIENT.0, 1, "logitech-1", set("dpi", 1200), &library);
    assert_eq!(shown(body.unwrap().unwrap()).0, number(1200));
    let done = |result| Outcome::Set {
        key: "logitech-1".to_owned(),
        client: None,
        value: SettingValue::Number(1150),
        result,
    };
    let changed = Changed {
        option: DeviceOption::range("dpi", (200, 8000, 50), 1150),
        all: None,
        device: None,
    };
    assert!(service.finish(done(Ok(changed))).is_none());
    assert_eq!(shown(service.details("logitech-1")), (number(1200), true, None));
    // Another profile of the device: what was for this one goes first.
    let body = service.edit(CLIENT.0, 1, "logitech-1", set("profile", 2), &library);
    assert!(body.unwrap().is_none());
    assert!(service.held.iter().all(|held| held.writing));
    service.finish(done(Err("asleep".to_owned())));
    let (dpi, pending, why) = shown(service.details("logitech-1"));
    assert_eq!((dpi, pending, why.as_deref()), (number(1150), false, Some("asleep")));
}

#[test]
fn a_hyperx_keyboard_is_lit_as_the_user_chose() {
    let (mut service, _hands, _thread) = service();
    let device = Device {
        maker: Maker::HyperX,
        kind: Some(DeviceType::Keyboard),
        place: Place {
            endpoint: "hyperx keyboard, not plugged in".to_owned(),
            ..mouse().place
        },
        lights: rigsapp_hid::hyperx_lights::lights(&rigsapp_hid::hyperx_lights::models::MODELS[0]),
        key: "hyperx-1".to_owned(),
        ..mouse()
    };
    service.put(device.clone());
    let light = DeviceLight::Fixed {
        color: "FF0000".to_owned(),
        keys: BTreeMap::new(),
    };
    service.finish(Outcome::Lit {
        key: device.key.clone(),
        client: Some(CLIENT),
        light: Some(light.clone()),
        result: Ok(None),
    });
    let ReplyBody::Logitech(details) = service.details(&device.key) else {
        panic!("details")
    };
    assert_eq!(details.lighting.unwrap().light, Some(light));
    // Its painter works from now on, and says that it could not reach it.
    service.drive();
    let news = service.finished.recv_timeout(std::time::Duration::from_secs(5));
    assert!(matches!(news, Ok(Outcome::Driven(key, News::Said(_))) if key == device.key));
    service.shutdown();
}

#[test]
fn a_steelseries_mouse_shows_what_the_user_chose() {
    const BACK: u16 = STEELSERIES_BUTTONS + 4;
    let (mut service, hands, _thread) = service();
    let device = Device {
        maker: Maker::SteelSeries,
        controls: Vec::new(),
        remappable: vec![BACK],
        thumb_wheel_notch: None,
        guessed: vec!["dpi-step-1".to_owned()],
        read_only: false,
        ..mouse()
    };
    service.put(device.clone());
    let job = ControlJob {
        press: Some(ButtonAction::Disabled),
        ..ControlJob::default()
    };
    service.finish(Outcome::Diverted {
        key: device.key.clone(),
        client: CLIENT,
        control: BACK,
        job: Some(job.clone()),
        trigger: None,
        now: None,
        result: Ok(()),
    });
    let ReplyBody::Logitech(details) = service.details(&device.key) else {
        panic!("details")
    };
    assert_eq!(details.device.maker, "SteelSeries");
    assert!(details.guessed && details.single_keys && !details.keeps && !details.clicks_only);
    assert_eq!(details.controls[0].job, Some(job));
    // Given back when the mouse comes back; Rigsapp has nothing to do at each press.
    let wanted = &service.wanted()[&device.key];
    assert_eq!(
        (wanted.remaps.as_slice(), wanted.controls.len()),
        (&[(BACK, Remap::Nothing)][..], 0)
    );
    assert!(hands.take().is_empty());
}

#[test]
fn a_device_follows_the_others_and_keeps_what_the_user_chose() {
    use rigsapp_core::light_sync::{Follows, Pattern};
    use rigsapp_hid::logitech_hidpp20::Lights;
    use rigsapp_hid::logitech_hidpp20::onboard::LedEffect;
    use rigsapp_hid::logitech_hidpp20::options::OptionKind;

    let (mut service, _hands, _thread) = service();
    let red = LedEffect::Fixed {
        color: Rgb::new(0xFF, 0, 0),
    };
    let headset = Device {
        key: "headset".to_owned(),
        options: vec![DeviceOption {
            id: "light-1".to_owned(),
            kind: OptionKind::Light(vec![0, 1]),
            value: OptionValue::Light(red),
            detail: 0,
        }],
        place: Place {
            endpoint: "headset, not plugged in".to_owned(),
            ..mouse().place
        },
        ..mouse()
    };
    let razer = Device {
        key: "razer".to_owned(),
        maker: Maker::Razer,
        lights: Some(Lights::of_kinds(
            &[LightKind::Off, LightKind::Colours, LightKind::Cycle],
            Vec::new(),
        )),
        place: Place {
            endpoint: "razer, not plugged in".to_owned(),
            ..mouse().place
        },
        ..mouse()
    };
    service.put(headset);
    service.put(razer);
    let chosen = DeviceLight::Fixed {
        color: "00FF00".to_owned(),
        keys: BTreeMap::new(),
    };
    service.finish(Outcome::Lit {
        key: "razer".to_owned(),
        client: Some(CLIENT),
        light: Some(chosen.clone()),
        result: Ok(None),
    });
    let green = service.wanted()["razer"].light.clone();
    assert!(green.is_some());

    let mut sync = Sync {
        on: true,
        ..Sync::default()
    };
    let follows: Vec<(String, Follows)> = (service.followers(&sync.look).into_iter())
        .map(|one| (one.id, one.follows))
        .collect();
    assert_eq!(
        follows,
        [
            ("headset".to_owned(), Follows::Nearly(Pattern::Fixed)),
            ("razer".to_owned(), Follows::Nearly(Pattern::Cycle)),
        ]
    );
    service.set_sync(&sync);
    let light = |service: &Logitech| service.light(&service.find("razer").unwrap().device);
    assert!(matches!(light(&service), Some(Light::Cycle { period_ms: 6000, .. })));
    assert_eq!(service.wanted()["razer"].light, None, "shown once it is read");
    assert_eq!(
        service.own_lights["headset"],
        [("light-1".to_owned(), OptionValue::Light(red))]
    );
    // Read again, it says what it shows with the others: its page still tells its own.
    let shared = OptionValue::Light(LedEffect::Fixed {
        color: Rgb::new(0, 0, 0xFF),
    });
    let mut read = service.find("headset").unwrap().device.clone();
    read.options[0].value = shared;
    let place = read.place.clone();
    service.read_again(&place, Some(read));
    let ReplyBody::Logitech(details) = service.details("headset") else {
        panic!("details")
    };
    assert_eq!(
        details.settings[0],
        device_settings::shown(&DeviceOption {
            id: "light-1".to_owned(),
            kind: OptionKind::Light(vec![0, 1]),
            value: OptionValue::Light(red),
            detail: 0,
        })
    );
    let ReplyBody::Logitech(details) = service.details("razer") else {
        panic!("details")
    };
    assert_eq!(details.lighting.unwrap().light, Some(chosen));

    sync.left_out.insert("razer".to_owned());
    service.set_sync(&sync);
    assert_eq!(light(&service), green);
    assert_eq!(service.wanted()["razer"].light, green);
    service.set_sync(&Sync::default());
    assert!(service.own_lights.is_empty());
}

#[test]
fn a_keyboard_that_keeps_its_settings_follows_if_it_can_be_lit_for_a_moment() {
    use rigsapp_core::light_sync::Follows;
    use rigsapp_hid::kept_keyboards::Live;

    let (mut service, _hands, _thread) = service();
    let lights = Lights::of_kinds(&[LightKind::Off, LightKind::Colours], vec![1, 4]);
    let keyboard = |key: &str, live: bool| Device {
        key: key.to_owned(),
        maker: Maker::Small("ASUS"),
        kind: Some(DeviceType::Keyboard),
        lights: Some(lights.clone()),
        live: live.then(|| Live {
            lights: lights.clone(),
            every_ms: 100,
            leaves_ms: 0,
            by_itself: false,
            hides_own: true,
            may_stay: true,
        }),
        place: Place {
            endpoint: format!("{key}, not plugged in"),
            ..mouse().place
        },
        ..mouse()
    };
    service.put(keyboard("lit", true));
    service.put(keyboard("not lit", false));
    let sync = Sync {
        on: true,
        ..Sync::default()
    };
    let followers = service.followers(&sync.look);
    let told: Vec<_> = (followers.iter())
        .map(|one| (one.follows != Follows::Not, one.keeps_last))
        .collect();
    assert_eq!(told, [(true, true), (false, false)]);
    let shown = |service: &Logitech, key: &str| {
        let device = &service.find(key).unwrap().device;
        service.light(device).is_some_and(|light| is_painted(device, &light))
    };
    assert!(!shown(&service, "lit"));
    service.set_sync(&sync);
    assert!(shown(&service, "lit") && !shown(&service, "not lit"));
    service.set_sync(&Sync::default());
    assert!(!shown(&service, "lit"));
}
