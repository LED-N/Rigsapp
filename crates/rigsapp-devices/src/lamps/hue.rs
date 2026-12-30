//! Philips Hue, by its Bridge's own programming interface (CLIP v2), on the home network: no
//! account, no internet. Written from its public description.
//!
//! The Bridge lets a program in once the user has pressed its round button, and gives it a key of
//! its own: the other apps keep theirs. It takes about ten orders a second for all its lamps;
//! a light that moves goes a faster way when it can (`hue_stream`).

use std::collections::BTreeMap;
use std::net::{Ipv4Addr, SocketAddrV4};
use std::time::{Duration, Instant};

use rigsapp_core::lamps::{Brand, Found, Glow, KELVINS, Lamp, LampLight, Problem, Scene, Shape, from_xy, to_xy};
use rigsapp_core::light_show::Colour;
use serde_json::{Value, json};

use super::http::{Answer, Failure, Http, Trust};
use super::hue_stream::{self, Stream};
use super::{Home, KeptLink, Link, Moment};

pub(super) const PORT: u16 = 443;
/// The first Bridge, round, which does not know this interface.
const TOO_OLD: &str = "BSB001";
/// Between two orders, all lamps together.
const EACH: Duration = Duration::from_millis(110);
/// A lamp is not told more often: it glides from one colour to the next by itself.
const SMOOTH: Duration = Duration::from_millis(400);
/// Rooms and scenes change rarely.
const ROOMS: Duration = Duration::from_secs(30);
const MOST_POINTS: u8 = 5;
/// After the fast way failed, or was taken by another program.
const STREAMS_AGAIN: Duration = Duration::from_secs(300);
const NO_EFFECT: &str = "no_effect";

pub fn look_at(address: Ipv4Addr) -> Option<Found> {
    look(SocketAddrV4::new(address, PORT))
}

/// What says the bridge at this address to anyone.
pub(super) fn look(address: SocketAddrV4) -> Option<Found> {
    let config = Http::new(address, Trust::FirstSight)
        .request("GET", "/api/config", None, None)
        .ok()?
        .body;
    let id = config["bridgeid"].as_str()?.to_lowercase();
    if config["modelid"].as_str() == Some(TOO_OLD) || !id.bytes().all(|byte| byte.is_ascii_alphanumeric()) {
        return None;
    }
    Some(Found {
        id: format!("hue-{id}"),
        brand: Brand::Hue,
        name: config["name"].as_str().unwrap_or("Hue Bridge").to_owned(),
        host: address.to_string(),
    })
}

/// Asks to be let in: `None` until its button is pressed.
pub(super) fn pair(found: &Found, address: SocketAddrV4) -> Result<Option<KeptLink>, Failure> {
    let mut http = Http::new(address, Trust::FirstSight);
    // What the user sees in the list of apps of the Hue app.
    let who = json!({ "devicetype": "rigsapp#pc", "generateclientkey": true });
    let answer = http.request("POST", "/api", None, Some(&who))?.body;
    let client_key = text(&answer[0]["success"]["clientkey"]);
    let (Some(key), Some(certificate)) = (answer[0]["success"]["username"].as_str(), http.certificate()) else {
        return Ok(None);
    };
    Ok(Some(KeptLink {
        id: found.id.clone(),
        brand: Brand::Hue,
        name: found.name.clone(),
        host: address,
        key: key.to_owned(),
        certificate: certificate.to_owned(),
        client_key: Some(client_key),
    }))
}

pub(super) struct Bridge {
    http: Http,
    key: String,
    rooms: Option<Rooms>,
    lamps: BTreeMap<String, Known>,
    address: SocketAddrV4,
    /// For the fast way; empty for a Bridge that gave none.
    client_key: Vec<u8>,
    stream: Option<Stream>,
    /// Once it has worked, the lamps are asked now and then whether they are still on.
    streamed: bool,
    streams_again: Option<Instant>,
    news: Option<String>,
}

