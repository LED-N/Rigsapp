//! Each family against what its documentation says goes over the wire.

use super::*;
use crate::fake::FakeTransport;

fn model(id: &str) -> &'static Model {
    Model::find(id).unwrap()
}

fn deck(id: &str) -> Deck<FakeTransport> {
    let model = model(id);
    Deck::new(
        FakeTransport::recording(&[0x00, 0x02, 0x03, 0x05, 0x0B, 0x82, 0x88]),
        model,
        model.usb[0].1,
    )
}

fn dark(shape: Option<Shape>) -> Picture {
    let shape = shape.unwrap();
    Picture::plain(shape.width.into(), shape.height.into(), [9, 9, 9])
}

fn grain(shape: Option<Shape>) -> Picture {
    let mut picture = dark(shape);
    let mut value = 7u32;
    for byte in &mut picture.rgb {
        value = value.wrapping_mul(1_103_515_245).wrapping_add(12345);
        *byte = (value >> 16) as u8;
    }
    picture
}

#[test]
fn an_elgato_key_goes_in_parts_of_a_kilobyte() {
    let mut deck = deck("stream-deck-xl");
    deck.set_key(31, &grain(deck.model.key)).unwrap();
    let written = &deck.io.written;
    assert!(written.len() > 2);
    assert!(written.iter().all(|report| report.len() == 1024));
    assert_eq!(written[0][..8], [0x02, 0x07, 31, 0, 0xF8, 0x03, 0, 0]);
    assert_eq!(written[0][8..10], [0xFF, 0xD8]);
    let last = written.last().unwrap();
    let size = usize::from(u16::from_le_bytes([last[4], last[5]]));
    assert_eq!((last[3], usize::from(last[6])), (1, written.len() - 1));
    assert_eq!(last[8 + size - 2..8 + size], [0xFF, 0xD9]);
}

#[test]
fn the_older_ones_take_bmp() {
    let mut first = deck("stream-deck-2017");
    first.set_key(0, &dark(first.model.key)).unwrap();
    let written = &first.io.written;
    assert_eq!(written.len(), 2);
    assert!(written.iter().all(|report| report.len() == 8191));
    // The key at the left is the fifth of its row, counted from 1.
    assert_eq!(written[0][..6], [0x02, 0x01, 1, 0, 0, 5]);
    assert_eq!(written[1][..6], [0x02, 0x01, 2, 0, 1, 5]);
    assert_eq!(&written[0][16..18], b"BM");

    let mut mini = deck("stream-deck-mini");
    mini.set_key(5, &dark(mini.model.key)).unwrap();
    let written = &mini.io.written;
    assert_eq!(written.len(), (54usize + 80 * 80 * 3).div_ceil(1008));
    assert_eq!(written[0][..6], [0x02, 0x01, 0, 0, 0, 6]);
    assert_eq!(written.last().unwrap()[4], 1);
}

#[test]
fn the_strip_of_the_plus_is_drawn_dial_by_dial_and_that_of_the_plus_xl_whole() {
    let mut plus = deck("stream-deck-plus");
    plus.set_dial(2, &dark(plus.model.dial_screen)).unwrap();
    assert_eq!(plus.io.written[0][..10], [0x02, 0x0C, 0x90, 0x01, 0, 0, 200, 0, 100, 0]);

    let mut xl = deck("stream-deck-plus-xl");
    xl.set_dial(2, &dark(xl.model.dial_screen)).unwrap();
    assert!(xl.io.written.is_empty());
    xl.show().unwrap();
    assert_eq!(xl.io.written[0][..10], [0x02, 0x0C, 0, 0, 0, 0, 100, 0, 0xB0, 0x04]);
    let sent = xl.io.written.len();
    xl.show().unwrap();
    assert_eq!(xl.io.written.len(), sent);
}

#[test]
fn elgato_settings_are_feature_reports() {
    let mut neo = deck("stream-deck-neo");
    neo.set_brightness(70).unwrap();
    neo.set_button_colour(1, [1, 2, 3]).unwrap();
    neo.leave().unwrap();
    let features = &neo.io.features;
    assert_eq!(features[0][..4], [0x03, 0x08, 70, 0]);
    assert_eq!(features[1][..6], [0x03, 0x06, 9, 1, 2, 3]);
    assert_eq!(features[2][..3], [0x03, 0x02, 0]);
    assert!(features.iter().all(|report| report.len() == 32));

    let mut mini = deck("stream-deck-mini");
    mini.set_brightness(250).unwrap();
    assert_eq!(mini.io.features[0][..7], [0x05, 0x55, 0xAA, 0xD1, 0x01, 100, 0]);
    assert!(mini.set_glow([0; 3]).is_err());
}

