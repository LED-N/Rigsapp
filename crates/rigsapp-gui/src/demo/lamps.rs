//! Made-up connected lamps for `--demo`: they do as they are told, as the service would have them.

use super::word;
use rigsapp_core::lamps::{Brand, Found, Glow, LINK_SECONDS, Lamp, LampLight, Linked, Linking, Scene, Shape};
use rigsapp_core::light_show::Colour;
use rigsapp_ipc::{LampsDetails, LampsState, ReplyBody, RequestBody};

/// Nobody presses the button of a made-up bridge: it is taken as pressed after so many readings.
const PRESSED: u8 = 6;

/// The bridge is as an earlier Rigsapp linked it, from the next reading.
#[cfg(test)]
pub static EARLIER: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub struct Lamps {
    all: LampsDetails,
    waited: u8,
    pub revision: u64,
}

fn light(on: bool, brightness: u8, glow: Glow) -> LampLight {
    LampLight { on, brightness, glow }
}

fn lamp(id: &str, name: &str, shape: Shape, light: LampLight) -> Lamp {
    let strip = shape == Shape::Strip;
    Lamp {
        id: format!("hue-demo/{id}"),
        name: name.to_owned(),
        room: Some(word("Bureau", "Desk").to_owned()),
        shape,
        light,
        reachable: true,
        colours: shape != Shape::Spot,
        kelvins: Some((2200, 6500)),
        points: if strip { 5 } else { 1 },
        effects: if shape == Shape::Spot {
            Vec::new()
        } else {
            ["candle", "fire", "sparkle"].map(str::to_owned).to_vec()
        },
    }
}

fn linked() -> Linked {
    Linked {
        id: "hue-demo".to_owned(),
        brand: Brand::Hue,
        name: "Philips Hue Bridge".to_owned(),
        problem: None,
        smoother_again: false,
    }
}

fn lamps() -> Vec<Lamp> {
    let warm = |on, brightness| light(on, brightness, Glow::White { kelvin: 2400 });
    let colour = |brightness, colour| light(true, brightness, Glow::Colour(Colour(colour)));
    vec![
        lamp("1", word("Bureau", "Desk"), Shape::Table, warm(true, 80)),
        lamp("2", word("Plafond", "Ceiling"), Shape::Ceiling, warm(true, 60)),
        lamp(
            "3",
            word("Bande derrière l’écran", "Behind the screen"),
            Shape::Strip,
            colour(90, [112, 200, 60]),
        ),
        lamp("4", word("Chevet", "Bedside"), Shape::Table, warm(false, 35)),
    ]
}

fn scenes() -> Vec<Scene> {
    [
        (word("Bureau", "Desk"), word("Détente", "Relax")),
        (word("Bureau", "Desk"), word("Lecture", "Reading")),
        (word("Bureau", "Desk"), word("Veilleuse", "Nightlight")),
        (word("Bureau", "Desk"), word("Aurore", "Aurora")),
    ]
    .into_iter()
    .enumerate()
    .map(|(at, (room, name))| Scene {
        id: format!("scene-{at}"),
        name: name.to_owned(),
        room: Some(room.to_owned()),
        on: false,
    })
    .collect()
}

impl Default for Lamps {
    fn default() -> Self {
        Self {
            all: LampsDetails {
                linked: vec![linked()],
                lamps: lamps(),
                scenes: scenes(),
                follow: false,
                left_out: Vec::new(),
                searching: false,
                found: Vec::new(),
                linking: None,
                problem: None,
            },
            waited: 0,
            revision: 1,
        }
    }
}

impl Lamps {
    pub fn state(&self) -> LampsState {
        LampsState {
            linked: self.all.linked.len(),
            revision: self.revision,
        }
    }

    pub fn details(&self) -> LampsDetails {
        self.all.clone()
    }