struct Rooms {
    read: Instant,
    /// By what a lamp belongs to.
    of: BTreeMap<String, String>,
    silent: Vec<String>,
    scenes: Vec<Scene>,
}

/// What a lamp can do that its [`Lamp`] does not say, and what it was last told.
#[derive(Default)]
struct Known {
    kelvins: Option<(u16, u16)>,
    points: u8,
    newer_effects: bool,
    plays: bool,
    colours: Vec<Colour>,
    brightness: Option<u32>,
}

impl Bridge {
    pub fn new(link: &KeptLink) -> Self {
        Self {
            http: Http::new(link.host, Trust::Known(link.certificate.clone())),
            key: link.key.clone(),
            rooms: None,
            lamps: BTreeMap::new(),
            address: link.host,
            client_key: from_hex(link.client_key.as_deref().unwrap_or_default()).unwrap_or_default(),
            stream: None,
            streamed: false,
            streams_again: None,
            news: None,
        }
    }

    fn no_stream(&mut self, why: &str) {
        self.streams_again = Some(Instant::now() + STREAMS_AGAIN);
        self.news = Some(format!("Hue: the lamps are told one by one ({why})."));
    }

    fn end_stream(&mut self) {
        if let Some(stream) = self.stream.take() {
            for lamp in stream.channels.keys() {
                if let Some(known) = self.lamps.get_mut(lamp) {
                    (known.colours, known.brightness) = (Vec::new(), None);
                }
            }
            stream.end(self);
        }
    }

    /// The name by which the fast way knows Rigsapp.
    pub(super) fn identity(&mut self) -> Result<String, Problem> {
        let answer = self
            .http
            .request("GET", "/auth/v1", Some(("hue-application-key", &self.key)), None);
        let answer = answer.map_err(|_| Problem::Silent)?;
        // Older Bridges use the key itself.
        Ok(answer.application.unwrap_or_else(|| self.key.clone()))
    }

    pub(super) fn ask(&mut self, method: &str, path: &str, body: Option<&Value>) -> Result<Answer, Problem> {
        let path = format!("/clip/v2/resource/{path}");
        for wait in [100, 300, 0] {
            let answer = self
                .http
                .request(method, &path, Some(("hue-application-key", &self.key)), body)
                .map_err(|failure| match failure {
                    Failure::Stranger => Problem::Stranger,
                    Failure::Silent(_) | Failure::Nonsense => Problem::Silent,
                })?;
            match answer.status {
                401 | 403 => return Err(Problem::Refused),
                // Too many at once.
                429 | 503 if wait > 0 => std::thread::sleep(Duration::from_millis(wait)),
                _ => return Ok(answer),
            }
        }
        Err(Problem::Silent)
    }

    pub(super) fn list(&mut self, kind: &str) -> Result<Vec<Value>, Problem> {
        match self.ask("GET", kind, None)?.body["data"].take() {
            Value::Array(all) => Ok(all),
            _ => Err(Problem::Silent),
        }
    }

    fn read_rooms(&mut self) -> Result<(), Problem> {
        let mut of = BTreeMap::new();
        let mut names = BTreeMap::new();
        for room in self.list("room")? {
            let name = room["metadata"]["name"].as_str().unwrap_or_default();
            names.insert(text(&room["id"]), name.to_owned());
            for child in room["children"].as_array().into_iter().flatten() {
                of.insert(text(&child["rid"]), name.to_owned());
            }
        }
        let links = self.list("zigbee_connectivity")?;
        let silent = links
            .iter()
            .filter(|link| link["status"].as_str().is_some_and(|status| status != "connected"));
        let silent = silent.map(|link| text(&link["owner"]["rid"])).collect();
        let scenes = self.list("scene")?;
        let scenes = scenes.iter().map(|scene| Scene {
            id: text(&scene["id"]),
            name: text(&scene["metadata"]["name"]),
            // A zone is not a room: no lamp says it is in it.
            room: names.get(scene["group"]["rid"].as_str().unwrap_or_default()).cloned(),
            on: scene["status"]["active"]
                .as_str()
                .is_some_and(|status| status != "inactive"),
        });
        let mut scenes: Vec<Scene> = scenes.filter(|scene| scene.room.is_some()).collect();
        scenes.sort_by(|one, other| (&one.room, &one.name).cmp(&(&other.room, &other.name)));
        self.rooms = Some(Rooms {
            read: Instant::now(),
            of,
            silent,
            scenes,
        });
        Ok(())
    }