#[test]
fn elgato_events() {
    let mut plus = Decoder::new(model("stream-deck-plus"));
    let keys = [1, 0, 8, 0, 0, 1, 0, 0, 0, 0, 0, 0];
    assert_eq!(plus.events(&keys), [Event::Key { key: 1, down: true }]);
    assert_eq!(plus.events(&keys), []);
    assert_eq!(
        plus.events(&[1, 0, 8, 0, 0, 0, 0, 0, 0, 0, 0, 0]),
        [Event::Key { key: 1, down: false }]
    );
    assert_eq!(
        plus.events(&[1, 3, 5, 0, 1, 0, 0xFE, 0, 3]),
        [Event::Turn { dial: 1, by: -2 }, Event::Turn { dial: 3, by: 3 }]
    );
    assert_eq!(
        plus.events(&[1, 3, 5, 0, 0, 1, 0, 0, 0]),
        [Event::Dial { dial: 0, down: true }]
    );
    assert_eq!(
        plus.events(&[1, 2, 14, 0, 2, 0, 0x58, 2, 10, 0]),
        [Event::Tap { dial: 3, long: true }]
    );
    let swipe = [1, 2, 14, 0, 3, 0, 0x58, 2, 10, 0, 0x20, 0, 10, 0];
    assert_eq!(plus.events(&swipe), [Event::Swipe { forward: true }]);
    assert_eq!(plus.events(&[1, 2]), []);

    let mut first = Decoder::new(model("stream-deck-2017"));
    let mut report = [0; 16];
    (report[0], report[1]) = (1, 1);
    assert_eq!(first.events(&report), [Event::Key { key: 4, down: true }]);

    let mut pedal = Decoder::new(model("stream-deck-pedal"));
    assert_eq!(
        pedal.events(&[1, 0, 3, 0, 0, 0, 1]),
        [Event::Key { key: 2, down: true }]
    );
}

#[test]
fn a_mirabox_picture_is_announced_then_shown() {
    let mut deck = deck("akp153");
    deck.wake().unwrap();
    deck.set_key(0, &grain(deck.model.key)).unwrap();
    deck.show().unwrap();
    let written = &deck.io.written;
    assert!(written.iter().all(|report| report.len() == 513));
    assert_eq!(&written[0][..9], b"\0CRT\0\0DIS");
    assert_eq!(&written[2][..11], b"\0CRT\0\0BAT\0\0");
    assert_eq!(written[2][13], 13);
    assert_eq!(&written[3][..3], [0, 0xFF, 0xD8]);
    assert_eq!(&written.last().unwrap()[..9], b"\0CRT\0\0STP");

    let mut m18 = self::deck("stream-dock-m18");
    m18.set_key(10, &dark(m18.model.key)).unwrap();
    m18.show().unwrap();
    m18.set_glow([1, 2, 3]).unwrap();
    let written = &m18.io.written;
    assert_eq!((written[0].len(), written[0][13]), (1025, 1));
    let glow = &written[written.len() - 1];
    assert_eq!(&glow[..14], b"\0CRT\0\0SETLB\x01\x02\x03");
    assert_eq!(glow[11 + 24 * 3 - 1..11 + 24 * 3 + 1], [3, 0]);
    assert!(!written.iter().any(|report| report.starts_with(b"\0CRT\0\0STP")));
}

fn acknowledged(code: u8, state: u8) -> Vec<u8> {
    let mut report = b"ACK\0\0OK\0\0".to_vec();
    report.extend([code, state, 0, 0]);
    report
}

