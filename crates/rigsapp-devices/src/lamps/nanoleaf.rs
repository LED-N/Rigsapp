//! Nanoleaf's light panels and lines, by the programming interface of their controller on the
//! home network. Written from its public description.
//!
//! The controller lets a program in while it waits for one, after its power button was held. A light
//! that moves is sent panel by panel, several times a second, in a mode made for that; any other
//! order ends it.

use std::net::{Ipv4Addr, SocketAddrV4, UdpSocket};
use std::time::Duration;

use rigsapp_core::lamps::{Brand, Found, Glow, Lamp, LampLight, Problem, Shape, full};
use rigsapp_core::light_show::Colour;
use serde_json::{Value, json};

use super::http::{Answer, Failure, Http, Trust};
use super::{Home, KeptLink, Link};

pub(super) const PORT: u16 = 16021;
const FRAMES: u16 = 60222;
const EACH: Duration = Duration::from_millis(100);
/// The first panels take a colour for all of them only.
const EACH_FIRST: Duration = Duration::from_millis(400);
const FIRST: &str = "NL22";
const KELVINS: (u16, u16) = (1200, 6500);
const MOST_PANELS: usize = 100;
/// Its only lamp.
const LAMP: &str = "all";

pub(super) fn pair(found: &Found, address: SocketAddrV4) -> Result<Option<KeptLink>, Failure> {
    let answer = Http::new(address, Trust::Plain).request("POST", "/api/v1/new", None, None)?;
    let key = answer.body["auth_token"]
        .as_str()
        .filter(|key| key.bytes().all(|byte| byte.is_ascii_alphanumeric()));
    Ok(key.map(|key| KeptLink {
        id: found.id.clone(),
        brand: Brand::Nanoleaf,
        name: found.name.clone(),
        host: address,
        key: key.to_owned(),
        certificate: String::new(),
        client_key: None,
    }))
}

pub(super) struct Panels {
    http: Http,
    host: Ipv4Addr,
    key: String,
    name: String,
    first: bool,
    /// From left to right.
    panels: Vec<u16>,
    /// Open while it takes pictures.
    frames: Option<UdpSocket>,
}

impl Panels {
    pub fn new(link: &KeptLink) -> Self {
        Self {
            http: Http::new(link.host, Trust::Plain),
            host: *link.host.ip(),
            key: link.key.clone(),
            name: link.name.clone(),
            first: false,
            panels: Vec::new(),
            frames: None,
        }
    }

    fn ask(&mut self, method: &str, path: &str, body: Option<&Value>) -> Result<Answer, Problem> {
        let path = format!("/api/v1/{}/{path}", self.key);
        let answer = self
            .http
            .request(method, &path, None, body)
            .map_err(|_| Problem::Silent)?;
        match answer.status {
            401 | 403 => Err(Problem::Refused),
            200..=299 => Ok(answer),
            _ => Err(Problem::Silent),
        }
    }
}

impl Link for Panels {
    fn read(&mut self) -> Result<Home, Problem> {
        let all = self.ask("GET", "", None)?.body;
        self.first = all["model"].as_str() == Some(FIRST);
        self.panels = panels(&all["panelLayout"]["layout"]);
        let mut lamp = lamp(&all, self.panels.len());
        if self.first {
            lamp.points = 1;
        }
        if lamp.name.is_empty() {
            lamp.name.clone_from(&self.name);
        }
        Ok(Home {
            lamps: vec![lamp],
            scenes: Vec::new(),
        })
    }