    fn put(&mut self, lamp: &str, order: &Value) -> Result<(), Problem> {
        self.ask("PUT", &format!("light/{lamp}"), Some(order)).map(|_| ())
    }
}

impl Link for Bridge {
    fn read(&mut self) -> Result<Home, Problem> {
        if self.rooms.as_ref().is_none_or(|rooms| rooms.read.elapsed() > ROOMS) {
            self.read_rooms()?;
        }
        let lights = self.list("light")?;
        let mut home = Home::default();
        let Some(rooms) = &self.rooms else {
            return Err(Problem::Silent);
        };
        for light in &lights {
            // A plug, which is only on or off.
            if light["dimming"].is_null() {
                continue;
            }
            let owner = light["owner"]["rid"].as_str().unwrap_or_default();
            let (lamp, known) = lamp(
                light,
                rooms.of.get(owner),
                !rooms.silent.iter().any(|silent| silent == owner),
            );
            let before = self.lamps.remove(&lamp.id).unwrap_or_default();
            self.lamps.insert(
                lamp.id.clone(),
                Known {
                    colours: before.colours,
                    brightness: before.brightness,
                    ..known
                },
            );
            home.lamps.push(lamp);
        }
        // Those in no room last.
        home.lamps
            .sort_by_key(|lamp| (lamp.room.is_none(), lamp.room.clone(), lamp.name.clone()));
        home.scenes.clone_from(&rooms.scenes);
        if let Some(stream) = self.stream.take() {
            if stream.is_on(self) {
                self.stream = Some(stream);
            } else {
                stream.end(self);
                self.no_stream("another program took its place");
            }
        }
        Ok(home)
    }

    fn set(&mut self, lamp: &str, light: &LampLight) -> Result<(), Problem> {
        if self
            .stream
            .as_ref()
            .is_some_and(|stream| stream.channels.contains_key(lamp))
        {
            // Its next image says it all.
            if light.on && light.glow.moves() {
                return Ok(());
            }
            self.end_stream();
        }
        let known = self.lamps.entry(lamp.to_owned()).or_default();
        known.colours.clear();
        known.brightness = None;
        let effect = |known: &Known, name: &str| {
            if known.newer_effects {
                json!({ "effects_v2": { "action": { "effect": name } } })
            } else {
                json!({ "effects": { "effect": name } })
            }
        };
        if !light.on {
            return self.put(lamp, &json!({ "on": { "on": false } }));
        }
        let mut order = json!({ "on": { "on": true }, "dimming": { "brightness": light.brightness } });
        let mut stop = None;
        if let Glow::Own(name) = &light.glow {
            let playing = effect(known, name);
            known.plays = true;
            self.put(lamp, &order)?;
            return self.put(lamp, &playing);
        }
        if std::mem::take(&mut known.plays) {
            stop = Some(effect(known, NO_EFFECT));
        }
        match &light.glow {
            Glow::White { kelvin } => {
                if let Some((least, most)) = known.kelvins {
                    let mirek = 1_000_000 / u32::from((*kelvin).clamp(least, most));
                    order["color_temperature"] = json!({ "mirek": mirek });
                }
            }
            Glow::Colour(colour) => order["color"] = xy(*colour),
            Glow::Moves { .. } | Glow::Painted { .. } | Glow::Own(_) => {}
        }
        if let Some(stop) = stop {
            self.put(lamp, &stop)?;
        }
        self.put(lamp, &order)
    }

    fn step(&self, lamps: usize) -> Duration {
        EACH.max(SMOOTH / u32::try_from(lamps.max(1)).unwrap_or(1))
    }

