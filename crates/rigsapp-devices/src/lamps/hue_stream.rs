//! The fast lights of a Hue Bridge ("Entertainment"): 25 images a second for all the lamps at
//! once, over UDP, in place of an order now and then for one of them.
//!
//! The Bridge only streams to an "entertainment area". Rigsapp makes one of its own while a light
//! moves, and removes it afterwards: the areas of the user are never used nor changed. While
//! another program streams, it is left alone.

use std::collections::BTreeMap;
use std::io;
use std::net::SocketAddrV4;
use std::time::Duration;

use rigsapp_core::lamps::{Problem, to_xy};
use serde_json::{Value, json};

use super::Moment;
use super::dtls::Client;
use super::hue::{Bridge, text};

const PORT: u16 = 2100;
pub const EACH: Duration = Duration::from_millis(40);
/// What the user would see in the Hue app if Rigsapp was stopped too fast to remove it.
const NAME: &str = "RigsApp";
const AREA: &str = "entertainment_configuration";
/// What one area can hold.
const MOST_LAMPS: usize = 10;
const MOST_CHANNELS: usize = 20;

pub struct Stream {
    client: Client,
    area: String,
    /// What was asked for, whether or not each can be streamed to.
    pub asked: Vec<String>,
    /// The channels of each lamp that is streamed to, from one end to the other.
    pub channels: BTreeMap<String, Vec<u8>>,
    number: u8,
}

/// What stands in the way; the lamps are then told one by one, as without this.
fn not_now(why: &str) -> io::Error {
    io::Error::other(why.to_owned())
}

fn silent(_: Problem) -> io::Error {
    not_now("the Bridge does not answer")
}

impl Stream {
    pub fn open(bridge: &mut Bridge, address: SocketAddrV4, key: &[u8], lamps: &[String]) -> io::Result<Self> {
        for area in bridge.list(AREA).map_err(silent)? {
            if area["metadata"]["name"].as_str() == Some(NAME) {
                // Left by a Rigsapp that was stopped too fast.
                end(bridge, &text(&area["id"]));
            } else if area["status"].as_str() == Some("active") {
                return Err(not_now("another program streams to it"));
            }
        }
        // By the lamp, the part of it that streams.
        let parts = bridge.list("entertainment").map_err(silent)?;
        let lights = bridge.list("light").map_err(silent)?;
        let mut services = Vec::new();
        let mut places = Vec::new();
        let mut total = 0;
        for lamp in lamps {
            let Some(light) = lights.iter().find(|light| light["id"].as_str() == Some(lamp)) else {
                continue;
            };
            let part = parts.iter().find(|part| {
                part["renderer"].as_bool() == Some(true)
                    && match part["renderer_reference"]["rid"].as_str() {
                        Some(light) => light == lamp,
                        None => part["owner"]["rid"] == light["owner"]["rid"],
                    }
            });
            let Some(part) = part else {
                continue;
            };
            let segments = part["segments"]["segments"].as_array().map_or(1, Vec::len).max(1);
            if services.len() == MOST_LAMPS || total + segments > MOST_CHANNELS {
                break;
            }
            total += segments;
            // Where it stands does not matter: Rigsapp says itself what each one shows.
            let at = services.len() as f64 / MOST_LAMPS as f64 - 0.5;
            let mut positions = vec![json!({ "x": at, "y": 0.0, "z": 0.0 })];
            if segments > 1 {
                positions.push(json!({ "x": at + 0.05, "y": 0.0, "z": 0.0 }));
            }
            places.push(json!({
                "service": { "rid": part["id"], "rtype": "entertainment" },
                "positions": positions,
            }));
            services.push((text(&part["id"]), lamp.clone()));
        }
        if services.is_empty() {
            return Err(not_now("no lamp of it can be streamed to"));
        }
        let area = json!({
            "type": AREA,
            "metadata": { "name": NAME },
            "configuration_type": "other",
            "stream_proxy": { "mode": "auto" },
            "locations": { "service_locations": places },
        });
        let made = bridge.ask("POST", AREA, Some(&area)).map_err(silent)?;
        let area = text(&made.body["data"][0]["rid"]);
        if area.len() != 36 {
            return Err(not_now("it made no area"));
        }
        let started = Self::start(bridge, address, key, &area, &services);
        let (client, channels) = started.inspect_err(|_| end(bridge, &area))?;
        Ok(Self {
            client,
            area,
            asked: lamps.to_vec(),
            channels,
            number: 0,
        })
    }

