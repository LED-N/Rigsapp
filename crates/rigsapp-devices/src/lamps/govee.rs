//! Govee's lamps, by the local control that the user turns on for each in the Govee app. Written
//! from its public description. No key, and no order is acknowledged: a lamp only says how it is
//! when asked.

use std::io;
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4, UdpSocket};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use rigsapp_core::lamps::{Brand, Found, Glow, Lamp, LampLight, Problem, Shape, full, white};
use rigsapp_core::light_show::Colour;
use serde_json::{Value, json};

use super::find::local_addresses;
use super::{Home, KeptLink, Link};

const EVERYONE: SocketAddrV4 = SocketAddrV4::new(Ipv4Addr::new(239, 255, 255, 250), 4001);
/// Where they all answer, whoever asked.
const ANSWERS: u16 = 4002;
const ORDERS: u16 = 4003;
const EACH: Duration = Duration::from_millis(200);
const KELVINS: (u16, u16) = (2000, 9000);
const WAITS: Duration = Duration::from_millis(500);
const LAMP: &str = "all";

/// One at a time listens there.
static LISTENING: Mutex<()> = Mutex::new(());

pub(super) struct Search {
    answers: UdpSocket,
    /// The questions leave by every network of this PC, from the port of the answers.
    _turn: MutexGuard<'static, ()>,
}

impl Search {
    pub fn start() -> Option<Self> {
        let turn = LISTENING.lock().unwrap_or_else(PoisonError::into_inner);
        let answers = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, ANSWERS)).ok()?;
        answers.set_nonblocking(true).ok()?;
        Some(Self { answers, _turn: turn })
    }

    pub fn ask(&self) {
        let question = message("scan", &json!({ "account_topic": "reserve" }));
        let _ = self.answers.send_to(&question, EVERYONE);
        for own in local_addresses() {
            if let Ok(socket) = UdpSocket::bind((own, 0)) {
                let _ = socket.send_to(&question, EVERYONE);
            }
        }
    }

    pub fn answers(&self) -> Vec<Found> {
        let mut buffer = [0; 2048];
        let mut found = Vec::new();
        while let Ok((length, SocketAddr::V4(from))) = self.answers.recv_from(&mut buffer) {
            found.extend(announced(&buffer[..length], *from.ip()));
        }
        found
    }
}

fn announced(message: &[u8], from: Ipv4Addr) -> Option<Found> {
    let said: Value = serde_json::from_slice(message).ok()?;
    if said["msg"]["cmd"].as_str() != Some("scan") {
        return None;
    }
    let data = &said["msg"]["data"];
    let id = data["device"].as_str()?.replace([':', '/'], "").to_lowercase();
    Some(Found {
        id: format!("govee-{id}"),
        brand: Brand::Govee,
        name: format!("Govee {}", data["sku"].as_str().unwrap_or_default())
            .trim()
            .to_owned(),
        host: SocketAddrV4::new(from, ORDERS).to_string(),
    })
}

pub(super) fn link(found: &Found, address: SocketAddrV4) -> KeptLink {
    KeptLink {
        id: found.id.clone(),
        brand: Brand::Govee,
        name: found.name.clone(),
        host: address,
        key: String::new(),
        certificate: String::new(),
        client_key: None,
    }
}

pub(super) struct Alone {
    host: SocketAddrV4,
    name: String,
    socket: Option<UdpSocket>,
    /// What it was last told: it says little of it itself.
    told: Option<LampLight>,
    brightness: Option<u8>,
}

impl Alone {
    pub fn new(link: &KeptLink) -> Self {
        Self {
            host: link.host,
            name: link.name.clone(),
            socket: None,
            told: None,
            brightness: None,
        }
    }

    fn order(&mut self, name: &str, data: &Value) -> Result<(), Problem> {
        if self.socket.is_none() {
            self.socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).ok();
        }
        let sent = self
            .socket
            .as_ref()
            .map(|socket| socket.send_to(&message(name, data), self.host));
        if !matches!(sent, Some(Ok(_))) {
            self.socket = None;
            return Err(Problem::Silent);
        }
        Ok(())
    }

    fn colour(&mut self, colour: Colour, kelvin: u16) -> Result<(), Problem> {
        let [r, g, b] = colour.0;
        let order = json!({ "color": { "r": r, "g": g, "b": b }, "colorTemInKelvin": kelvin });
        self.order("colorwc", &order)
    }

    fn status(&self) -> io::Result<Value> {
        let _turn = LISTENING.lock().unwrap_or_else(PoisonError::into_inner);
        let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, ANSWERS))?;
        let mut buffer = [0; 2048];
        for _ in 0..2 {
            socket.send_to(&message("devStatus", &json!({})), self.host)?;
            let until = Instant::now() + WAITS;
            while let Some(left) = until
                .checked_duration_since(Instant::now())
                .filter(|left| !left.is_zero())
            {
                socket.set_read_timeout(Some(left))?;
                let Ok((length, from)) = socket.recv_from(&mut buffer) else {
                    break;
                };
                if from.ip() == *self.host.ip()
                    && let Ok(said) = serde_json::from_slice::<Value>(&buffer[..length])
                    && said["msg"]["cmd"].as_str() == Some("devStatus")
                {
                    return Ok(said["msg"]["data"].clone());
                }
            }
        }
        Err(io::ErrorKind::TimedOut.into())
    }
}