    fn show(&mut self, lamp: &str, colours: &[Colour], brightness: f32, over: Duration) -> Result<(), Problem> {
        let known = self.lamps.entry(lamp.to_owned()).or_default();
        let mut order = json!({ "dynamics": { "duration": over.as_millis() as u64 } });
        // Only what changes: each part costs the lamps' radio as much as an order.
        if known.colours != colours {
            if known.points > 1 && colours.len() > 1 && colours.iter().any(|colour| *colour != colours[0]) {
                let points: Vec<Value> = colours.iter().map(|colour| json!({ "color": xy(*colour) })).collect();
                order["gradient"] = json!({ "points": points });
            } else if known.points > 0 {
                order["color"] = xy(colours[0]);
            }
            known.colours = colours.to_vec();
        }
        let brightness = brightness.clamp(1.0, 100.0);
        if known.brightness != Some((brightness * 10.0) as u32) {
            known.brightness = Some((brightness * 10.0) as u32);
            order["dimming"] = json!({ "brightness": (f64::from(brightness) * 10.0).round() / 10.0 });
        }
        if order.as_object().is_some_and(|order| order.len() == 1) {
            return Ok(());
        }
        self.put(lamp, &order)
    }

    fn checked(&self) -> bool {
        self.streamed
    }

    fn stream(&mut self, lamps: &[String]) -> BTreeMap<String, u8> {
        if self.stream.as_ref().is_some_and(|stream| stream.asked != lamps) {
            self.end_stream();
        }
        let may = !self.client_key.is_empty() && self.streams_again.is_none_or(|again| Instant::now() >= again);
        if self.stream.is_none() && !lamps.is_empty() && may {
            let key = self.client_key.clone();
            match Stream::open(self, self.address, &key, lamps) {
                Ok(stream) => {
                    let (streamed, asked) = (stream.channels.len(), lamps.len());
                    self.news = Some(format!("Hue: {streamed} of {asked} lamps that move are streamed to."));
                    (self.stream, self.streamed, self.streams_again) = (Some(stream), true, None);
                }
                Err(why) => self.no_stream(&why.to_string()),
            }
        }
        let channels = self.stream.iter().flat_map(|stream| &stream.channels);
        channels
            .map(|(lamp, its)| (lamp.clone(), u8::try_from(its.len()).unwrap_or(1)))
            .collect()
    }

    fn stream_step(&self) -> Duration {
        hue_stream::EACH
    }

    fn show_all(&mut self, moments: &[Moment]) {
        if let Some(Err(why)) = self.stream.as_mut().map(|stream| stream.show(moments)) {
            self.end_stream();
            self.no_stream(&why.to_string());
        }
    }

    fn take_news(&mut self) -> Option<String> {
        self.news.take()
    }

    fn forget(&mut self) {
        self.end_stream();
    }

    fn play_scene(&mut self, scene: &str) -> Result<(), Problem> {
        self.end_stream();
        self.rooms = None;
        self.ask(
            "PUT",
            &format!("scene/{scene}"),
            Some(&json!({ "recall": { "action": "active" } })),
        )
        .map(|_| ())
    }
}

fn from_hex(text: &str) -> Option<Vec<u8>> {
    let digits: Option<Vec<u8>> = text.chars().map(|digit| Some(digit.to_digit(16)? as u8)).collect();
    let pairs = digits?
        .chunks(2)
        .map(|pair| pair[0] << 4 | pair.get(1).unwrap_or(&0))
        .collect();
    Some(pairs)
}

pub(super) fn text(value: &Value) -> String {
    value.as_str().unwrap_or_default().to_owned()
}

/// Its own notation.
fn xy(colour: Colour) -> Value {
    let (x, y) = to_xy(colour);
    let round = |part: f32| (f64::from(part) * 10_000.0).round() / 10_000.0;
    json!({ "xy": { "x": round(x), "y": round(y) } })
}

fn read_xy(value: &Value) -> Option<Colour> {
    Some(from_xy(
        value["xy"]["x"].as_f64()? as f32,
        value["xy"]["y"].as_f64()? as f32,
    ))
}