    fn start(
        bridge: &mut Bridge,
        address: SocketAddrV4,
        key: &[u8],
        area: &str,
        services: &[(String, String)],
    ) -> io::Result<(Client, BTreeMap<String, Vec<u8>>)> {
        let path = format!("{AREA}/{area}");
        let made = bridge.list(&path).map_err(silent)?;
        let mut channels = BTreeMap::<String, Vec<(u64, u8)>>::new();
        for channel in made
            .first()
            .and_then(|area| area["channels"].as_array())
            .into_iter()
            .flatten()
        {
            let (Some(id), Some(member)) = (channel["channel_id"].as_u64(), channel["members"].get(0)) else {
                continue;
            };
            let lamp = services
                .iter()
                .find(|(service, _)| member["service"]["rid"].as_str() == Some(service));
            if let (Some((_, lamp)), Ok(id)) = (lamp, u8::try_from(id)) {
                let place = member["index"].as_u64().unwrap_or(0);
                channels.entry(lamp.clone()).or_default().push((place, id));
            }
        }
        if channels.is_empty() {
            return Err(not_now("its area has no channel"));
        }
        let channels = channels.into_iter().map(|(lamp, mut its)| {
            its.sort_unstable();
            (lamp, its.into_iter().map(|(_, id)| id).collect())
        });
        let channels = channels.collect();
        let identity = bridge.identity().map_err(silent)?;
        let started = bridge
            .ask("PUT", &path, Some(&json!({ "action": "start" })))
            .map_err(silent)?;
        if started.status >= 400 {
            return Err(not_now("it did not start"));
        }
        // A simulated Bridge has one port of its own for both.
        let port = if address.port() == super::hue::PORT {
            PORT
        } else {
            address.port()
        };
        let client = Client::connect(SocketAddrV4::new(*address.ip(), port), &identity, key)?;
        Ok((client, channels))
    }

    /// One image of all its lamps.
    pub fn show(&mut self, moments: &[Moment]) -> io::Result<()> {
        if self.client.is_over() {
            return Err(io::ErrorKind::ConnectionAborted.into());
        }
        let mut image = b"HueStream".to_vec();
        // Version 2.0, a number nobody reads, and colours as the lamps know them.
        image.extend([2, 0, self.number, 0, 0, 1, 0]);
        self.number = self.number.wrapping_add(1);
        image.extend(self.area.as_bytes());
        for moment in moments {
            let Some(channels) = self.channels.get(moment.lamp) else {
                continue;
            };
            for (channel, colour) in channels.iter().zip(&moment.colours) {
                let (x, y) = to_xy(*colour);
                image.push(*channel);
                for part in [x, y, moment.brightness.max(1.0) / 100.0] {
                    image.extend(((part.clamp(0.0, 1.0) * 65535.0).round() as u16).to_be_bytes());
                }
            }
        }
        self.client.send(&image)
    }

    /// Whether the Bridge still takes it from us: the user may have started another program.
    pub fn is_on(&self, bridge: &mut Bridge) -> bool {
        bridge.list(&format!("{AREA}/{}", self.area)).is_ok_and(|area| {
            area.first()
                .is_some_and(|area| area["status"].as_str() == Some("active"))
        })
    }

    pub fn end(self, bridge: &mut Bridge) {
        drop(self.client);
        end(bridge, &self.area);
    }
}

fn end(bridge: &mut Bridge, area: &str) {
    let path = format!("{AREA}/{area}");
    let _: Result<Value, Problem> = bridge
        .ask("PUT", &path, Some(&json!({ "action": "stop" })))
        .and_then(|_| bridge.ask("DELETE", &path, None))
        .map(|answer| answer.body);
}
