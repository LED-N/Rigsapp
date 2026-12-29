//! Which bridges and lamps are on the network of this PC. Only when the user asks, or to find
//! again one that is linked and changed address.
//!
//! Hue, Nanoleaf and Elgato announce themselves by mDNS (RFC 6762): one question to everyone, answered to
//! the one who asks. Govee has a question of its own ([`super::govee`]).

use std::collections::BTreeMap;
use std::io;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, SocketAddrV4, ToSocketAddrs, UdpSocket};
use std::time::{Duration, Instant};

use rigsapp_core::lamps::{Brand, Found};

use super::http::Http;
use super::{elgato, govee, hue, nanoleaf};

const EVERYONE: SocketAddrV4 = SocketAddrV4::new(Ipv4Addr::new(224, 0, 0, 251), 5353);
const HUE: &str = "_hue._tcp.local";
const NANOLEAF: &str = "_nanoleafapi._tcp.local";
const ELGATO: &str = "_elg._tcp.local";
/// Philips' own list of the bridges that share the internet address of who asks.
const MAKER: &str = "discovery.meethue.com";

/// Everything that answers within `wait`; `seen` is told of each at once.
pub fn search(wait: Duration, seen: &mut dyn FnMut(Found)) {
    let until = Instant::now() + wait;
    let mut told = Vec::new();
    let mut tell = |found: Found| {
        if !told.contains(&found.id) {
            told.push(found.id.clone());
            seen(found);
        }
    };
    let sockets: Vec<UdpSocket> = local_addresses()
        .into_iter()
        .filter_map(|own| listen(own).ok())
        .collect();
    let govee = govee::Search::start();
    let question = question(&[HUE, NANOLEAF, ELGATO]);
    let mut asked = 0;
    let mut answered = Vec::new();
    let mut buffer = [0; 9000];
    while Instant::now() < until {
        // Said again: a question to everyone is easily lost by Wi-Fi.
        if asked < 3 && until.saturating_duration_since(Instant::now()) <= wait - wait / 4 * asked {
            asked += 1;
            for socket in &sockets {
                let _ = socket.send_to(&question, EVERYONE);
            }
            if let Some(govee) = &govee {
                govee.ask();
            }
        }
        for socket in &sockets {
            while let Ok((length, SocketAddr::V4(from))) = socket.recv_from(&mut buffer) {
                for service in services(&buffer[..length]) {
                    if answered.contains(&(*from.ip(), service.brand)) {
                        continue;
                    }
                    answered.push((*from.ip(), service.brand));
                    match service.brand {
                        Brand::Hue => {
                            if let Some(bridge) = hue::look_at(*from.ip()) {
                                tell(bridge);
                            }
                        }
                        _ => tell(service.found(*from.ip())),
                    }
                }
            }
        }
        for found in govee.iter().flat_map(govee::Search::answers) {
            tell(found);
        }
        std::thread::sleep(Duration::from_millis(40));
    }
}

/// Asks Philips where the bridges of this home are, when none answered.
pub fn ask_maker() -> Vec<Found> {
    let Ok(answer) = Http::site(MAKER).request("GET", "/", None, None) else {
        return Vec::new();
    };
    let bridges = answer.body.as_array().cloned().unwrap_or_default();
    let addresses = bridges
        .iter()
        .take(8)
        .filter_map(|bridge| bridge["internalipaddress"].as_str());
    addresses.filter_map(at).collect()
}

/// The bridge at an address typed by the user.
pub fn at(address: &str) -> Option<Found> {
    let address: Ipv4Addr = address.trim().parse().ok()?;
    is_home(address).then(|| hue::look_at(address))?
}

/// An address of a home network: nothing is ever sent to another one.
pub fn is_home(address: Ipv4Addr) -> bool {
    address.is_private() || address.is_link_local() || address.is_loopback()
}