#[test]
fn mirabox_events() {
    let mut akp = Decoder::new(model("akp153"));
    // The tables of pictures and of keys must be the reverse of each other.
    let expected = [4, 10, 16, 3, 9, 15, 2, 8, 14, 1, 7, 13, 0, 6, 12, 5, 11, 17];
    for (code, key) in (1..).zip(expected) {
        assert_eq!(
            akp.events(&acknowledged(code, 0)),
            [Event::Key { key, down: true }, Event::Key { key, down: false }]
        );
    }
    let mut m293 = Decoder::new(model("stream-dock-293s"));
    let expected = [4, 10, 16, 3, 9, 15, 2, 8, 14, 1, 7, 13, 0, 6, 12];
    for (code, key) in (1..).zip(expected) {
        assert_eq!(m293.events(&acknowledged(code, 1)), [Event::Key { key, down: true }]);
    }
    // The small screens of its last column are only looked at.
    assert_eq!(m293.events(&acknowledged(16, 1)), []);
    let mut m18 = Decoder::new(model("stream-dock-m18"));
    assert_eq!(m18.events(&acknowledged(0x30, 1)), [Event::Key { key: 16, down: true }]);
    assert_eq!(
        m18.events(&acknowledged(0x30, 0)),
        [Event::Key { key: 16, down: false }]
    );
    let mut akp03 = Decoder::new(model("akp03"));
    assert_eq!(akp03.events(&acknowledged(0x51, 0)), [Event::Turn { dial: 1, by: 1 }]);
    assert_eq!(
        akp03.events(&acknowledged(0x35, 0))[0],
        Event::Dial { dial: 1, down: true }
    );
    let mut n4 = Decoder::new(model("stream-dock-n4-pro"));
    assert_eq!(n4.events(&acknowledged(112, 0)), [Event::Turn { dial: 3, by: -1 }]);
    assert_eq!(n4.events(&acknowledged(53, 1))[0], Event::Dial { dial: 1, down: true });
    assert_eq!(n4.events(&acknowledged(66, 0)), [Event::Tap { dial: 2, long: false }]);
    assert_eq!(n4.events(&acknowledged(57, 0)), [Event::Swipe { forward: true }]);
    assert_eq!(n4.events(b"nothing"), []);
}

#[test]
fn a_mirabox_that_says_when_it_is_let_go_is_heard_once() {
    for id in ["akp03", "akp03r-2", "stream-dock-n3", "stream-dock-n3-first"] {
        let mut deck = Decoder::new(model(id));
        assert_eq!(
            deck.events(&acknowledged(2, 1)),
            [Event::Key { key: 1, down: true }],
            "{id}"
        );
        assert_eq!(
            deck.events(&acknowledged(2, 0)),
            [Event::Key { key: 1, down: false }],
            "{id}"
        );
        // One that only says "pressed".
        assert_eq!(deck.events(&acknowledged(2, 0)).len(), 2, "{id}");
        assert_eq!(
            deck.events(&acknowledged(0x33, 1)),
            [Event::Dial { dial: 0, down: true }]
        );
        assert_eq!(
            deck.events(&acknowledged(0x33, 0)),
            [Event::Dial { dial: 0, down: false }]
        );
    }
}

/// The picture of each key, and what the same key says, against the maker's own numbers.
#[test]
fn a_mirabox_key_shows_and_says_the_same_number() {
    let number = |id: &str, key: u8| {
        let mut deck = self::deck(id);
        deck.set_key(key, &dark(deck.model.key)).unwrap();
        deck.io.written[0][13]
    };
    let says = |id: &str, code: u8| Decoder::new(model(id)).events(&acknowledged(code, 1));
    for (id, key, picture, code) in [
        ("stream-dock-xl", 0, 25, 1),
        ("stream-dock-xl", 31, 8, 32),
        ("stream-dock-m3", 0, 11, 1),
        ("stream-dock-293-v3", 14, 5, 15),
        ("stream-dock-n4", 5, 6, 6),
        ("stream-dock-n1", 3, 1, 1),
        ("stream-dock-n1", 17, 15, 15),
        ("stream-dock-mini", 5, 6, 6),
    ] {
        assert_eq!(number(id, key), picture, "{id}");
        assert_eq!(says(id, code), [Event::Key { key, down: true }], "{id}");
    }
    assert_eq!(number("stream-dock-n1", 0), 16);
    assert_eq!(says("stream-dock-n1", 0x1F), [Event::Key { key: 19, down: true }]);
    assert_eq!(says("stream-dock-n1", 0x33), [Event::Turn { dial: 0, by: 1 }]);
    assert_eq!(says("stream-dock-m3", 0xA0), [Event::Turn { dial: 2, by: -1 }]);
    // Levers: a push to a side is a step, its return nothing.
    let mut xl = Decoder::new(model("stream-dock-xl"));
    assert_eq!(xl.events(&acknowledged(0x23, 1)), [Event::Turn { dial: 0, by: 1 }]);
    assert_eq!(xl.events(&acknowledged(0x23, 0)), []);
    assert_eq!(says("stream-dock-xl", 0x25), [Event::Dial { dial: 1, down: true }]);
    assert_eq!(says("stream-dock-mini", 0x24), [Event::Turn { dial: 0, by: -1 }]);
}