    fn set(&mut self, _: &str, light: &LampLight) -> Result<(), Problem> {
        self.frames = None;
        if !light.on {
            return self
                .ask("PUT", "state", Some(&json!({ "on": { "value": false } })))
                .map(|_| ());
        }
        let bright = json!({ "value": light.brightness });
        let order = match &light.glow {
            Glow::Own(effect) => {
                self.ask("PUT", "effects", Some(&json!({ "select": effect })))?;
                json!({ "on": { "value": true }, "brightness": bright })
            }
            Glow::White { kelvin } => json!({
                "on": { "value": true },
                "brightness": bright,
                "ct": { "value": (*kelvin).clamp(KELVINS.0, KELVINS.1) },
            }),
            Glow::Colour(colour) => {
                let (hue, saturation) = hue_of(*colour);
                json!({
                    "on": { "value": true },
                    "brightness": bright,
                    "hue": { "value": hue },
                    "sat": { "value": saturation },
                })
            }
            // Each picture says how bright it is.
            Glow::Moves { .. } | Glow::Painted { .. } => {
                let order = json!({ "on": { "value": true }, "brightness": { "value": 100 } });
                self.ask("PUT", "state", Some(&order))?;
                if !self.first {
                    let mode = json!({ "write": {
                        "command": "display",
                        "animType": "extControl",
                        "extControlVersion": "v2",
                    } });
                    self.ask("PUT", "effects", Some(&mode))?;
                    self.frames = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).ok();
                }
                return Ok(());
            }
        };
        self.ask("PUT", "state", Some(&order)).map(|_| ())
    }

    fn step(&self, _: usize) -> Duration {
        if self.first { EACH_FIRST } else { EACH }
    }

    fn checked(&self) -> bool {
        true
    }

    fn show(&mut self, _: &str, colours: &[Colour], brightness: f32, over: Duration) -> Result<(), Problem> {
        let share = (brightness / 100.0).clamp(0.0, 1.0);
        if let Some(frames) = &self.frames {
            let frame = frame(&self.panels, colours, share, over);
            // Lost, like any picture: the next one comes soon.
            let _ = frames.send_to(&frame, (self.host, FRAMES));
            return Ok(());
        }
        let Some(colour) = colours.first() else { return Ok(()) };
        let (hue, saturation) = hue_of(*colour);
        // Not "0", which turns it off.
        let bright = ((share * 100.0).round() as u8).max(1);
        let order = json!({
            "hue": { "value": hue },
            "sat": { "value": saturation },
            "brightness": { "value": bright },
        });
        self.ask("PUT", "state", Some(&order)).map(|_| ())
    }

    fn forget(&mut self) {
        // Its answer changes nothing: the key is forgotten here in any case.
        let _ = self.ask("DELETE", "", None);
    }
}

fn frame(panels: &[u16], colours: &[Colour], share: f32, over: Duration) -> Vec<u8> {
    let tenths = u16::try_from(over.as_millis() / 100).unwrap_or(1).max(1).to_be_bytes();
    let count = u16::try_from(panels.len()).unwrap_or(0).to_be_bytes();
    let mut frame = count.to_vec();
    for (panel, colour) in panels.iter().zip(colours.iter().cycle()) {
        frame.extend(panel.to_be_bytes());
        frame.extend(colour.0.map(|channel| (f32::from(channel) * share).round() as u8));
        // Its white, unused.
        frame.push(0);
        frame.extend(tenths);
    }
    frame
}

/// Those that light up: a controller and a connector have a place too.
fn panels(layout: &Value) -> Vec<u16> {
    const UNLIT: [u64; 6] = [1, 12, 16, 19, 20, 5];
    let all = layout["positionData"].as_array().into_iter().flatten();
    let mut all: Vec<(i64, i64, u16)> = all
        .filter(|panel| !panel["shapeType"].as_u64().is_some_and(|shape| UNLIT.contains(&shape)))
        .filter_map(|panel| {
            let id = u16::try_from(panel["panelId"].as_u64()?).ok().filter(|id| *id != 0)?;
            Some((panel["x"].as_i64()?, panel["y"].as_i64()?, id))
        })
        .take(MOST_PANELS)
        .collect();
    all.sort_unstable();
    all.into_iter().map(|(_, _, id)| id).collect()
}

fn lamp(all: &Value, panels: usize) -> Lamp {
    let state = &all["state"];
    let value = |of: &str| state[of]["value"].as_f64().unwrap_or(0.0);
    let selected = all["effects"]["select"].as_str().unwrap_or_default();
    let mode = state["colorMode"].as_str().unwrap_or_default();
    let glow = match mode {
        "ct" => Glow::White {
            kelvin: (value("ct") as u16).clamp(KELVINS.0, KELVINS.1),
        },
        // Between stars: what is no effect of the user's list.
        "effect" if !selected.starts_with('*') && !selected.is_empty() => Glow::Own(selected.to_owned()),
        _ => Glow::Colour(of_hue(value("hue") as f32, value("sat") as f32)),
    };
    let effects = all["effects"]["effectsList"].as_array().into_iter().flatten();
    Lamp {
        id: LAMP.to_owned(),
        name: all["name"].as_str().unwrap_or_default().to_owned(),
        room: None,
        shape: Shape::Panels,
        light: LampLight {
            on: state["on"]["value"].as_bool().unwrap_or(false),
            brightness: (value("brightness").round() as u8).clamp(1, 100),
            glow,
        },
        reachable: true,
        colours: true,
        kelvins: Some(KELVINS),
        points: u8::try_from(panels.max(1)).unwrap_or(u8::MAX),
        effects: effects.filter_map(Value::as_str).take(100).map(str::to_owned).collect(),
    }
}

