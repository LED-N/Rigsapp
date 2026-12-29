//! Optional local OpenRGB SDK client. This is a separate, explicit action,
//! never a network probe at startup. Only devices already in Direct mode may
//! receive colors. No SetCustomMode, SaveMode, profile, rescan or driver calls.
//! Protocol reference: OpenRGB/Documentation/OpenRGBSDK.md (versions 1–3).
use super::Paint;
use rigsapp_core::trusted::digest;
use std::collections::BTreeMap;
use std::io::{self, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::time::{Duration, Instant};

const PORT: u16 = 6742;
const VERSION: u32 = 3;
const MAX_DEVICES: u32 = 64;
const MAX_LEDS: usize = 16384;
const MAX_PACKET: usize = 1024 * 1024;
const MAX_TOTAL: usize = 8 * MAX_PACKET;
const TIMEOUT: Duration = Duration::from_secs(3);
const COUNT: u32 = 0;
const DESCRIPTION: u32 = 1;
const NEGOTIATE: u32 = 40;
const CLIENT_NAME: u32 = 50;
const UPDATE_LEDS: u32 = 1050;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Light {
    pub key: String,
    pub name: String,
    pub leds: usize,
    pub direct: bool,
    pub undo: bool,
}

#[derive(Clone, Debug)]
struct Device {
    id: u32,
    light: Light,
    colors: Vec<u8>,
}

fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "invalid or changed OpenRGB device list")
}

fn number(data: &[u8]) -> io::Result<u32> {
    Ok(u32::from_le_bytes(data.try_into().map_err(|_| invalid())?))
}

struct Fields<'a>(&'a [u8]);

impl<'a> Fields<'a> {
    fn take(&mut self, n: usize) -> io::Result<&'a [u8]> {
        let (part, rest) = self.0.split_at_checked(n).ok_or_else(invalid)?;
        self.0 = rest;
        Ok(part)
    }
    fn value(&mut self) -> io::Result<u32> {
        number(self.take(4)?)
    }
    fn length(&mut self) -> io::Result<usize> {
        let b = self.take(2)?;
        Ok(u16::from_le_bytes([b[0], b[1]]) as usize)
    }
    fn string(&mut self) -> io::Result<&'a [u8]> {
        let n = self.length()?;
        let s = self.take(n)?.strip_suffix(&[0]).ok_or_else(invalid)?;
        if s.contains(&0) {
            return Err(invalid());
        }
        Ok(s)
    }
}