#[test]
fn the_n1_is_given_to_the_pc_and_back() {
    let mut n1 = deck("stream-dock-n1");
    n1.wake().unwrap();
    assert_eq!(&n1.io.written[0][..12], b"\0CRT\0\0MOD\0\x003");
    n1.leave().unwrap();
    assert_eq!(&n1.io.written.last().unwrap()[..12], b"\0CRT\0\0MOD\0\x001");
    // Its screens beside the dials of an N4 come before the keys.
    let mut n4 = deck("stream-dock-n4");
    n4.set_dial(3, &dark(n4.model.dial_screen)).unwrap();
    assert_eq!(n4.io.written[0][13], 4);
}

#[test]
fn ulanzi_pictures_go_in_one_archive_the_deck_can_read() {
    let mut deck = deck("ulanzi-d200");
    deck.wake().unwrap();
    assert_eq!(deck.io.written[0][..5], [0, 0x7C, 0x7C, 0, 2]);
    assert_eq!(&deck.io.written[1][3..11], [0, 6, 16, 0, 0, 0, b'2', b'|']);
    deck.io.written.clear();
    for key in 0..13 {
        deck.set_key(key, &dark(deck.model.key)).unwrap();
    }
    deck.set_info(&grain(deck.model.info)).unwrap();
    assert!(deck.io.written.is_empty());
    deck.show().unwrap();
    let written = &deck.io.written;
    assert_eq!(written[0][..5], [0, 0x7C, 0x7C, 0, 1]);
    assert!(written[1..].iter().all(|report| report[1] != 0 && report[1] != 0x7C));
    let mut archive = written[0][9..].to_vec();
    written[1..].iter().for_each(|report| archive.extend(&report[1..]));
    let length = u32::from_le_bytes(written[0][5..9].try_into().unwrap()) as usize;
    archive.truncate(length);
    assert!(archive.starts_with(b"PK\x03\x04"));
    let text = String::from_utf8_lossy(&archive);
    assert!(text.contains(r#""2_2":{"State":0,"ViewParam":[{"Icon":"icons/12-1.png"}]}"#));
    assert!(text.contains(r#""3_2":"#));

    deck.io.written.clear();
    deck.set_key(4, &dark(deck.model.key)).unwrap();
    deck.show().unwrap();
    assert_eq!(deck.io.written[0][..5], [0, 0x7C, 0x7C, 0, 0x0D]);
}

#[test]
fn ulanzi_events() {
    let mut deck = Decoder::new(model("ulanzi-d200"));
    let mut said = |index, marker, value| deck.events(&[0x7C, 0x7C, 1, 1, 4, 0, 0, 0, 0, index, marker, value]);
    assert_eq!(said(12, 1, 1), [Event::Key { key: 12, down: true }]);
    assert_eq!(said(13, 1, 1), [Event::Info]);
    assert_eq!(said(13, 1, 0), []);
    assert_eq!(said(16, 1, 1), [Event::Key { key: 14, down: true }]);
    assert_eq!(said(18, 2, 1), [Event::Dial { dial: 1, down: true }]);
    assert_eq!(said(19, 2, 4), [Event::Turn { dial: 2, by: -1 }]);
}

#[test]
fn a_loupedeck_draws_in_its_screen_then_shows_it() {
    let mut deck = deck("loupedeck-live");
    deck.set_key(5, &dark(deck.model.key)).unwrap();
    deck.set_dial(4, &dark(deck.model.dial_screen)).unwrap();
    deck.show().unwrap();
    deck.set_brightness(100).unwrap();
    deck.set_button_colour(7, [1, 2, 3]).unwrap();
    let written = &deck.io.written;
    assert_eq!(written.len(), 5);
    let size = 3 + 2 + 8 + 90 * 90 * 2u32;
    assert_eq!(written[0].len(), 14 + size as usize);
    assert_eq!(written[0][..6], [0x82, 0xFF, 0, 0, 0, 0]);
    assert_eq!(written[0][6..10], size.to_be_bytes());
    assert_eq!(
        written[0][14..27],
        [0xFF, 0x10, 1, 0, b'M', 0, 150, 0, 90, 0, 90, 0, 90]
    );
    assert_eq!(written[1][19..27], [1, 164, 0, 90, 0, 60, 0, 90]);
    assert_eq!(written[2], [0x82, 0x85, 0, 0, 0, 0, 5, 0x0F, 3, 0, b'M']);
    assert_eq!(written[3][6..], [4, 0x09, 4, 10]);
    assert_eq!(written[4][6..], [7, 0x02, 5, 0x0E, 1, 2, 3]);
}

#[test]
fn loupedeck_events_come_in_pieces() {
    let mut deck = Decoder::new(model("loupedeck-live"));
    let mut said = b"HTTP/1.1 101 Switching Protocols\r\n\r\n".to_vec();
    said.extend([0x82, 5, 5, 0x00, 0, 0x08, 0]);
    assert_eq!(deck.events(&said[..said.len() - 3]), []);
    assert_eq!(
        deck.events(&said[said.len() - 3..]),
        [Event::Key { key: 13, down: true }]
    );
    assert_eq!(
        deck.events(&[0x82, 5, 5, 0x01, 0, 0x04, 0xFF]),
        [Event::Turn { dial: 3, by: -1 }]
    );
    let touch = |command, x: u16, y: u16| {
        let ([x, x_low], [y, y_low]) = (x.to_be_bytes(), y.to_be_bytes());
        [0x82, 9, 9, command, 0, 0, x, x_low, y, y_low, 1]
    };
    assert_eq!(deck.events(&touch(0x4D, 200, 100)), [Event::Key { key: 5, down: true }]);
    assert_eq!(deck.events(&touch(0x4D, 210, 100)), []);
    assert_eq!(
        deck.events(&touch(0x6D, 210, 100)),
        [Event::Key { key: 5, down: false }]
    );
    assert_eq!(deck.events(&touch(0x4D, 450, 200)), []);
    assert_eq!(
        deck.events(&touch(0x6D, 450, 200)),
        [Event::Tap { dial: 5, long: false }]
    );
    deck.events(&touch(0x4D, 10, 200));
    assert_eq!(deck.events(&touch(0x6D, 10, 40)), [Event::Swipe { forward: true }]);

    let mut x = Decoder::new(model("razer-stream-controller-x"));
    assert_eq!(
        x.events(&[0x82, 5, 5, 0x00, 0, 0x29, 0]),
        [Event::Key { key: 14, down: true }]
    );
}

/// Whatever is asked, only the commands on the list go out.
#[test]
fn nothing_else_is_ever_sent() {
    for command in 0..=255u8 {
        let elgato = [0x02, command, 0, 0];
        assert_eq!(
            elgato::may_write(model("stream-deck-xl"), &elgato),
            [0x07, 0x0B, 0x0C, 0x0F, 0x10].contains(&command)
        );
        assert_eq!(elgato::may_write(model("stream-deck-mini"), &elgato), command == 1);
        assert_eq!(
            elgato::may_set(model("stream-deck-xl"), &[0x03, command, 50]),
            [0x02, 0x06, 0x08].contains(&command)
        );
        assert_eq!(
            ulanzi::may_write(&[0, 0x7C, 0x7C, 0, command], false),
            [1, 2, 6, 0x0A, 0x0D].contains(&command)
        );
        assert_eq!(
            loupedeck::may_write(&[0x82, 0x83, 0, 0, 0, 0, 3, command, 1]),
            [2, 9, 0x0F, 0x10].contains(&command)
        );
    }
    for text in [
        &b"LOG\0\0"[..],
        b"CLE\0\0\0",
        b"BGPIC",
        b"MOD\0\0",
        b"MOD\0\x002",
        b"HAN\0\0",
        b"QUCMD",
    ] {
        let mut report = b"\0CRT\0\0".to_vec();
        report.extend(text);
        report.resize(1025, 0);
        assert!(!mirabox::may_write(&report, false), "{text:?}");
    }
}

/// Every model takes a picture of its size everywhere it says it has one.
#[test]
fn every_model_shows_all_it_has() {
    for model in MODELS {
        let mut deck = deck(model.id);
        deck.wake().unwrap();
        deck.set_brightness(50).unwrap();
        for key in 0..model.keys {
            deck.set_key(key, &dark(model.key)).unwrap();
        }
        for dial in 0..model.dial_screens {
            deck.set_dial(dial, &dark(model.dial_screen)).unwrap();
        }
        if model.info.is_some() {
            deck.set_info(&dark(model.info)).unwrap();
        }
        for button in 0..model.buttons {
            assert_eq!(deck.set_button_colour(button, [1; 3]).is_ok(), model.button_lights);
        }
        for dial in 0..model.dials {
            assert_eq!(deck.set_dial_colour(dial, [1; 3]).is_ok(), model.dial_lights);
        }
        assert_eq!(deck.set_glow([1; 3]).is_ok(), model.glow > 0, "{}", model.name);
        deck.show().unwrap();
        deck.keep_alive().unwrap();
        deck.leave().unwrap();
        assert!(deck.set_key(model.keys, &Picture::plain(1, 1, [0; 3])).is_err());
    }
}
