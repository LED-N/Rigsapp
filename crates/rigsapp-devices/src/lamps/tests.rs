//! Against bridges that answer from this PC as real ones do: over TLS for Hue, plainly for
//! Nanoleaf.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, SocketAddrV4, TcpListener, UdpSocket};
use std::sync::{Arc, Mutex};

use native_tls::{Identity, TlsAcceptor};
use rigsapp_core::lamps::{Glow, Shape};
use serde_json::{Value, json};

use super::*;

const KEY: &str = "secret-key";
/// For these tests only: it opens nothing. The certificate and its key are in one PKCS#12 file
/// because Windows reads a key given apart as an RSA one, and this is an elliptic curve key.
const IDENTITY: &[u8] = include_bytes!("testdata/bridge.p12");
const PASSWORD: &str = "test";

#[derive(Default)]
struct State {
    pressed: bool,
    lights: BTreeMap<String, Value>,
    /// Every order, with the lamp it was for.
    orders: Vec<(String, Value)>,
    refuses: bool,
    busy: u32,
    /// It gives a key for its streams, and what it heard there.
    streams: bool,
    areas: BTreeMap<String, Value>,
    images: Vec<Vec<u8>>,
}

const STREAM_KEY: [u8; 16] = [0xAB; 16];
const AREA: &str = "01234567-89ab-cdef-0123-456789abcdef";

#[derive(Clone)]
struct Simulated {
    state: Arc<Mutex<State>>,
    address: SocketAddrV4,
}

fn light(id: &str, more: &Value) -> Value {
    let mut light = json!({
        "id": id,
        "owner": { "rid": format!("device-{id}"), "rtype": "device" },
        "metadata": { "name": format!("Lamp {id}"), "archetype": "sultan_bulb" },
        "on": { "on": true },
        "dimming": { "brightness": 40.0 },
        "color_temperature": { "mirek": 370, "mirek_schema": { "mirek_minimum": 153, "mirek_maximum": 500 } },
        "color": { "xy": { "x": 0.4573, "y": 0.41 } },
        "effects": { "effect_values": ["no_effect", "candle"], "status": "no_effect" },
    });
    for (key, value) in more.as_object().unwrap() {
        light[key] = value.clone();
    }
    light
}