fn kelvin(mirek: &Value) -> Option<u16> {
    let kelvin = 1_000_000_u64.checked_div(mirek.as_u64()?)?;
    let kelvin = u16::try_from(kelvin).unwrap_or(u16::MAX);
    Some(kelvin.clamp(*KELVINS.start(), *KELVINS.end()))
}

fn lamp(light: &Value, room: Option<&String>, reachable: bool) -> (Lamp, Known) {
    let white = &light["color_temperature"];
    let schema = &white["mirek_schema"];
    let kelvins = kelvin(&schema["mirek_maximum"]).zip(kelvin(&schema["mirek_minimum"]));
    let colour = read_xy(&light["color"]);
    let points = light["gradient"]["points_capable"].as_u64().unwrap_or(1).max(1);
    let points = u8::try_from(points).unwrap_or(MOST_POINTS).min(MOST_POINTS);
    let newer = &light["effects_v2"];
    let (values, playing) = if newer.is_null() {
        (&light["effects"]["effect_values"], &light["effects"]["status"])
    } else {
        (&newer["action"]["effect_values"], &newer["status"]["effect"])
    };
    let playing = playing.as_str().filter(|effect| *effect != NO_EFFECT);
    let effects = values.as_array().into_iter().flatten().filter_map(Value::as_str);
    let effects = effects
        .filter(|effect| *effect != NO_EFFECT)
        .map(str::to_owned)
        .collect();
    let glow = match (playing, kelvin(&white["mirek"]), colour) {
        (Some(effect), _, _) => Glow::Own(effect.to_owned()),
        (None, Some(kelvin), _) => Glow::White { kelvin },
        (None, None, Some(colour)) => Glow::Colour(colour),
        (None, None, None) => Glow::White { kelvin: 2700 },
    };
    let brightness = light["dimming"]["brightness"].as_f64().unwrap_or(100.0);
    let lamp = Lamp {
        id: text(&light["id"]),
        name: text(&light["metadata"]["name"]),
        room: room.cloned(),
        shape: shape(light["metadata"]["archetype"].as_str().unwrap_or_default()),
        light: LampLight {
            on: light["on"]["on"].as_bool().unwrap_or(false),
            brightness: (brightness.round() as u8).clamp(1, 100),
            glow,
        },
        reachable,
        colours: colour.is_some(),
        kelvins,
        points,
        effects,
    };
    let known = Known {
        kelvins,
        points: if colour.is_some() { points } else { 0 },
        newer_effects: !newer.is_null(),
        plays: playing.is_some(),
        ..Known::default()
    };
    (lamp, known)
}

/// Their names for the kinds of lamps.
fn shape(archetype: &str) -> Shape {
    let is = |words: &[&str]| words.iter().any(|word| archetype.contains(word));
    if is(&["lightstrip", "string_light"]) {
        Shape::Strip
    } else if is(&["play", "tube", "tv", "bar"]) {
        Shape::Bar
    } else if is(&["floor", "signe", "bollard"]) {
        Shape::Floor
    } else if is(&["spot"]) {
        Shape::Spot
    } else if is(&["ceiling", "pendant", "recessed", "chandelier"]) {
        Shape::Ceiling
    } else if is(&["table", "hue_go", "iris", "bloom", "lantern"]) {
        Shape::Table
    } else {
        Shape::Bulb
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_kinds_of_lamps_are_drawn_as_they_are() {
        for (archetype, expected) in [
            ("sultan_bulb", Shape::Bulb),
            ("hue_lightstrip_tv", Shape::Strip),
            ("hue_play", Shape::Bar),
            ("double_spot", Shape::Spot),
            ("pendant_round", Shape::Ceiling),
            ("table_shade", Shape::Table),
            ("floor_lantern", Shape::Floor),
            ("something_new", Shape::Bulb),
        ] {
            assert_eq!(shape(archetype), expected, "{archetype}");
        }
    }
}