fn display_name(name: &[u8]) -> String {
    let clean: String = String::from_utf8_lossy(name)
        .chars()
        .filter(|c| !c.is_control() && !matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'))
        .take(64)
        .collect();
    if clean.trim().is_empty() || clean.contains(['/', '\\']) {
        "RGB".into()
    } else {
        clean.trim().into()
    }
}

fn decode(id: u32, version: u32, data: &[u8]) -> io::Result<Device> {
    let mut fields = Fields(data);
    if fields.value()? as usize != data.len() || !(1..=VERSION).contains(&version) {
        return Err(invalid());
    }
    let identity = fields.0;
    fields.value()?; // type
    let name = display_name(fields.string()?);
    for _ in 0..3 {
        fields.string()?; // vendor, description and firmware
    }
    let serial = fields.string()?;
    let location = fields.string()?;
    let identity = &identity[..identity.len() - fields.0.len()];
    let modes = fields.length()?;
    let current = fields.value()? as usize;
    let mut direct = false;
    for i in 0..modes {
        let title = fields.string()?;
        fields.value()?; // mode value
        let flags = fields.value()?;
        // speed min/max, [brightness min/max], colors min/max, speed, [brightness], direction
        fields.take(if version >= 3 { 9 * 4 } else { 6 * 4 })?;
        let per_led = fields.value()? == 1;
        if i == current && title.eq_ignore_ascii_case(b"Direct") && flags & (1 << 5) != 0 && per_led {
            direct = true;
        }
        let colors = fields.length()?;
        fields.take(4 * colors)?;
    }
    let shape = fields.0;
    for _ in 0..fields.length()? {
        fields.string()?;
        fields.take(16)?; // type and LED limits/count
        let len = fields.length()?;
        fields.take(len)?; // opaque matrix (length in bytes)
    }
    let leds = fields.length()?;
    if leds > MAX_LEDS {
        return Err(invalid());
    }
    for _ in 0..leds {
        fields.string()?;
        fields.value()?;
    }
    let shape = &shape[..shape.len() - fields.0.len()];
    let count = fields.length()?;
    let colors = fields.take(4 * count)?.to_vec();
    if !fields.0.is_empty() {
        return Err(invalid());
    }
    // Never use an ordinal as a persistent identity. Serial and location are
    // consumed only inside this digest and neither is returned to the UI.
    let key = digest(&[identity, shape].concat());
    let light = Light {
        key,
        name,
        leds,
        direct: direct && leds != 0 && count == leds && (!serial.is_empty() || !location.is_empty()),
        undo: false,
    };
    Ok(Device { id, light, colors })
}

struct Client {
    socket: TcpStream,
    until: Instant,
    remaining: usize,
    version: u32,
}

impl Client {
    fn connect(port: u16) -> io::Result<Self> {
        let address = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
        let socket = TcpStream::connect_timeout(&address, Duration::from_millis(650))?;
        socket.set_nodelay(true)?;
        let mut session = Self {
            socket,
            until: Instant::now() + TIMEOUT,
            remaining: MAX_TOTAL,
            version: VERSION,
        };
        let answer = session.exchange(0, NEGOTIATE, &VERSION.to_le_bytes())?;
        session.version = number(&answer)?.min(VERSION);
        if session.version == 0 {
            return Err(invalid());
        }
        session.send(0, CLIENT_NAME, b"Rigsapp\0")?;
        Ok(session)
    }

    fn budget(&self) -> io::Result<Duration> {
        self.until
            .checked_duration_since(Instant::now())
            .filter(|v| !v.is_zero())
            .ok_or_else(|| io::Error::from(io::ErrorKind::TimedOut))
    }

    fn send(&mut self, id: u32, code: u32, data: &[u8]) -> io::Result<()> {
        self.socket.set_write_timeout(Some(self.budget()?))?;
        let mut frame = Vec::with_capacity(data.len() + 16);
        frame.extend_from_slice(b"ORGB");
        for n in [id, code, data.len() as u32] {
            frame.extend_from_slice(&n.to_le_bytes());
        }
        frame.extend_from_slice(data);
        self.socket.write_all(&frame)
    }

    fn receive(&mut self, mut buf: &mut [u8]) -> io::Result<()> {
        while !buf.is_empty() {
            self.socket.set_read_timeout(Some(self.budget()?))?;
            let n = self.socket.read(buf)?;
            if n == 0 {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
            buf = &mut buf[n..];
        }
        Ok(())
    }

    fn exchange(&mut self, id: u32, code: u32, data: &[u8]) -> io::Result<Vec<u8>> {
        self.send(id, code, data)?;
        let mut header = [0; 16];
        self.receive(&mut header)?;
        let n = number(&header[12..])? as usize;
        // A server-side rescan (ID 100), unrelated packet or protocol mismatch
        // invalidates all indexes. Never skip it and proceed with an old index.
        if &header[..4] != b"ORGB"
            || number(&header[4..8])? != id
            || number(&header[8..12])? != code
            || n > MAX_PACKET
            || n > self.remaining
        {
            return Err(invalid());
        }
        self.remaining -= n;
        let mut reply = vec![0; n];
        self.receive(&mut reply)?;
        Ok(reply)
    }

    fn read(&mut self, id: u32) -> io::Result<Device> {
        let data = self.exchange(id, DESCRIPTION, &self.version.to_le_bytes())?;
        decode(id, self.version, &data)
    }

    fn list(&mut self) -> io::Result<Vec<Device>> {
        let count = number(&self.exchange(0, COUNT, &[])?)?;
        if count > MAX_DEVICES {
            return Err(invalid());
        }
        let mut devices = (0..count).map(|id| self.read(id)).collect::<io::Result<Vec<_>>>()?;
        let mut keys = BTreeMap::<String, usize>::new();
        for d in &devices {
            *keys.entry(d.light.key.clone()).or_default() += 1;
        }
        for d in &mut devices {
            if keys[&d.light.key] != 1 {
                d.light.direct = false;
            }
        }
        Ok(devices)
    }

    fn apply(&mut self, expected: &Device, colors: &[u8]) -> io::Result<()> {
        let current = self.read(expected.id)?;
        if !current.light.direct
            || current.light.key != expected.light.key
            || current.colors != expected.colors
            || current.colors.len() != colors.len()
        {
            return Err(invalid());
        }
        let mut payload = Vec::with_capacity(6 + colors.len());
        payload.extend_from_slice(&(6 + colors.len() as u32).to_le_bytes());
        payload.extend_from_slice(&((colors.len() / 4) as u16).to_le_bytes());
        payload.extend_from_slice(colors);
        self.send(current.id, UPDATE_LEDS, &payload)?;
        // SDK v1–3 has no acknowledgement. Verify the server's color buffer.
        let after = self.read(current.id)?;
        if !after.light.direct || after.light.key != current.light.key || after.colors != colors {
            return Err(invalid());
        }
        Ok(())
    }
}

fn gradient(paint: Paint, count: usize) -> Vec<u8> {
    let mut colors = Vec::with_capacity(4 * count);
    for i in 0..count {
        let rgb = paint.at(i as u32, count as u32);
        colors.extend(rgb.map(|v| ((u16::from(v) * u16::from(paint.brightness) + 50) / 100) as u8));
        colors.push(0);
    }
    colors
}

#[derive(Default)]
pub struct Session {
    devices: Vec<Device>,
    originals: BTreeMap<String, Vec<u8>>,
}

impl Session {
    pub fn lights(&self) -> Vec<Light> {
        self.devices.iter().map(|d| d.light.clone()).collect()
    }
    /// Explicit scan or color action. Only the local default SDK port can be reached.
    pub fn scan(&mut self) -> io::Result<()> {
        self.refresh(&mut Client::connect(PORT)?)
    }

    fn refresh(&mut self, client: &mut Client) -> io::Result<()> {
        let mut next = client.list()?;
        self.originals.retain(|key, _| {
            let Some(old) = self.devices.iter().find(|d| &d.light.key == key) else {
                return false;
            };
            let Some(new) = next.iter_mut().find(|d| &d.light.key == key) else {
                return false;
            };
            // Another program changed the colors. Relinquish this undo history.
            new.light.undo = new.light.direct && old.colors == new.colors;
            new.light.undo
        });
        self.devices = next;
        Ok(())
    }

    pub fn change(&mut self, key: &str, paint: Option<Paint>) -> io::Result<()> {
        if paint.is_some_and(|p| p.brightness > 100) {
            return Err(invalid());
        }
        self.edit(&mut Client::connect(PORT)?, key, paint)
    }

    fn edit(&mut self, client: &mut Client, key: &str, paint: Option<Paint>) -> io::Result<()> {
        let old = self
            .devices
            .iter()
            .find(|d| d.light.key == key && d.light.direct)
            .ok_or_else(invalid)?
            .clone();
        self.refresh(client)?;
        let d = self
            .devices
            .iter_mut()
            .find(|d| d.light.key == key && d.light.direct)
            .ok_or_else(invalid)?;
        if old.colors != d.colors {
            return Err(invalid());
        }
        let colors = match paint {
            Some(p) => gradient(p, d.light.leds),
            None => self.originals.get(key).ok_or_else(invalid)?.clone(),
        };
        client.apply(d, &colors)?;
        if paint.is_some() {
            self.originals.entry(key.into()).or_insert_with(|| d.colors.clone());
        } else {
            self.originals.remove(key);
        }
        d.light.undo = self.originals.contains_key(key);
        d.colors = colors;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{net::TcpListener, thread};

    fn u16_bytes(n: usize) -> [u8; 2] {
        (n as u16).to_le_bytes()
    }

    fn fixture(colors: &[u8], version: u32) -> Vec<u8> {
        let mut b = vec![0; 8]; // length, motherboard
        for s in [
            "Motherboard",
            "Vendor",
            "Model",
            "1.2",
            "Private serial",
            "Private location",
        ] {
            b.extend(u16_bytes(s.len() + 1));
            b.extend(s.as_bytes());
            b.push(0);
        }
        b.extend(u16_bytes(1));
        b.extend(0_u32.to_le_bytes()); // active mode
        b.extend(b"\x07\0Direct\0");
        for n in [42_u32, 32, 1, 255] {
            b.extend(n.to_le_bytes());
        }
        if version >= 3 {
            b.extend([0; 8]);
        }
        b.extend([0; 12]);
        if version >= 3 {
            b.extend([0; 4]);
        }
        b.extend([0; 4]); // direction
        b.extend(1_u32.to_le_bytes()); // per LED
        b.extend(u16_bytes(0));
        b.extend(u16_bytes(1));
        b.extend(b"\x06\0Board\0");
        for n in [1_u32, 2, 2, 2] {
            b.extend(n.to_le_bytes());
        }
        b.extend([0; 2]); // no matrix
        b.extend(u16_bytes(2));
        for n in [0_u32, 1] {
            b.extend(b"\x04\0LED\0");
            b.extend(n.to_le_bytes());
        }
        b.extend(u16_bytes(colors.len() / 4));
        b.extend(colors);
        let len = (b.len() as u32).to_le_bytes();
        b[..4].copy_from_slice(&len);
        b
    }

    #[test]
    fn bounded_versions_hidden_identifiers_and_only_explicit_direct_mode() {
        for version in 1..=3 {
            let mut data = fixture(&[0; 8], version);
            let d = decode(9, version, &data).unwrap();
            assert!(d.light.direct);
            assert_eq!(d.light.leds, 2);
            assert!(!format!("{:?}", d.light).contains("Private"));
            for n in 4..data.len() {
                let mut packet = data[..n].to_vec();
                packet[..4].copy_from_slice(&(n as u32).to_le_bytes());
                assert!(decode(0, version, &packet).is_err());
            }
            let start = data.windows(6).position(|v| v == b"Direct").unwrap();
            data[start..start + 6].copy_from_slice(b"Static");
            assert!(!decode(0, version, &data).unwrap().light.direct);
            data[start..start + 6].copy_from_slice(b"Direct");
            data[start + 11] = 0;
            assert!(!decode(0, version, &data).unwrap().light.direct);
        }
        assert!(!decode(0, 3, &fixture(&[0; 4], 3)).unwrap().light.direct);
    }

    fn fake_server(steps: Vec<(u32, Vec<u8>, Option<Vec<u8>>)>) -> (Client, thread::JoinHandle<()>) {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let handle = thread::spawn(move || {
            let (mut socket, _) = listener.accept().unwrap();
            socket.set_read_timeout(Some(TIMEOUT)).unwrap();
            let hello = [
                (40, 3_u32.to_le_bytes().to_vec(), Some(5_u32.to_le_bytes().to_vec())),
                (50, b"Rigsapp\0".to_vec(), None),
            ];
            for (code, expected, reply) in hello.into_iter().chain(steps) {
                let mut h = [0; 16];
                socket.read_exact(&mut h).unwrap();
                assert_eq!(&h[..8], b"ORGB\0\0\0\0");
                assert_eq!(number(&h[8..12]).unwrap(), code);
                assert_eq!(number(&h[12..]).unwrap() as usize, expected.len());
                let mut body = vec![0; expected.len()];
                socket.read_exact(&mut body).unwrap();
                assert_eq!(body, expected);
                if let Some(reply) = reply {
                    h[12..].copy_from_slice(&(reply.len() as u32).to_le_bytes());
                    let mut data = h.to_vec();
                    data.extend(reply);
                    socket.write_all(&data).unwrap();
                }
            }
            // No other changes, e.g. no writes to the mode or onboard profile.
            assert_eq!(socket.read(&mut [0]).unwrap(), 0);
        });
        (Client::connect(port).unwrap(), handle)
    }

    #[test]
    fn local_server_uses_exact_temporary_colors_and_restores_originals() {
        let count = (0, vec![], Some(1_u32.to_le_bytes().to_vec()));
        let read = |rgb: &[u8]| (1, 3_u32.to_le_bytes().to_vec(), Some(fixture(rgb, 3)));
        let write = |rgb: &[u8]| {
            let mut packet = vec![14, 0, 0, 0, 2, 0];
            packet.extend(rgb);
            (1050, packet, None)
        };
        let original = &[8, 10, 35, 0, 11, 45, 87, 0];
        let new = &[128, 0, 0, 0, 0, 128, 0, 0];
        let (mut client, server) = fake_server(vec![
            count.clone(),
            read(original),
            count.clone(),
            read(original),
            read(original),
            write(new),
            read(new),
            count.clone(),
            read(new),
            read(new),
            write(original),
            read(original),
            count,
            read(new), // another application changed the device
        ]);
        let mut session = Session::default();
        session.refresh(&mut client).unwrap();
        let key = session.lights()[0].key.clone();
        let paint = Some(Paint {
            from: [255, 0, 0],
            to: [0, 255, 0],
            brightness: 50,
        });
        session.edit(&mut client, &key, paint).unwrap();
        assert!(session.lights()[0].undo);
        session.edit(&mut client, &key, None).unwrap();
        assert!(!session.lights()[0].undo);
        assert!(session.edit(&mut client, &key, paint).is_err());
        drop(client);
        server.join().unwrap();
    }
}
