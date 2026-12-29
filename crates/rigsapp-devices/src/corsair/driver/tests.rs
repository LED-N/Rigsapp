use rigsapp_hid::color::Rgb;
use rigsapp_hid::fake::{FakeTransport, SimulatedBragi};

use super::super::tests::found;
use super::super::{AllWanted, read_device};
use super::*;

const BACK: u16 = BUTTONS + Role::Back as u16;
const COLOURS: u8 = 0x01;

fn session(name: &str) -> (Session<SimulatedBragi>, Instant) {
    let found = found(name, 0);
    let mut device = Bragi::connect(SimulatedBragi::new(found.model), found.dialect, 0).unwrap();
    let options = device.read_options(found.model).unwrap();
    let now = Instant::now();
    (Session::new(&found, device, None, options, now), now)
}

fn still() -> Wanted {
    Wanted {
        options: vec![("dpi-steps".to_owned(), 2.into())],
        controls: vec![(BACK, false)],
        light: Some(Light::Colours {
            everywhere: Rgb::new(9, 8, 7),
            keys: Vec::new(),
        }),
        ..Wanted::default()
    }
}

fn dpi(session: &Session<SimulatedBragi>) -> u16 {
    let value = &session.device.transport().places[0].properties[&0x21];
    u16::from_le_bytes([value[0], value[1]])
}

/// The M75's buttons, by the bit each has in its reports.
fn press(session: &mut Session<SimulatedBragi>, role: Option<Role>, now: Instant) -> Vec<News> {
    let bit = role.map(|role| {
        let bragi::models::Parts::Mouse { buttons, .. } = session.model.parts else {
            unreachable!()
        };
        buttons.iter().position(|known| *known == role).unwrap()
    });
    let bits = bit.map_or(0u32, |bit| 1 << bit).to_le_bytes();
    session.heard(&[&[0, 2], &bits[..]].concat(), now)
}

#[test]
fn a_mouse_does_what_the_user_wants() {
    let (mut session, now) = session("M75");
    assert_eq!(session.give(still(), now), [""; 0]);
    let place = &session.device.transport().places[0];
    assert_eq!(place.properties[&0x03], [2], "software mode");
    assert!(place.resources[&COLOURS].contains(&9));
    assert_eq!(session.device.transport().pictures, 1);

    // A still picture is sent once; the device is called from time to time.
    let (wait, said) = session.tick(now);
    assert_eq!((wait, said.len()), (SIGN_OF_LIFE, 0));
    session.tick(now + SIGN_OF_LIFE);
    assert_eq!(session.device.transport().pictures, 1);

    assert_eq!(press(&mut session, Some(Role::Back), now), [News::Held(vec![BACK])]);
    assert_eq!(press(&mut session, None, now), [News::Held(Vec::new())]);
    // One without a job stays its own.
    assert_eq!(press(&mut session, Some(Role::Forward), now), []);
    press(&mut session, None, now);
}

#[test]
fn the_dpi_button_goes_through_the_steps() {
    let (mut session, now) = session("M75");
    session.give(still(), now);
    // 1200 is no step: the first.
    let mut seen = Vec::new();
    for _ in 0..3 {
        press(&mut session, Some(Role::Dpi), now);
        press(&mut session, None, now);
        seen.push(dpi(&session));
    }
    assert_eq!(seen, [800, 1600, 800]);
    session.move_dpi(DpiMove::Sniper(true)).unwrap();
    assert_eq!(dpi(&session), SNIPER_DPI);
    session.move_dpi(DpiMove::Sniper(false)).unwrap();
    session.move_dpi(DpiMove::Down).unwrap();
    assert_eq!(dpi(&session), 800);
    // Another choice leaves the DPI as the button left it.
    let mut wanted = still();
    session.move_dpi(DpiMove::Up).unwrap();
    wanted.options.push(("angle-snapping".to_owned(), 1.into()));
    session.give(wanted, now);
    assert_eq!(dpi(&session), 1600);
}

