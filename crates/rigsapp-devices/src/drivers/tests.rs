use super::*;

const GUID: &str = "12345678-9abc-def0-1234-56789abcdef0";

fn node(instance: &str, container: Option<&str>, class: &str, driver: Option<(&str, i32)>) -> DriverNode {
    DriverNode {
        instance: instance.into(),
        container: container.map(Into::into),
        class: class.into(),
        name: format!("{class} device"),
        ids: vec![instance.rsplit_once('\\').unwrap().0.into()],
        driver: driver.map(|(provider, date)| InstalledDriver {
            provider: provider.into(),
            version: "1.0".into(),
            date: Some(date),
            inf: "a.inf".into(),
        }),
        ..DriverNode::default()
    }
}

fn offer(hardware_id: &str, date: i32) -> Offer {
    Offer {
        id: DriverId::new(GUID, 1).unwrap(),
        title: String::new(),
        provider: "Logitech".into(),
        hardware_id: hardware_id.into(),
        class: "HIDClass".into(),
        date: Some(date),
        licence: false,
    }
}

#[test]
fn only_a_guid_and_a_number_reach_the_administrator() {
    let id = DriverId::new(&GUID.to_uppercase(), 200).unwrap();
    assert_eq!(id.to_string(), format!("{GUID}/200"));
    assert_eq!(DriverId::parse(&id.to_string()), Some(id.clone()));
    assert_eq!(requested(&[id.to_string()]), Some(vec![id]));
    for wrong in [
        "",
        GUID,
        "12345678-9abc-def0-1234-56789abcdef0/",
        "12345678-9abc-def0-1234-56789abcdef0/-1",
        "12345678-9abc-def0-1234-56789abcdef0/+1",
        "12345678-9abc-def0-1234-56789abcdef0/1 or 1=1",
        "12345678-9abc-def0-1234-56789abcde'0/1",
        "123456789abc-def0-1234-56789abcdef0/1",
    ] {
        assert_eq!(DriverId::parse(wrong), None, "{wrong}");
        assert_eq!(requested(&[format!("{GUID}/1").as_str(), wrong]), None);
    }
    assert_eq!(requested::<&str>(&[]), None);
    assert_eq!(requested(&vec![format!("{GUID}/1"); MOST + 1]), None);
}

#[test]
fn a_device_is_all_that_shares_its_container() {
    let nodes = [
        node(r"USB\VID_046D&PID_C547\1", Some("mouse"), "USB", None),
        node(r"HID\VID_046D&PID_C547&MI_00\2", Some("mouse"), "Mouse", None),
        node(r"ROOT\OTHER\3", Some("mouse"), "HIDClass", None),
        node(r"USB\VID_046D&PID_0942\4", Some("webcam"), "USB", None),
    ];
    let found = device(&nodes, &[Target::usb("046D:C547").unwrap()]);
    assert_eq!(found.len(), 3);
    assert!(found.iter().all(|node| node.container.as_deref() == Some("mouse")));
    assert!(device(&nodes, &[]).is_empty());
    assert!(device(&nodes, &[Target::Usb(1, 2)]).is_empty());
}

#[test]
fn a_built_in_microphone_brings_its_sound_card_only() {
    let mut nodes = [
        node(r"SWD\MMDEVAPI\MIC", None, "AudioEndpoint", None),
        node(r"HDAUDIO\CARD\1", None, "MEDIA", None),
        node(r"PCI\OTHER\1", None, "Display", None),
    ];
    nodes[0].parent = Some(nodes[1].instance.clone());
    let target = Target::Named {
        class: &["AudioEndpoint"],
        name: "AudioEndpoint device".into(),
    };
    let found = device(&nodes, std::slice::from_ref(&target));
    assert_eq!(found, [&nodes[0], &nodes[1]]);
}

#[test]
fn the_makers_driver_is_shown_before_windows_own() {
    let nodes = [
        node(r"USB\A\1", None, "USB", Some(("Microsoft", 20_000))),
        node(r"HID\B\1", None, "Mouse", Some(("Logitech", 15_000))),
        node(r"HID\C\1", None, "Mouse", Some(("Logitech", 16_000))),
    ];
    let all: Vec<_> = nodes.iter().collect();
    assert_eq!(shown(&all).unwrap().date, Some(16_000));
    assert_eq!(shown(&all[..1]).unwrap().provider, "Microsoft");
    assert_eq!(shown(&[]), None);
}

#[test]
fn an_older_driver_or_the_makers_program_is_not_an_update() {
    let nodes = [
        node(r"HID\OWN\1", None, "Mouse", Some(("Logitech", 15_000))),
        node(r"HID\GENERIC\1", None, "Mouse", Some(("Microsoft", 13_320))),
        node(r"HID\NONE\1", None, "Mouse", None),
    ];
    let all: Vec<_> = nodes.iter().collect();
    let count = |offer: Offer| offers(&all, std::slice::from_ref(&offer)).len();
    assert_eq!(count(offer(r"hid\own", 15_001)), 1);
    assert_eq!(count(offer(r"HID\OWN", 15_000)), 0);
    assert_eq!(count(offer(r"HID\OWN", 10_000)), 0);
    // Windows' own, with the date it gives them all (2006-06-21).
    assert_eq!(count(offer(r"HID\GENERIC", 15_000)), 1);
    assert_eq!(count(offer(r"HID\NONE", 15_000)), 1);
    assert_eq!(count(offer(r"HID\ELSEWHERE", 30_000)), 0);
    // As seen on a real PC: no date at all.
    assert_eq!(count(offer(r"HID\GENERIC", 0)), 0);
    let mut program = offer(r"HID\GENERIC", 15_000);
    program.class = "SoftwareComponent".into();
    assert_eq!(count(program), 0);
}

#[test]
fn dates_and_codes() {
    assert_eq!(civil(0), (1970, 1, 1));
    assert_eq!(civil(13_320), (2006, 6, 21));
    assert_eq!(civil(-1), (1969, 12, 31));
    assert_eq!(Outcome::from_code(0), Outcome::Installed);
    assert_eq!(Outcome::from_code(3010), Outcome::Restart);
    assert_eq!(Outcome::from_code(0x8024_402C), Outcome::Failed(Problem::Offline));
    assert_eq!(Outcome::from_code(1), Outcome::Failed(Problem::Other(1)));
}