fn listen(own: Ipv4Addr) -> io::Result<UdpSocket> {
    let socket = UdpSocket::bind((own, 0))?;
    socket.set_nonblocking(true)?;
    socket.set_multicast_ttl_v4(255)?;
    Ok(socket)
}

/// Those of this PC: a question leaves by the network of the address it is sent from.
pub fn local_addresses() -> Vec<Ipv4Addr> {
    let name = std::env::var("COMPUTERNAME").unwrap_or_default();
    let mut own = vec![Ipv4Addr::UNSPECIFIED];
    for address in (name.as_str(), 0).to_socket_addrs().into_iter().flatten() {
        if let IpAddr::V4(address) = address.ip()
            && is_home(address)
            && !address.is_loopback()
            && !own.contains(&address)
        {
            own.push(address);
        }
    }
    own
}

fn question(names: &[&str]) -> Vec<u8> {
    let count = u8::try_from(names.len()).unwrap_or(u8::MAX);
    let mut message = vec![0, 0, 0, 0, 0, count, 0, 0, 0, 0, 0, 0];
    for name in names {
        for label in name.split('.') {
            message.push(u8::try_from(label.len()).unwrap_or(63));
            message.extend_from_slice(label.as_bytes());
        }
        // PTR, IN, with an answer to this PC alone.
        message.extend_from_slice(&[0, 0, 12, 0x80, 1]);
    }
    message
}

#[derive(Debug, PartialEq, Eq)]
struct Service {
    brand: Brand,
    /// What it calls itself.
    name: String,
    text: BTreeMap<String, String>,
}

impl Service {
    fn found(self, address: Ipv4Addr) -> Found {
        let id = self.text.get("id").unwrap_or(&self.name);
        let (brand, port) = match self.brand {
            Brand::Elgato => ("elgato", elgato::PORT),
            _ => ("nanoleaf", nanoleaf::PORT),
        };
        Found {
            id: format!("{brand}-{}", id.replace([':', '/'], "").to_lowercase()),
            brand: self.brand,
            name: self.name,
            host: SocketAddrV4::new(address, port).to_string(),
        }
    }
}

/// What an answer announces. Anything odd in it: nothing.
fn services(message: &[u8]) -> Vec<Service> {
    parse(message).unwrap_or_default()
}

fn parse(message: &[u8]) -> Option<Vec<Service>> {
    let word = |at: usize| Some(u16::from_be_bytes([*message.get(at)?, *message.get(at + 1)?]));
    // An answer, not a question of someone else.
    if word(2)? & 0x8000 == 0 {
        return None;
    }
    let mut at = 12;
    for _ in 0..word(4)? {
        at = name(message, at)?.1 + 4;
    }
    let records = u32::from(word(6)?) + u32::from(word(8)?) + u32::from(word(10)?);
    let mut said: BTreeMap<String, BTreeMap<String, String>> = BTreeMap::new();
    for _ in 0..records.min(200) {
        let (owner, after) = name(message, at)?;
        let kind = word(after)?;
        let length = usize::from(word(after + 8)?);
        let start = after + 10;
        let data = message.get(start..start + length)?;
        at = start + length;
        match kind {
            12 => {
                said.entry(name(message, start)?.0).or_default();
            }
            16 => {
                let of = said.entry(owner).or_default();
                let mut rest = data;
                while let Some((&length, after)) = rest.split_first() {
                    let length = usize::from(length).min(after.len());
                    let pair = String::from_utf8_lossy(&after[..length]);
                    if let Some((key, value)) = pair.split_once('=') {
                        of.insert(key.to_lowercase(), value.to_owned());
                    }
                    rest = &after[length..];
                }
            }
            _ => {}
        }
    }
    let services = said.into_iter().filter_map(|(owner, text)| {
        let (brand, service) = [(Brand::Hue, HUE), (Brand::Nanoleaf, NANOLEAF), (Brand::Elgato, ELGATO)]
            .into_iter()
            .find(|(_, service)| owner.to_lowercase().ends_with(service))?;
        let name = owner[..owner.len() - service.len()].trim_end_matches('.').to_owned();
        (!name.is_empty()).then_some(Service { brand, name, text })
    });
    Some(services.collect())
}