#[test]
fn moving_lights_wait_while_nobody_looks() {
    let (mut session, now) = session("M75");
    let wanted = Wanted {
        light: Some(Light::Cycle {
            period_ms: 4000,
            brightness: 100,
        }),
        ..Wanted::default()
    };
    session.give(wanted, now);
    let (wait, _) = session.tick(now);
    assert_eq!(wait, Duration::from_millis(lights::FRAME_MS.into()));
    session.tick(now + wait);
    assert_eq!(session.device.transport().pictures, 2);
    session.seen(false, now + wait);
    assert!(session.tick(now + wait).0 > Duration::from_secs(5));
    session.seen(true, now + wait);
    session.tick(now + wait);
    assert_eq!(session.device.transport().pictures, 3);
}

#[test]
fn a_device_that_comes_back_is_given_everything_again() {
    let (mut session, now) = session("M75");
    session.give(still(), now);
    session.device.transport_mut().places[0].asleep = true;
    let later = now + SIGN_OF_LIFE;
    session.tick(later);
    assert!(!session.awake);
    let place = &mut session.device.transport_mut().places[0];
    place.asleep = false;
    place.properties.insert(0x03, vec![1]);
    session.tick(later + TRY_AGAIN);
    assert!(session.awake);
    assert_eq!(session.device.transport().places[0].properties[&0x03], [2]);
    assert_eq!(session.device.transport().pictures, 2);

    // The PC slept.
    session.device.transport_mut().places[0]
        .properties
        .insert(0x03, vec![1]);
    session.tick(later + Duration::from_secs(3600));
    assert_eq!(session.device.transport().places[0].properties[&0x03], [2]);

    session.release(false);
    assert_eq!(session.device.transport().places[0].properties[&0x03], [1]);
}

#[test]
fn a_thread_drives_and_lets_go() {
    let (session, _) = session("K70 MAX");
    let (orders, received) = mpsc::channel();
    let (done, wait) = mpsc::channel();
    let mut depths = keys::depths(session.model);
    depths.truncate(1);
    let wanted = Wanted {
        depths,
        ..Wanted::default()
    };
    orders.send(Order::Give(Box::new(wanted))).unwrap();
    // The dial says nothing it does not do.
    orders.send(Order::Heard(vec![0, 0x05, 0, 0, 1])).unwrap();
    orders.send(Order::Stop { receiver: true, done }).unwrap();
    let said = std::cell::RefCell::new(Vec::new());
    run(session, &received, &|news| said.borrow_mut().push(news));
    assert!(wait.try_recv().is_ok());
    assert!(
        said.borrow().iter().all(|news| !matches!(news, News::Said(_))),
        "{said:?}"
    );
}

/// A mouse of before Bragi says nothing of itself: it is shown as when it is new.
#[test]
fn an_older_mouse_is_set_without_being_asked() {
    let found = found("IRONCLAW RGB", 0);
    let mut open = Bragi::connect(FakeTransport::recording(&[0]), found.dialect, 0).unwrap();
    let read = read_device(&mut open, &found, &AllWanted::new()).unwrap();
    assert!(open.transport().written.is_empty(), "only read");
    assert_eq!(read.guessed, ["dpi", "angle-snapping"]);

    let now = Instant::now();
    let mut session = Session::new(&found, open, None, read.options, now);
    assert_eq!(session.give(still(), now), [""; 0]);
    let sent = session.device.transport().written.clone();
    assert_eq!(sent[0][..5], [0, 7, 4, 2, 0], "led by Rigsapp");
    assert!(sent.iter().any(|report| report[1..3] == [7, 0x22]), "its lights");
    let back = [3, 1 << 3, 0, 0, 0];
    assert_eq!(session.heard(&back, now), [News::Held(vec![BACK])]);
    session.release(false);
    assert_eq!(session.device.transport().written.last().unwrap()[1..4], [7, 4, 1]);
}