/// Hue in degrees and saturation in percent.
pub(super) fn hue_of(colour: Colour) -> (u16, u8) {
    let [red, green, blue] = full(colour).0.0.map(f32::from);
    let most = red.max(green).max(blue).max(1.0);
    let range = most - red.min(green).min(blue);
    if range <= 0.0 {
        return (0, 0);
    }
    let hue = if most == red {
        (green - blue) / range
    } else if most == green {
        (blue - red) / range + 2.0
    } else {
        (red - green) / range + 4.0
    };
    let hue = (hue * 60.0).rem_euclid(360.0).round() as u16 % 360;
    (hue, (range / most * 100.0).round() as u8)
}

pub(super) fn of_hue(hue: f32, saturation: f32) -> Colour {
    let away = (saturation / 100.0).clamp(0.0, 1.0);
    let at = (hue / 60.0).rem_euclid(6.0);
    let channel = |shift: f32| {
        let level = (((at + shift).rem_euclid(6.0) - 3.0).abs() - 1.0).clamp(0.0, 1.0);
        ((1.0 - away + away * level) * 255.0).round() as u8
    };
    Colour([channel(0.0), channel(4.0), channel(2.0)])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all() -> Value {
        json!({
            "name": "Shapes 1234",
            "model": "NL42",
            "state": {
                "on": { "value": true }, "brightness": { "value": 60 }, "hue": { "value": 120 },
                "sat": { "value": 100 }, "ct": { "value": 3000 }, "colorMode": "hs",
            },
            "effects": { "select": "*Solid*", "effectsList": ["Forest", "Fireworks"] },
            "panelLayout": { "layout": { "positionData": [
                { "panelId": 30, "x": 200, "y": 0, "shapeType": 7 },
                { "panelId": 10, "x": 0, "y": 5, "shapeType": 7 },
                { "panelId": 0, "x": 0, "y": 0, "shapeType": 12 },
                { "panelId": 260, "x": 100, "y": 0, "shapeType": 8 },
            ] } },
        })
    }

    #[test]
    fn its_state_is_read() {
        let mut said = all();
        let panels = panels(&said["panelLayout"]["layout"]);
        assert_eq!(panels, [10, 260, 30], "from left to right, without the controller");
        let lamp_now = lamp(&said, 3);
        assert_eq!(lamp_now.light.glow, Glow::Colour(Colour([0, 255, 0])));
        assert_eq!((lamp_now.light.brightness, lamp_now.points), (60, 3));
        said["state"]["colorMode"] = json!("effect");
        said["effects"]["select"] = json!("Forest");
        assert_eq!(lamp(&said, 3).light.glow, Glow::Own("Forest".to_owned()));
        said["effects"]["select"] = json!("*ExtControl*");
        assert!(matches!(lamp(&said, 3).light.glow, Glow::Colour(_)));
    }

    #[test]
    fn a_picture_names_each_panel() {
        let colours = [Colour([255, 0, 0]), Colour([0, 0, 200])];
        assert_eq!(
            frame(&[10, 260, 30], &colours, 0.5, Duration::from_millis(100)),
            [
                0, 3, 0, 10, 128, 0, 0, 0, 0, 1, 1, 4, 0, 0, 100, 0, 0, 1, 0, 30, 128, 0, 0, 0, 0, 1
            ]
        );
    }

    #[test]
    fn colours_go_both_ways() {
        for colour in [
            [255, 0, 0],
            [0, 255, 0],
            [0, 0, 255],
            [255, 255, 255],
            [255, 128, 0],
            [255, 0, 128],
        ] {
            let (hue, saturation) = hue_of(Colour(colour));
            let back = of_hue(f32::from(hue), f32::from(saturation));
            for (one, other) in colour.into_iter().zip(back.0) {
                assert!(one.abs_diff(other) <= 3, "{colour:?} became {back}");
            }
        }
    }
}