    pub fn answer(&mut self, request: &RequestBody) -> ReplyBody {
        if *request != RequestBody::Lamps {
            self.revision += 1;
        }
        let all = &mut self.all;
        match request {
            RequestBody::Lamps => self.wait(),
            RequestBody::SetLamps { lights } => {
                for lamp in &mut all.lamps {
                    if let Some(light) = lights.get(&lamp.id) {
                        lamp.light = lamp.nearest(light);
                        if all.follow {
                            all.left_out.push(lamp.id.clone());
                        }
                    }
                }
            }
            RequestBody::FollowLamps { on, left_out } => {
                (all.follow, all.left_out) = (*on, left_out.clone());
            }
            RequestBody::SearchLamps { .. } => {
                (all.searching, self.waited) = (true, 0);
                all.found.clear();
            }
            RequestBody::LinkLamps { found } => {
                self.waited = 0;
                let known = (all.found.iter().map(|one| (&one.id, one.brand)))
                    .chain(all.linked.iter().map(|one| (&one.id, one.brand)));
                let brand = known.into_iter().find(|(id, _)| *id == found).map(|(_, brand)| brand);
                all.linking = brand.map(|brand| Linking {
                    id: found.clone(),
                    brand,
                    seconds_left: LINK_SECONDS,
                });
                if brand.is_some_and(|brand| !brand.has_button()) {
                    self.link();
                }
            }
            RequestBody::StopLinkingLamps => all.linking = None,
            RequestBody::UnlinkLamps { linked } => {
                all.linked.retain(|link| link.id != *linked);
                let own = format!("{linked}/");
                all.lamps.retain(|lamp| !lamp.id.starts_with(&own));
                if linked == "hue-demo" {
                    all.scenes.clear();
                }
            }
            RequestBody::PlayLampScene { scene } => {
                let room = all
                    .scenes
                    .iter()
                    .find(|one| one.id == *scene)
                    .and_then(|one| one.room.clone());
                for one in &mut all.scenes {
                    one.on = one.id == *scene;
                }
                for lamp in all.lamps.iter_mut().filter(|lamp| lamp.room == room) {
                    lamp.light = light(true, 55, Glow::White { kelvin: 2700 });
                }
            }
            _ => {}
        }
        ReplyBody::Lamps(Box::new(self.details()))
    }

    fn wait(&mut self) {
        self.waited = self.waited.saturating_add(1);
        #[cfg(test)]
        if EARLIER.swap(false, std::sync::atomic::Ordering::Relaxed) {
            self.all.linked[0].smoother_again = true;
        }
        if self.all.searching && self.waited > 1 {
            self.all.searching = false;
            let found = |id: &str, brand, name: &str| Found {
                id: id.to_owned(),
                brand,
                name: name.to_owned(),
                host: "192.168.1.20".to_owned(),
            };
            let new = [
                found("hue-demo", Brand::Hue, "Philips Hue Bridge"),
                found("nanoleaf-demo", Brand::Nanoleaf, "Nanoleaf Shapes"),
                found("govee-demo", Brand::Govee, "Govee H6199"),
            ];
            let linked = &self.all.linked;
            self.all.found = (new.into_iter())
                .filter(|one| linked.iter().all(|link| link.id != one.id))
                .collect();
        }
        if let Some(linking) = &mut self.all.linking {
            linking.seconds_left = LINK_SECONDS.saturating_sub(self.waited);
            if self.waited >= PRESSED {
                self.link();
            }
        }
    }

    fn link(&mut self) {
        let Some(id) = self.all.linking.take().map(|linking| linking.id) else {
            return;
        };
        if let Some(link) = self.all.linked.iter_mut().find(|link| link.id == id) {
            link.smoother_again = false;
            return;
        }
        let Some(at) = self.all.found.iter().position(|one| one.id == id) else {
            return;
        };
        let new = self.all.found.remove(at);
        if new.brand == Brand::Hue {
            self.all.linked.push(linked());
            self.all.lamps.extend(lamps());
            self.all.scenes = scenes();
        } else {
            let panels = new.brand == Brand::Nanoleaf;
            let shape = if panels { Shape::Panels } else { Shape::Bar };
            let glow = Glow::Colour(Colour([0, 210, 255]));
            let mut lamp = lamp("1", &new.name, shape, light(true, 80, glow));
            (lamp.id, lamp.room) = (format!("{}/1", new.id), None);
            lamp.points = 6;
            self.all.lamps.push(lamp);
            self.all.linked.push(Linked {
                id: new.id,
                brand: new.brand,
                name: new.name,
                problem: None,
                smoother_again: false,
            });
        }
    }
}