impl Simulated {
    fn start() -> Self {
        let state = State {
            lights: BTreeMap::from([
                ("a".to_owned(), light("a", &json!({}))),
                (
                    "b".to_owned(),
                    light(
                        "b",
                        &json!({
                            "metadata": { "name": "Strip", "archetype": "hue_lightstrip" },
                            "gradient": { "points": [], "points_capable": 5 },
                        }),
                    ),
                ),
                ("plug".to_owned(), light("plug", &json!({ "dimming": null }))),
                (
                    "w".to_owned(),
                    light("w", &json!({ "color": null, "color_temperature": null })),
                ),
            ]),
            ..State::default()
        };
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let address = SocketAddrV4::new(Ipv4Addr::LOCALHOST, listener.local_addr().unwrap().port());
        let simulated = Self {
            state: Arc::new(Mutex::new(state)),
            address,
        };
        let acceptor = TlsAcceptor::new(Identity::from_pkcs12(IDENTITY, PASSWORD).unwrap()).unwrap();
        let bridge = simulated.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let (acceptor, bridge) = (acceptor.clone(), bridge.clone());
                std::thread::spawn(move || {
                    if let Ok(stream) = acceptor.accept(stream) {
                        serve(BufReader::new(stream), |method, path, key, body| {
                            bridge.answer(method, path, key, body)
                        });
                    }
                });
            }
        });
        simulated
    }

    fn answer(&self, method: &str, path: &str, key: Option<&str>, body: &Value) -> (u16, Value) {
        let mut state = self.state.lock().unwrap();
        match (method, path) {
            ("GET", "/api/config") => {
                return (
                    200,
                    json!({ "bridgeid": "001788FFFE000001", "name": "Hue Bridge", "modelid": "BSB002" }),
                );
            }
            ("POST", "/api") if state.pressed => {
                let mut said = json!({ "username": KEY });
                if state.streams && body["generateclientkey"] == true {
                    said["clientkey"] = json!("AB".repeat(16));
                }
                return (200, json!([{ "success": said }]));
            }
            ("POST", "/api") => return (200, json!([{ "error": { "type": 101 } }])),
            _ => {}
        }
        if key != Some(KEY) || state.refuses {
            return (403, Value::Null);
        }
        if state.busy > 0 {
            state.busy -= 1;
            return (429, Value::Null);
        }
        let data = match (method, path.trim_start_matches("/clip/v2/resource/")) {
            ("GET", "light") => state.lights.values().cloned().collect(),
            ("GET", "room") => json!([{
                "id": "room",
                "metadata": { "name": "Bedroom" },
                "children": [{ "rid": "device-a" }, { "rid": "device-b" }],
            }]),
            ("GET", "scene") => json!([
                { "id": "s", "metadata": { "name": "Relax" }, "group": { "rid": "room" }, "status": { "active": "inactive" } },
                { "id": "z", "metadata": { "name": "Zone" }, "group": { "rid": "zone" } },
            ]),
            ("GET", "zigbee_connectivity") => json!([
                { "owner": { "rid": "device-a" }, "status": "connected" },
                { "owner": { "rid": "device-w" }, "status": "connectivity_issue" },
            ]),
            ("GET", "entertainment") => json!([
                { "id": "stream-a", "owner": { "rid": "device-a" }, "renderer": true },
                { "id": "stream-b", "owner": { "rid": "device-b" }, "renderer": true,
                  "segments": { "segments": [{}, {}, {}] } },
                { "id": "stream-w", "owner": { "rid": "device-w" }, "renderer": false },
            ]),
            ("GET", "entertainment_configuration") => state.areas.values().cloned().collect(),
            ("POST", "entertainment_configuration") => {
                let mut area = body.clone();
                area["id"] = json!(AREA);
                area["status"] = json!("inactive");
                let mut channels = Vec::new();
                for place in body["locations"]["service_locations"].as_array().unwrap() {
                    let parts = if place["positions"].as_array().unwrap().len() > 1 {
                        3
                    } else {
                        1
                    };
                    for index in 0..parts {
                        let member = json!({ "service": place["service"], "index": index });
                        channels.push(json!({ "channel_id": channels.len(), "members": [member] }));
                    }
                }
                area["channels"] = json!(channels);
                state.areas.insert(AREA.to_owned(), area);
                json!([{ "rid": AREA, "rtype": "entertainment_configuration" }])
            }
            ("DELETE", what) => {
                let (_, id) = what.split_once('/').unwrap();
                json!([state.areas.remove(id).unwrap()["id"]])
            }
            (method, what) if what.starts_with("entertainment_configuration/") => {
                let (_, id) = what.split_once('/').unwrap();
                let Some(area) = state.areas.get_mut(id) else {
                    return (404, json!({ "data": [] }));
                };
                if method == "PUT" {
                    let start = body["action"] == "start";
                    area["status"] = json!(if start { "active" } else { "inactive" });
                }
                json!([area])
            }
            ("PUT", what) => {
                let (_, id) = what.split_once('/').unwrap();
                state.orders.push((id.to_owned(), body.clone()));
                if let Some(light) = state.lights.get_mut(id) {
                    if let Some(on) = body.get("on") {
                        light["on"] = on.clone();
                    }
                    if let Some(dimming) = body.get("dimming") {
                        light["dimming"] = dimming.clone();
                    }
                    if let Some(colour) = body.get("color") {
                        light["color"] = colour.clone();
                        light["color_temperature"]["mirek"] = Value::Null;
                    }
                    if let Some(white) = body.get("color_temperature") {
                        light["color_temperature"]["mirek"] = white["mirek"].clone();
                    }
                }
                json!([])
            }
            _ => return (404, Value::Null),
        };
        (200, json!({ "errors": [], "data": data }))
    }

    /// With the fast way, on the same port.
    fn that_streams() -> Self {
        let bridge = Self::start();
        bridge.state.lock().unwrap().streams = true;
        let socket = UdpSocket::bind(bridge.address).unwrap();
        let state = Arc::clone(&bridge.state);
        let (heard, images) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            loop {
                dtls::tests::serve(&socket, KEY, &STREAM_KEY, 0, &heard);
            }
        });
        std::thread::spawn(move || {
            for image in images {
                state.lock().unwrap().images.push(image);
            }
        });
        bridge
    }

    /// Those heard, once at least one is.
    fn images(&self) -> Vec<Vec<u8>> {
        for _ in 0..100 {
            let images = std::mem::take(&mut self.state.lock().unwrap().images);
            if !images.is_empty() {
                return images;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        Vec::new()
    }

    fn found(&self) -> Found {
        hue::look(self.address).unwrap()
    }

    fn link(&self) -> KeptLink {
        self.state.lock().unwrap().pressed = true;
        pair(&self.found()).unwrap().unwrap()
    }

    fn take_orders(&self) -> Vec<(String, Value)> {
        std::mem::take(&mut self.state.lock().unwrap().orders)
    }
}

fn serve<S: Read + Write>(mut stream: BufReader<S>, answer: impl Fn(&str, &str, Option<&str>, &Value) -> (u16, Value)) {
    loop {
        let mut first = String::new();
        if stream.read_line(&mut first).unwrap_or(0) == 0 {
            return;
        }
        let mut words = first.split_whitespace();
        let (method, path) = (words.next().unwrap(), words.next().unwrap());
        let (mut key, mut length) = (None, 0);
        loop {
            let mut header = String::new();
            stream.read_line(&mut header).unwrap();
            let Some((name, value)) = header.trim_end().split_once(": ") else {
                break;
            };
            match name {
                "hue-application-key" => key = Some(value.to_owned()),
                "Content-Length" => length = value.parse().unwrap(),
                _ => {}
            }
        }
        let mut body = vec![0; length];
        stream.read_exact(&mut body).unwrap();
        let body = serde_json::from_slice(&body).unwrap_or(Value::Null);
        let (status, body) = answer(method, path, key.as_deref(), &body);
        let body = body.to_string();
        // In two pieces, as a bridge does with a long list.
        let (one, other) = body.split_at(body.len() / 2);
        let mut said = format!("HTTP/1.1 {status} X\r\nTransfer-Encoding: chunked\r\n\r\n");
        for piece in [one, other].into_iter().filter(|piece| !piece.is_empty()) {
            said.push_str(&format!("{:x}\r\n{piece}\r\n", piece.len()));
        }
        said.push_str("0\r\n\r\n");
        if stream.get_mut().write_all(said.as_bytes()).is_err() {
            return;
        }
    }
}

const A: &str = "hue-001788fffe000001/a";
const B: &str = "hue-001788fffe000001/b";

fn home(bridge: &Simulated) -> Lamps {
    let mut lamps = Lamps::open(None);
    lamps.add(bridge.link());
    lamps.refresh(Duration::ZERO, true);
    lamps
}

fn shows(glow: Glow) -> LampLight {
    LampLight {
        on: true,
        brightness: 70,
        glow,
    }
}

fn moves(pattern: Pattern) -> LampLight {
    shows(Glow::Moves {
        pattern,
        colour: Colour([255, 0, 0]),
        period_ms: 4000,
    })
}

fn chosen(lamp: &str, light: LampLight) -> BTreeMap<String, LampLight> {
    BTreeMap::from([(lamp.to_owned(), light)])
}

#[test]
fn a_bridge_lets_rigsapp_in_once_its_button_is_pressed() {
    let bridge = Simulated::start();
    let found = bridge.found();
    assert_eq!((found.id.as_str(), found.brand), ("hue-001788fffe000001", Brand::Hue));
    assert!(pair(&found).unwrap().is_none(), "not pressed yet");
    let link = bridge.link();
    assert_eq!((link.key.as_str(), link.certificate.len()), (KEY, 64));

    let lamps = home(&bridge);
    let all = lamps.lamps();
    assert_eq!(all.len(), 3, "the plug is no lamp");
    let named = |name: &str| all.iter().find(|lamp| lamp.name == name).unwrap();
    let bulb = named("Lamp a");
    assert_eq!(
        (bulb.id.as_str(), bulb.room.as_deref(), bulb.points),
        (A, Some("Bedroom"), 1)
    );
    assert_eq!(bulb.light.glow, Glow::White { kelvin: 2702 });
    assert_eq!(
        (bulb.kelvins, bulb.effects.clone()),
        (Some((2000, 6535)), vec!["candle".to_owned()])
    );
    let strip = named("Strip");
    assert_eq!((strip.shape, strip.points, strip.reachable), (Shape::Strip, 5, true));
    let dim = named("Lamp w");
    assert!(!dim.reachable && !dim.colours && dim.kelvins.is_none());
    assert_eq!(
        lamps
            .scenes()
            .iter()
            .map(|scene| scene.name.as_str())
            .collect::<Vec<_>>(),
        ["Relax"]
    );
}

#[test]
fn nothing_is_said_to_another_bridge_at_its_address() {
    let bridge = Simulated::start();
    let mut link = bridge.link();
    link.certificate = "0".repeat(64);
    let mut lamps = Lamps::open(None);
    lamps.add(link);
    lamps.refresh(Duration::ZERO, true);
    assert_eq!(lamps.linked()[0].problem, Some(Problem::Stranger));
    assert!(bridge.take_orders().is_empty() && lamps.lamps().is_empty());
}

#[test]
fn a_light_is_kept_by_the_lamp() {
    let bridge = Simulated::start();
    let mut lamps = home(&bridge);
    lamps.set(&chosen(A, shows(Glow::White { kelvin: 4000 }))).unwrap();
    let orders = bridge.take_orders();
    assert_eq!(orders.len(), 1);
    assert_eq!(orders[0].1["color_temperature"]["mirek"], 250);
    assert_eq!(orders[0].1["dimming"]["brightness"], 70);
    assert_eq!(lamps.play(Instant::now(), 0), None, "nothing to come back for");

    // Its own effect, then a colour: the effect is stopped first.
    lamps.set(&chosen(A, shows(Glow::Own("candle".to_owned())))).unwrap();
    assert_eq!(bridge.take_orders()[1].1["effects"]["effect"], "candle");
    bridge.state.lock().unwrap().busy = 1;
    lamps.set(&chosen(A, shows(Glow::Colour(Colour([255, 0, 0]))))).unwrap();
    let orders = bridge.take_orders();
    assert_eq!(orders[0].1["effects"]["effect"], "no_effect");
    assert_eq!(orders[1].1["color"]["xy"]["x"], 0.6401);

    let mut off = shows(Glow::White { kelvin: 4000 });
    off.on = false;
    lamps.set(&chosen(A, off)).unwrap();
    assert_eq!(bridge.take_orders()[0].1, json!({ "on": { "on": false } }));
    lamps.close();
    assert!(bridge.take_orders().is_empty(), "it stays as the user left it");
}

#[test]
fn a_light_that_moves_gives_the_lamp_its_own_back() {
    let bridge = Simulated::start();
    let mut lamps = home(&bridge);
    lamps
        .set(&BTreeMap::from([
            (A.to_owned(), moves(Pattern::Wave)),
            (B.to_owned(), moves(Pattern::Wave)),
        ]))
        .unwrap();
    let start = Instant::now();
    let mut now = start;
    for _ in 0..4 {
        now = lamps.play(now, 0).unwrap();
    }
    assert_eq!(now - start, Duration::from_millis(800), "200 ms each: 400 for a lamp");
    let orders = bridge.take_orders();
    let (starts, moments) = orders.split_at(2);
    assert!(starts.iter().all(|(_, order)| order["on"]["on"] == true));
    assert!(
        moments.iter().all(|(_, order)| order.get("on").is_none()),
        "{moments:?}"
    );
    let strip = moments.iter().find(|(lamp, _)| lamp == "b").unwrap();
    assert_eq!(strip.1["gradient"]["points"].as_array().unwrap().len(), 5);
    assert_eq!(strip.1["dynamics"]["duration"], 400);
    assert_eq!(lamps.lamps()[0].light, moves(Pattern::Wave));

    // Turned off elsewhere: it stays so.
    bridge.state.lock().unwrap().lights.get_mut("a").unwrap()["on"]["on"] = json!(false);
    lamps.refresh(Duration::ZERO, true);
    bridge.take_orders();
    for _ in 0..4 {
        now = lamps.play(now, 1000).unwrap();
    }
    assert!(bridge.take_orders().iter().all(|(lamp, _)| lamp == "b"));

    lamps.close();
    let orders = bridge.take_orders();
    assert_eq!(orders.len(), 2);
    let white = 1_000_000 / 2702;
    assert!(
        orders
            .iter()
            .all(|(_, order)| order["color_temperature"]["mirek"] == white && order["dimming"]["brightness"] == 40)
    );
    // The choice is kept for the next start.
    assert_eq!(lamps.choice().moving.len(), 2);
}

#[test]
fn the_lamps_go_off_with_the_pc_and_keep_what_was_chosen() {
    let bridge = Simulated::start();
    let mut lamps = home(&bridge);
    lamps.set(&chosen(A, moves(Pattern::Wave))).unwrap();
    let mut now = Instant::now();
    for _ in 0..3 {
        now = lamps.play(now, 0).unwrap();
    }
    bridge.take_orders();
    lamps.turn_off();
    let orders = bridge.take_orders();
    assert!(
        !orders.is_empty()
            && orders
                .iter()
                .all(|(_, order)| *order == json!({ "on": { "on": false } }))
    );
    assert_eq!(lamps.play(now, 0), None, "nothing lights them again");
    // Rigsapp stops with the PC: not lit again either.
    lamps.close();
    assert!(bridge.take_orders().is_empty());
    assert_eq!(lamps.choice().moving.len(), 1);
}

#[test]
fn a_light_that_moves_is_streamed_to_a_bridge_that_can() {
    let bridge = Simulated::that_streams();
    let area = |name: &str, status: &str| json!({ "id": name, "metadata": { "name": name }, "status": status });
    // One of the user, at rest, and one that Rigsapp left behind.
    let areas = [("tv", area("tv", "inactive")), ("RigsApp", area("RigsApp", "active"))];
    bridge.state.lock().unwrap().areas = areas.map(|(id, area)| (id.to_owned(), area)).into();
    let mut lamps = home(&bridge);
    lamps
        .set(&BTreeMap::from([
            (A.to_owned(), moves(Pattern::Breathing)),
            (B.to_owned(), moves(Pattern::Wave)),
        ]))
        .unwrap();
    let start = Instant::now();
    let next = lamps.play(start, 2000).unwrap();
    assert_eq!(next - start, Duration::from_millis(40));
    assert_eq!(lamps.take_news(), ["Hue: 2 of 2 lamps that move are streamed to."]);
    let areas = || bridge.state.lock().unwrap().areas.keys().cloned().collect::<Vec<_>>();
    assert_eq!(areas(), [AREA, "tv"]);
    // Turned on, and not another order.
    assert_eq!(bridge.take_orders().len(), 2);
    let images = bridge.images();
    let image = &images[0];
    assert_eq!(image[..9], *b"HueStream");
    assert_eq!(image[9..16], [2, 0, 0, 0, 0, 1, 0]);
    assert_eq!(image[16..52], *AREA.as_bytes());
    let channels: Vec<u8> = image[52..].chunks(7).map(|channel| channel[0]).collect();
    assert_eq!(channels, [0, 1, 2, 3], "one for the bulb, three along the strip");
    let part = |at: usize| f32::from(u16::from_be_bytes([image[at], image[at + 1]])) / 65535.0;
    assert!(
        (part(53) - 0.64).abs() < 0.01 && (part(57) - 0.7).abs() < 0.001,
        "red, at 70 %"
    );

    // One gets a light of its own: only the other goes on, without its area being left behind.
    let red = shows(Glow::Colour(Colour([255, 0, 0])));
    lamps.set(&chosen(A, red)).unwrap();
    lamps.play(next, 2040).unwrap();
    let image = bridge.images().pop().unwrap();
    assert_eq!(image.len(), 52 + 3 * 7);
    assert_eq!(areas(), [AREA, "tv"]);

    // Another program takes the lamps: they are left to it, then told one by one.
    bridge.take_orders();
    bridge
        .state
        .lock()
        .unwrap()
        .areas
        .insert("tv".to_owned(), area("tv", "active"));
    bridge.state.lock().unwrap().areas.get_mut(AREA).unwrap()["status"] = json!("inactive");
    lamps.refresh(Duration::ZERO, true);
    let after = lamps.play(Instant::now(), 80);
    assert!(after.is_some());
    assert_eq!(areas(), ["tv"]);
    assert_eq!(bridge.take_orders().len(), 1);
    assert_eq!(lamps.take_news().len(), 1);

    lamps.close();
    assert_eq!(areas(), ["tv"]);
    let last = bridge.take_orders().pop().unwrap();
    assert_eq!((last.0.as_str(), &last.1["dimming"]["brightness"]), ("b", &json!(40)));
}

#[test]
fn a_bridge_linked_before_streams_once_linked_again() {
    let bridge = Simulated::that_streams();
    let folder = std::env::temp_dir().join(format!("rigsapp-lamps-again-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let file = folder.join("lamps.json");
    let mut lamps = Lamps::open(Some(file.clone()));
    lamps.add(bridge.link());
    lamps.refresh(Duration::ZERO, true);
    lamps.set(&chosen(A, moves(Pattern::Breathing))).unwrap();
    // As the Rigsapp of before kept it.
    let mut kept: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    kept["links"][0].as_object_mut().unwrap().remove("client_key").unwrap();
    std::fs::write(&file, kept.to_string()).unwrap();

    let mut lamps = Lamps::open(Some(file));
    lamps.refresh(Duration::ZERO, true);
    assert!(lamps.linked()[0].smoother_again);
    lamps.play(Instant::now(), 0);
    assert!(lamps.take_news().is_empty(), "one lamp at a time");
    let id = lamps.linked()[0].id.clone();
    assert!(lamps.again("hue-other").is_none());
    lamps.add(pair(&lamps.again(&id).unwrap()).unwrap().unwrap());
    lamps.refresh(Duration::ZERO, true);
    assert!(!lamps.linked()[0].smoother_again);
    lamps.play(Instant::now(), 40);
    assert_eq!(lamps.take_news(), ["Hue: 1 of 1 lamps that move are streamed to."]);
    lamps.close();
    std::fs::remove_dir_all(folder).unwrap();
}

#[test]
fn a_stopped_light_leaves_nothing_in_the_bridge() {
    let bridge = Simulated::that_streams();
    let mut lamps = home(&bridge);
    lamps.set(&chosen(A, moves(Pattern::Cycle))).unwrap();
    lamps.play(Instant::now(), 0).unwrap();
    assert_eq!(bridge.state.lock().unwrap().areas.len(), 1);
    lamps.close();
    assert!(bridge.state.lock().unwrap().areas.is_empty());
    assert_eq!(bridge.take_orders().pop().unwrap().1["dimming"]["brightness"], 40);
}

#[test]
fn lamps_follow_the_devices() {
    let bridge = Simulated::start();
    let mut lamps = home(&bridge);
    let look = Look {
        colour: Colour([0, 0, 255]),
        pattern: Pattern::Fixed,
        ..Look::default()
    };
    lamps.follow(true, Vec::new());
    assert_eq!(lamps.play(Instant::now(), 0), None);
    lamps.set_shared(Some(look));
    lamps.play(Instant::now(), 0);
    lamps.play(Instant::now(), 0);
    let orders = bridge.take_orders();
    assert_eq!(orders.len(), 2, "once each, and not the one that is silent: {orders:?}");
    assert_eq!(orders[0].1["color"]["xy"]["x"], 0.15);

    // Lit alone, one leaves; the other gets its white back when the devices have no common light.
    lamps.set(&chosen(A, shows(Glow::White { kelvin: 3000 }))).unwrap();
    assert!(lamps.choice().left_out.contains(A));
    bridge.take_orders();
    lamps.set_shared(None);
    lamps.play(Instant::now(), 0);
    let orders = bridge.take_orders();
    assert_eq!((orders.len(), orders[0].0.as_str()), (1, "b"));
}

#[test]
fn a_scene_takes_the_place_of_what_moves_in_its_room() {
    let bridge = Simulated::start();
    let mut lamps = home(&bridge);
    lamps.set(&chosen(A, moves(Pattern::Cycle))).unwrap();
    lamps.play(Instant::now(), 0);
    lamps.play_scene("hue-001788fffe000001/s").unwrap();
    bridge.take_orders();
    lamps.play(Instant::now(), 0);
    lamps.close();
    assert!(bridge.take_orders().is_empty() && lamps.choice().moving.is_empty());
    assert!(lamps.play_scene("hue-001788fffe000001/gone").is_err());
}

#[test]
fn choices_and_links_survive_a_restart_even_a_crash() {
    let folder = std::env::temp_dir().join(format!("rigsapp-lamps-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let file = folder.join("lamps.json");
    let bridge = Simulated::start();
    let mut lamps = Lamps::open(Some(file.clone()));
    lamps.add(bridge.link());
    lamps.refresh(Duration::ZERO, true);
    lamps.set(&chosen(A, moves(Pattern::Cycle))).unwrap();
    lamps.play(Instant::now(), 0);
    lamps.play(Instant::now() + Duration::from_secs(1), 700);
    drop(lamps);

    let mut lamps = Lamps::open(Some(file));
    assert!(lamps.play(Instant::now(), 0).is_some(), "it goes on");
    bridge.take_orders();
    lamps.unlink("hue-001788fffe000001");
    assert_eq!(
        bridge.take_orders()[0].1["dimming"]["brightness"],
        40,
        "the light of before the crash"
    );
    assert!(lamps.linked().is_empty() && lamps.play(Instant::now(), 0).is_none());
    std::fs::remove_dir_all(folder).unwrap();
}

#[test]
fn a_bridge_that_forgot_rigsapp_says_so() {
    let bridge = Simulated::start();
    let mut lamps = home(&bridge);
    bridge.state.lock().unwrap().refuses = true;
    let problem = lamps.set(&chosen(A, shows(Glow::White { kelvin: 3000 }))).unwrap_err();
    assert!(problem.contains("link them again"), "{problem}");
    assert_eq!(lamps.linked()[0].problem, Some(Problem::Refused));
    assert!(lamps.lamps().iter().all(|lamp| !lamp.reachable));
    // Left alone for a while, unless the user asks.
    bridge.state.lock().unwrap().refuses = false;
    lamps.refresh(Duration::ZERO, false);
    assert!(lamps.linked()[0].problem.is_some());
    lamps.refresh(Duration::ZERO, true);
    assert!(lamps.linked()[0].problem.is_none());
}

#[test]
fn panels_are_lit_one_by_one() {
    let orders: Arc<Mutex<Vec<(String, Value)>>> = Arc::default();
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let address = SocketAddrV4::new(Ipv4Addr::LOCALHOST, listener.local_addr().unwrap().port());
    let told = Arc::clone(&orders);
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            serve(BufReader::new(stream), |method, path, _, body| match (method, path) {
                ("POST", "/api/v1/new") => (200, json!({ "auth_token": "token" })),
                ("GET", "/api/v1/token/") => (
                    200,
                    json!({
                        "name": "Shapes", "model": "NL42",
                        "state": {
                            "on": { "value": true }, "brightness": { "value": 30 },
                            "ct": { "value": 3000 }, "colorMode": "ct",
                        },
                        "effects": { "select": "Forest", "effectsList": ["Forest"] },
                        "panelLayout": { "layout": { "positionData": [
                            { "panelId": 2, "x": 1, "y": 0, "shapeType": 7 },
                            { "panelId": 1, "x": 0, "y": 0, "shapeType": 7 },
                        ] } },
                    }),
                ),
                ("PUT", path) => {
                    told.lock().unwrap().push((path.to_owned(), body.clone()));
                    (200, Value::Null)
                }
                _ => (404, Value::Null),
            });
        }
    });
    let found = Found {
        id: "nanoleaf-1".to_owned(),
        brand: Brand::Nanoleaf,
        name: "Shapes".to_owned(),
        host: address.to_string(),
    };
    let link = nanoleaf::pair(&found, address).unwrap().unwrap();
    let mut lamps = Lamps::open(None);
    lamps.add(link);
    lamps.refresh(Duration::ZERO, true);
    assert_eq!(lamps.lamps()[0].points, 2);
    lamps.set(&chosen("nanoleaf-1/all", moves(Pattern::Wave))).unwrap();
    let start = Instant::now();
    assert_eq!(lamps.play(start, 2000), Some(start + Duration::from_millis(100)));
    lamps.close();
    let orders = orders.lock().unwrap();
    assert_eq!(orders[1].1["write"]["animType"], "extControl");
    assert_eq!(orders[2].1["ct"]["value"], 3000);
    assert_eq!(orders[2].1["brightness"]["value"], 30);
}

#[test]
fn a_key_light_breathes_then_gets_its_light_back() {
    let orders: Arc<Mutex<Vec<Value>>> = Arc::default();
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let address = SocketAddrV4::new(Ipv4Addr::LOCALHOST, listener.local_addr().unwrap().port());
    let told = Arc::clone(&orders);
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            serve(BufReader::new(stream), |method, path, _, body| match (method, path) {
                ("GET", "/elgato/lights") => (
                    200,
                    json!({ "numberOfLights": 1, "lights": [{ "on": 1, "brightness": 35, "temperature": 200 }] }),
                ),
                ("GET", "/elgato/accessory-info") => {
                    (200, json!({ "productName": "Elgato Key Light", "displayName": "Left" }))
                }
                ("PUT", "/elgato/lights") => {
                    told.lock().unwrap().push(body["lights"][0].clone());
                    (200, body.clone())
                }
                _ => (404, Value::Null),
            });
        }
    });
    let found = Found {
        id: "elgato-1".to_owned(),
        brand: Brand::Elgato,
        name: "Elgato Key Light 1A2B".to_owned(),
        host: address.to_string(),
    };
    let mut lamps = Lamps::open(None);
    lamps.add(pair(&found).unwrap().unwrap());
    lamps.refresh(Duration::ZERO, true);
    assert_eq!(lamps.lamps()[0].name, "Left");
    lamps.set(&chosen("elgato-1/all", moves(Pattern::Breathing))).unwrap();
    let start = Instant::now();
    assert_eq!(lamps.play(start, 2000), Some(start + Duration::from_millis(300)));
    lamps.close();
    let orders = orders.lock().unwrap();
    assert!(orders[1].get("on").is_none() && orders[1].get("hue").is_none());
    assert_eq!(
        orders.last(),
        Some(&json!({ "on": 1, "brightness": 35, "temperature": 200 }))
    );
}
