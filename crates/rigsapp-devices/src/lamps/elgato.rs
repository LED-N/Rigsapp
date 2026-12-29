//! Elgato's lamps: Key Light, Key Light Air, Key Light Mini and Ring Light, which have whites only,
//! and Light Strip. Written from public descriptions of what they answer on the home network.
//!
//! No key and no account. What they show of themselves: `lights`, a list of one, where a white is in
//! mireds and a colour in degrees and percent. A strip that plays a scene of its own says the whole
//! scene instead; said again as it was, it plays it again.

use std::net::SocketAddrV4;
use std::time::Duration;

use rigsapp_core::lamps::{Brand, Found, Glow, Lamp, LampLight, Problem, Shape};
use rigsapp_core::light_show::Colour;
use serde_json::{Value, json};

use super::http::{Http, Trust};
use super::nanoleaf::{hue_of, of_hue};
use super::{Home, KeptLink, Link};

pub(super) const PORT: u16 = 9123;
const LIGHTS: &str = "/elgato/lights";
const ABOUT: &str = "/elgato/accessory-info";
/// Its order goes by Wi-Fi to a small chip: more would pile up.
const EACH: Duration = Duration::from_millis(300);
const KELVINS: (u16, u16) = (2900, 7000);
const LAMP: &str = "all";

pub(super) fn link(found: &Found, address: SocketAddrV4) -> KeptLink {
    KeptLink {
        id: found.id.clone(),
        brand: Brand::Elgato,
        name: found.name.clone(),
        host: address,
        key: String::new(),
        certificate: String::new(),
        client_key: None,
    }
}

pub(super) struct Light {
    http: Http,
    /// The one its owner gave it once read.
    name: String,
    strip: bool,
    /// Its own scene, as it said it.
    scene: Option<Value>,
}

impl Light {
    pub fn new(link: &KeptLink) -> Self {
        Self {
            http: Http::new(link.host, Trust::Plain),
            name: link.name.clone(),
            strip: false,
            scene: None,
        }
    }

    fn ask(&mut self, method: &str, path: &str, body: Option<&Value>) -> Result<Value, Problem> {
        let answer = self
            .http
            .request(method, path, None, body)
            .map_err(|_| Problem::Silent)?;
        match answer.status {
            200..=299 => Ok(answer.body),
            _ => Err(Problem::Silent),
        }
    }

    fn order(&mut self, light: &Value) -> Result<(), Problem> {
        let order = json!({ "numberOfLights": 1, "lights": [light] });
        self.ask("PUT", LIGHTS, Some(&order)).map(|_| ())
    }
}

impl Link for Light {
    fn read(&mut self) -> Result<Home, Problem> {
        let said = self.ask("GET", LIGHTS, None)?;
        let now = said["lights"].get(0).cloned().ok_or(Problem::Stranger)?;
        // It lights up all the same without its name.
        if let Ok(about) = self.ask("GET", ABOUT, None) {
            let named = [&about["displayName"], &about["productName"]];
            if let Some(name) = named
                .into_iter()
                .filter_map(Value::as_str)
                .find(|name| !name.is_empty())
            {
                name.clone_into(&mut self.name);
            }
        }
        self.strip = now["temperature"].is_null();
        if scene_of(&now).is_some() {
            self.scene = Some(now.clone());
        }
        let known = self.scene.as_ref().and_then(scene_of);
        Ok(Home {
            lamps: vec![lamp(&self.name, &now, known)],
            scenes: Vec::new(),
        })
    }

    fn set(&mut self, _: &str, light: &LampLight) -> Result<(), Problem> {
        if !light.on {
            return self.order(&json!({ "on": 0 }));
        }
        let order = match &light.glow {
            Glow::White { kelvin } if !self.strip => {
                json!({ "on": 1, "brightness": light.brightness, "temperature": mireds(*kelvin) })
            }
            Glow::Colour(colour) if self.strip => {
                let (hue, saturation) = hue_of(*colour);
                json!({ "on": 1, "brightness": light.brightness, "hue": hue, "saturation": saturation })
            }
            Glow::Own(name) => match self.scene.clone().filter(|scene| scene_of(scene) == Some(name)) {
                Some(mut scene) => {
                    scene["on"] = json!(1);
                    scene["brightness"] = json!(light.brightness);
                    scene
                }
                None => json!({ "on": 1, "brightness": light.brightness }),
            },
            _ => json!({ "on": 1, "brightness": light.brightness }),
        };
        self.order(&order)
    }