impl Link for Alone {
    fn read(&mut self) -> Result<Home, Problem> {
        let status = self.status().map_err(|_| Problem::Silent)?;
        Ok(Home {
            lamps: vec![lamp(&self.name, &status, self.told.as_ref())],
            scenes: Vec::new(),
        })
    }

    fn set(&mut self, _: &str, light: &LampLight) -> Result<(), Problem> {
        self.told = Some(light.clone());
        self.brightness = None;
        if !light.on {
            return self.order("turn", &json!({ "value": 0 }));
        }
        self.order("turn", &json!({ "value": 1 }))?;
        self.order("brightness", &json!({ "value": light.brightness }))?;
        match &light.glow {
            Glow::White { kelvin } => self.colour(white(*kelvin), (*kelvin).clamp(KELVINS.0, KELVINS.1)),
            Glow::Colour(colour) => self.colour(*colour, 0),
            Glow::Moves { .. } | Glow::Painted { .. } | Glow::Own(_) => Ok(()),
        }
    }

    fn step(&self, _: usize) -> Duration {
        EACH
    }

    fn checked(&self) -> bool {
        true
    }

    fn show(&mut self, _: &str, colours: &[Colour], brightness: f32, _: Duration) -> Result<(), Problem> {
        let brightness = (brightness.round() as u8).clamp(1, 100);
        if self.brightness.replace(brightness) != Some(brightness) {
            self.order("brightness", &json!({ "value": brightness }))?;
        }
        match colours.first() {
            Some(colour) => self.colour(*colour, 0),
            None => Ok(()),
        }
    }
}

fn message(name: &str, data: &Value) -> Vec<u8> {
    json!({ "msg": { "cmd": name, "data": data } }).to_string().into_bytes()
}

fn lamp(name: &str, status: &Value, told: Option<&LampLight>) -> Lamp {
    let channel = |of: &str| {
        status["color"][of]
            .as_u64()
            .and_then(|value| u8::try_from(value).ok())
            .unwrap_or(0)
    };
    let kelvin = status["colorTemInKelvin"].as_u64().unwrap_or(0);
    let glow = if kelvin > 0 {
        Glow::White {
            kelvin: u16::try_from(kelvin).unwrap_or(KELVINS.1).clamp(KELVINS.0, KELVINS.1),
        }
    } else {
        Glow::Colour(full(Colour([channel("r"), channel("g"), channel("b")])).0)
    };
    // Some never say their white: they give its colour instead.
    let glow = match told.map(|told| &told.glow) {
        Some(Glow::White { kelvin }) if glow == Glow::Colour(full(white(*kelvin)).0) => Glow::White { kelvin: *kelvin },
        _ => glow,
    };
    Lamp {
        id: LAMP.to_owned(),
        name: name.to_owned(),
        room: None,
        shape: Shape::Strip,
        light: LampLight {
            on: status["onOff"].as_u64() == Some(1),
            brightness: status["brightness"]
                .as_u64()
                .map_or(100, |value| value.clamp(1, 100) as u8),
            glow,
        },
        reachable: true,
        colours: true,
        kelvins: Some(KELVINS),
        points: 1,
        effects: Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_says_who_and_how_it_is() {
        let from = Ipv4Addr::new(192, 168, 1, 23);
        let said = br#"{"msg":{"cmd":"scan","data":{"ip":"192.168.1.23","device":"1F:80:C5:32","sku":"H619A"}}}"#;
        let found = announced(said, from).unwrap();
        assert_eq!(
            (found.id.as_str(), found.name.as_str()),
            ("govee-1f80c532", "Govee H619A")
        );
        assert_eq!(found.host, "192.168.1.23:4003");
        assert!(announced(b"{}", from).is_none() && announced(b"hello", from).is_none());

        let status =
            json!({ "onOff": 1, "brightness": 40, "color": { "r": 0, "g": 128, "b": 0 }, "colorTemInKelvin": 0 });
        let now = lamp("Govee", &status, None).light;
        assert_eq!(
            (now.on, now.brightness, now.glow),
            (true, 40, Glow::Colour(Colour([0, 255, 0])))
        );
        let status = json!({ "onOff": 0, "brightness": 0, "colorTemInKelvin": 7200 });
        let now = lamp("Govee", &status, None).light;
        assert_eq!(
            (now.on, now.brightness, now.glow),
            (false, 1, Glow::White { kelvin: 7200 })
        );
    }

    #[test]
    fn an_order_is_written_as_its_app_does() {
        let written = String::from_utf8(message("turn", &json!({ "value": 1 }))).unwrap();
        assert_eq!(written, r#"{"msg":{"cmd":"turn","data":{"value":1}}}"#);
    }
}