/// A name, and where what follows it starts.
fn name(message: &[u8], mut at: usize) -> Option<(String, usize)> {
    let mut labels: Vec<String> = Vec::new();
    let mut after = None;
    // Each jump goes back in a correct message; a loop is a wrong one.
    for _ in 0..64 {
        let length = usize::from(*message.get(at)?);
        match length {
            0 => return Some((labels.join("."), after.unwrap_or(at + 1))),
            1..=63 => {
                let label = message.get(at + 1..at + 1 + length)?;
                labels.push(String::from_utf8_lossy(label).into_owned());
                at += 1 + length;
            }
            0xC0.. => {
                after.get_or_insert(at + 2);
                at = (length & 0x3F) << 8 | usize::from(*message.get(at + 1)?);
            }
            _ => return None,
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(owner: &[u8], kind: u8, data: &[u8]) -> Vec<u8> {
        let length = u16::try_from(data.len()).unwrap().to_be_bytes();
        [owner, &[0, kind, 0, 1, 0, 0, 0, 120], &length, data].concat()
    }

    #[test]
    fn a_bridge_and_panels_are_understood() {
        // The question comes back first, at 12; its name is pointed at afterwards.
        let mut message = question(&[HUE]);
        message[2] = 0x84;
        message[7] = 1;
        message[11] = 1;
        let named = [&b"\x10Hue Bridge - 0A1"[..], &[0xC0, 12]].concat();
        message.extend(record(&[0xC0, 12], 12, &named));
        message.extend(record(&named, 16, b"\x19bridgeid=001788fffe000001\x0fmodelid=BSB002\0"));
        let services = services(&message);
        assert_eq!(services.len(), 1);
        assert_eq!(
            (services[0].brand, services[0].name.as_str()),
            (Brand::Hue, "Hue Bridge - 0A1")
        );
        assert_eq!(services[0].text["bridgeid"], "001788fffe000001");

        let panels = Service {
            brand: Brand::Nanoleaf,
            name: "Shapes 1234".to_owned(),
            text: BTreeMap::from([("id".to_owned(), "AA:BB".to_owned())]),
        };
        let found = panels.found(Ipv4Addr::new(192, 168, 1, 9));
        assert_eq!(
            (found.id.as_str(), found.host.as_str()),
            ("nanoleaf-aabb", "192.168.1.9:16021")
        );
        let lamp = Service {
            brand: Brand::Elgato,
            name: "Elgato Key Light 1A2B".to_owned(),
            text: BTreeMap::from([("id".to_owned(), "3C:6A".to_owned())]),
        };
        let found = lamp.found(Ipv4Addr::new(192, 168, 1, 8));
        assert_eq!(
            (found.id.as_str(), found.host.as_str()),
            ("elgato-3c6a", "192.168.1.8:9123")
        );
    }

    #[test]
    fn a_broken_answer_says_nothing() {
        let mut message = question(&[HUE]);
        assert!(services(&message).is_empty(), "a question");
        message[2] = 0x84;
        message[7] = 9;
        assert!(services(&message).is_empty(), "cut");
        // A name that points at itself.
        message.extend([0xC0, u8::try_from(message.len()).unwrap()]);
        assert!(services(&message).is_empty());
        for length in 0..message.len() {
            services(&message[..length]);
        }
    }

    #[test]
    fn only_a_home_network_is_spoken_to() {
        assert!(is_home(Ipv4Addr::new(192, 168, 1, 2)) && is_home(Ipv4Addr::new(10, 0, 0, 2)));
        assert!(at("8.8.8.8").is_none() && at("example.com").is_none());
    }
}