    fn step(&self, _: usize) -> Duration {
        EACH
    }

    fn show(&mut self, _: &str, colours: &[Colour], brightness: f32, _: Duration) -> Result<(), Problem> {
        let brightness = (brightness.round() as u8).clamp(1, 100);
        let order = match colours.first() {
            Some(colour) if self.strip => {
                let (hue, saturation) = hue_of(*colour);
                json!({ "brightness": brightness, "hue": hue, "saturation": saturation })
            }
            _ => json!({ "brightness": brightness }),
        };
        self.order(&order)
    }
}

fn scene_of(light: &Value) -> Option<&str> {
    light["scene"].as_array()?;
    light["name"].as_str().filter(|name| !name.is_empty())
}

fn mireds(kelvin: u16) -> u32 {
    let kelvin = u32::from(kelvin.clamp(KELVINS.0, KELVINS.1));
    (1_000_000 / kelvin).clamp(143, 344)
}

fn lamp(name: &str, now: &Value, scene: Option<&str>) -> Lamp {
    let white = now["temperature"].as_f64();
    let number = |of: &str| now[of].as_f64().unwrap_or(0.0);
    let glow = match (white, scene_of(now)) {
        (Some(mireds), _) => Glow::White {
            // To the nearest fifty: what its own app shows.
            kelvin: (((1_000_000.0 / mireds.max(1.0) / 50.0).round() * 50.0) as u16).clamp(KELVINS.0, KELVINS.1),
        },
        (None, Some(scene)) => Glow::Own(scene.to_owned()),
        (None, None) => Glow::Colour(of_hue(number("hue") as f32, number("saturation") as f32)),
    };
    Lamp {
        id: LAMP.to_owned(),
        name: name.to_owned(),
        room: None,
        shape: if white.is_some() { Shape::Panels } else { Shape::Strip },
        light: LampLight {
            on: now["on"].as_u64() == Some(1),
            brightness: (number("brightness").round() as u8).clamp(1, 100),
            glow,
        },
        reachable: true,
        colours: white.is_none(),
        kelvins: white.map(|_| KELVINS),
        points: 1,
        effects: scene.map(str::to_owned).into_iter().collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_light_has_whites_only() {
        let now = json!({ "on": 1, "brightness": 40, "temperature": 213 });
        let lamp = lamp("Desk", &now, None);
        assert_eq!(lamp.light.glow, Glow::White { kelvin: 4700 });
        assert_eq!((lamp.light.on, lamp.light.brightness), (true, 40));
        assert!(!lamp.colours && lamp.kelvins == Some(KELVINS));
        assert_eq!([mireds(2900), mireds(7000), mireds(4700)], [344, 143, 212]);
        assert_eq!(mireds(1000), 344, "no warmer than it goes");
    }

    #[test]
    fn a_strip_says_a_colour_or_its_scene() {
        let now = json!({ "on": 0, "brightness": 10, "hue": 240.0, "saturation": 100.0 });
        let blue = lamp("Strip", &now, None);
        assert_eq!(blue.light.glow, Glow::Colour(Colour([0, 0, 255])));
        assert!(blue.colours && blue.kelvins.is_none() && !blue.light.on);
        let now = json!({ "on": 1, "id": "x", "name": "Aurora", "brightness": 80, "scene": [{ "hue": 1 }] });
        let playing = lamp("Strip", &now, scene_of(&now));
        assert_eq!(playing.light.glow, Glow::Own("Aurora".to_owned()));
        assert_eq!(playing.effects, ["Aurora"]);
    }
}
