//! The secret link over UDP that a Hue Bridge asks for its fastest lights: DTLS 1.2 (RFC 6347) with
//! a key both sides already have (RFC 4279), and the only cipher the Bridge takes
//! (`TLS_PSK_WITH_AES_128_GCM_SHA256`, RFC 5487). Neither Windows nor `native-tls` offers it.
//!
//! Only what such a client needs: no certificate, no other cipher, no split message.

use std::io;
use std::net::{Ipv4Addr, SocketAddrV4, UdpSocket};
use std::time::{Duration, Instant};

use aes_gcm::aead::{Aead, Payload};
use aes_gcm::{Aes128Gcm, KeyInit};
use sha2::{Digest, Sha256};

const VERSION: [u8; 2] = [0xFE, 0xFD];
const PSK_AES_128_GCM_SHA256: [u8; 2] = [0x00, 0xA8];
/// Says that an older weakness of TLS is understood; some refuse those who don't.
const SAFE_RENEGOTIATION: [u8; 2] = [0x00, 0xFF];

const CHANGE_CIPHER: u8 = 20;
const ALERT: u8 = 21;
const HANDSHAKE: u8 = 22;
const DATA: u8 = 23;

const CLIENT_HELLO: u8 = 1;
const SERVER_HELLO: u8 = 2;
const HELLO_VERIFY: u8 = 3;
const SERVER_KEY_EXCHANGE: u8 = 12;
const SERVER_HELLO_DONE: u8 = 14;
const CLIENT_KEY_EXCHANGE: u8 = 16;
const FINISHED: u8 = 20;

/// What was sent is sent again after this, twice as long each time.
const AGAIN: Duration = Duration::from_millis(400);
const TRIES: u32 = 3;
const LARGEST: usize = 2048;

pub struct Client {
    socket: UdpSocket,
    sends: Side,
    reads: Side,
}

impl Client {
    pub fn connect(address: SocketAddrV4, identity: &str, key: &[u8]) -> io::Result<Self> {
        let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0))?;
        socket.connect(address)?;
        let mut client = Self {
            socket,
            sends: Side::default(),
            reads: Side::default(),
        };
        client.shake_hands(identity, key)?;
        client.socket.set_nonblocking(true)?;
        Ok(client)
    }

    pub fn send(&mut self, data: &[u8]) -> io::Result<()> {
        let record = self.sends.seal(DATA, data)?;
        match self.socket.send(&record) {
            // The next one takes its place.
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => Ok(()),
            sent => sent.map(|_| ()),
        }
    }

    /// Whether the other end has said that it stops, or is no longer there.
    pub fn is_over(&mut self) -> bool {
        let mut packet = [0; LARGEST];
        loop {
            match self.socket.recv(&mut packet) {
                Ok(length) => {
                    if self
                        .reads
                        .open_all(&packet[..length])
                        .iter()
                        .any(|(kind, _)| *kind == ALERT)
                    {
                        return true;
                    }
                }
                Err(error) => return error.kind() != io::ErrorKind::WouldBlock,
            }
        }
    }

    fn shake_hands(&mut self, identity: &str, key: &[u8]) -> io::Result<()> {
        let mut random = [0; 32];
        getrandom::fill(&mut random).map_err(io::Error::other)?;
        let mut talk = Talk::default();

        let mut hello = message(CLIENT_HELLO, 0, &client_hello(&random, &[]));
        let mut heard = self.exchange(&[(HANDSHAKE, hello.clone())], &mut talk, |said| {
            matches!(
                said,
                [(HELLO_VERIFY | SERVER_HELLO_DONE, _), ..] | [.., (SERVER_HELLO_DONE, _)]
            )
        })?;
        let mut number = 1;
        if let Some((HELLO_VERIFY, body)) = heard.first() {
            let cookie = body.get(2..).and_then(short_bytes).ok_or_else(nonsense)?;
            hello = message(CLIENT_HELLO, 1, &client_hello(&random, cookie));
            talk = Talk::default();
            number = 2;
            heard = self.exchange(&[(HANDSHAKE, hello.clone())], &mut talk, |said| {
                matches!(said, [.., (SERVER_HELLO_DONE, _)])
            })?;
        }
        let mut transcript = hello;
        transcript.append(&mut talk.whole);
        let theirs = match &heard[..] {
            [(SERVER_HELLO, hello), (SERVER_KEY_EXCHANGE, _), (SERVER_HELLO_DONE, _)]
            | [(SERVER_HELLO, hello), (SERVER_HELLO_DONE, _)] => server_random(hello)?,
            _ => return Err(nonsense()),
        };

        let master = master_secret(key, &random, &theirs);
        let (client_side, server_side) = sides(&master, &random, &theirs)?;
        let name = identity.as_bytes();
        let mut exchange = u16::try_from(name.len())
            .map_err(io::Error::other)?
            .to_be_bytes()
            .to_vec();
        exchange.extend(name);
        let exchange = message(CLIENT_KEY_EXCHANGE, number, &exchange);
        transcript.extend(&exchange);
        let finished = prf(&master, b"client finished", &[&Sha256::digest(&transcript)], 12);
        let finished = message(FINISHED, number + 1, &finished);
        transcript.extend(&finished);
        let expected = prf(&master, b"server finished", &[&Sha256::digest(&transcript)], 12);

        talk.next = (client_side, server_side).into();
        let flight = [(HANDSHAKE, exchange), (CHANGE_CIPHER, vec![1]), (HANDSHAKE, finished)];
        let heard = self.exchange(&flight, &mut talk, |said| matches!(said, [(FINISHED, _), ..]))?;
        if heard.first().is_some_and(|(_, said)| *said == expected) {
            Ok(())
        } else {
            Err(nonsense())
        }
    }

    /// Sends these, again as long as needed, until the messages heard are `enough`.
    fn exchange(
        &mut self,
        flight: &[(u8, Vec<u8>)],
        talk: &mut Talk,
        enough: impl Fn(&[(u8, Vec<u8>)]) -> bool,
    ) -> io::Result<Vec<(u8, Vec<u8>)>> {
        let mut heard = Vec::new();
        let mut packet = [0; LARGEST];
        let mut secret = talk.next.take();
        // What was sent before the change of cipher is sent again as it was, but for its number.
        let mut plain = std::mem::take(&mut self.sends);
        for attempt in 0..TRIES {
            let mut datagram = Vec::new();
            let mut changed = false;
            for (kind, body) in flight {
                match &mut secret {
                    Some((sends, _)) if changed => datagram.extend(sends.seal(*kind, body)?),
                    _ => datagram.extend(plain.seal(*kind, body)?),
                }
                changed |= *kind == CHANGE_CIPHER;
            }
            self.socket.send(&datagram)?;
            let until = Instant::now() + AGAIN * (1 << attempt);
            loop {
                let left = until.saturating_duration_since(Instant::now());
                if left.is_zero() {
                    break;
                }
                self.socket.set_read_timeout(Some(left))?;
                let length = match self.socket.recv(&mut packet) {
                    Ok(length) => length,
                    Err(error) if matches!(error.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut) => break,
                    Err(error) => return Err(error),
                };
                // The secret records follow those that are not, often in the same packet.
                let mut records = self.reads.open_all(&packet[..length]);
                if let Some((_, reads)) = &mut secret {
                    records.extend(reads.open_all(&packet[..length]));
                }
                for (kind, body) in records {
                    match kind {
                        ALERT if body.first() == Some(&2) => {
                            return Err(io::Error::other(format!(
                                "it refused (alert {})",
                                body.get(1).unwrap_or(&0)
                            )));
                        }
                        HANDSHAKE => talk.take(&body, &mut heard)?,
                        _ => {}
                    }
                }
                if enough(&heard) {
                    match secret {
                        Some((sends, reads)) => (self.sends, self.reads) = (sends, reads),
                        None => self.sends = plain,
                    }
                    return Ok(heard);
                }
            }
        }
        Err(io::ErrorKind::TimedOut.into())
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        // "Close": a warning, not an error.
        if let Ok(record) = self.sends.seal(ALERT, &[1, 0]) {
            let _ = self.socket.send(&record);
        }
    }
}

/// The messages of the other end, in their order.
#[derive(Default)]
struct Talk {
    expected: Option<u16>,
    /// All of them as they came: both ends prove that they saw the same.
    whole: Vec<u8>,
    /// The keys of what follows the change of cipher.
    next: Option<(Side, Side)>,
}

impl Talk {
    fn take(&mut self, mut bytes: &[u8], heard: &mut Vec<(u8, Vec<u8>)>) -> io::Result<()> {
        while !bytes.is_empty() {
            let head = bytes.first_chunk::<12>().ok_or_else(nonsense)?;
            let length = usize::from(u16::from_be_bytes([head[2], head[3]]));
            // Split in pieces: none of these messages is that long.
            if head[1] != 0 || head[6..9] != [0; 3] || head[9..12] != head[1..4] {
                return Err(nonsense());
            }
            let whole = bytes.get(..12 + length).ok_or_else(nonsense)?;
            bytes = &bytes[12 + length..];
            let number = u16::from_be_bytes([head[4], head[5]]);
            // One heard already, or one that came before its turn: it will be sent again.
            if self.expected.unwrap_or(number) != number {
                continue;
            }
            // A conversation starts by one of these two.
            if self.expected.is_none() && !matches!(head[0], HELLO_VERIFY | SERVER_HELLO | CLIENT_HELLO) {
                continue;
            }
            self.expected = Some(number.wrapping_add(1));
            self.whole.extend(whole);
            heard.push((head[0], whole[12..].to_vec()));
        }
        Ok(())
    }
}

/// One direction of the link.
#[derive(Default)]
struct Side {
    secret: Option<(Aes128Gcm, [u8; 4])>,
    number: u64,
}

impl Side {
    fn new(key: &[u8], start: &[u8]) -> io::Result<Self> {
        let cipher = Aes128Gcm::new_from_slice(key).map_err(io::Error::other)?;
        let start = start.try_into().map_err(io::Error::other)?;
        Ok(Self {
            secret: Some((cipher, start)),
            number: 0,
        })
    }

    fn epoch(&self) -> u16 {
        u16::from(self.secret.is_some())
    }

    fn seal(&mut self, kind: u8, body: &[u8]) -> io::Result<Vec<u8>> {
        let number = (u64::from(self.epoch()) << 48 | self.number).to_be_bytes();
        self.number += 1;
        let body = match &self.secret {
            None => body.to_vec(),
            Some((cipher, start)) => {
                let payload = Payload {
                    msg: body,
                    aad: &also(number, kind, body.len()),
                };
                let sealed = cipher.encrypt(&nonce(*start, number).into(), payload);
                let sealed = sealed.map_err(|_| io::Error::other("not encrypted"))?;
                [&number[..], &sealed].concat()
            }
        };
        let length = u16::try_from(body.len()).map_err(io::Error::other)?.to_be_bytes();
        Ok([&[kind][..], &VERSION, &number, &length, &body].concat())
    }

    /// The records of a packet that are of this side; the others are passed over.
    fn open_all(&self, mut packet: &[u8]) -> Vec<(u8, Vec<u8>)> {
        let mut opened = Vec::new();
        while let Some(head) = packet.first_chunk::<13>() {
            let length = usize::from(u16::from_be_bytes([head[11], head[12]]));
            let Some(body) = packet.get(13..13 + length) else {
                break;
            };
            packet = &packet[13 + length..];
            if u16::from_be_bytes([head[3], head[4]]) != self.epoch() {
                continue;
            }
            match &self.secret {
                None => opened.push((head[0], body.to_vec())),
                Some((cipher, start)) => {
                    let Some((number, sealed)) = body.split_first_chunk::<8>() else {
                        continue;
                    };
                    let mut counted = [0; 8];
                    counted.copy_from_slice(&head[3..11]);
                    let payload = Payload {
                        msg: sealed,
                        aad: &also(counted, head[0], sealed.len().saturating_sub(16)),
                    };
                    if let Ok(body) = cipher.decrypt(&nonce(*start, *number).into(), payload) {
                        opened.push((head[0], body));
                    }
                }
            }
        }
        opened
    }
}

fn nonce(start: [u8; 4], number: [u8; 8]) -> [u8; 12] {
    let mut nonce = [0; 12];
    nonce[..4].copy_from_slice(&start);
    nonce[4..].copy_from_slice(&number);
    nonce
}

/// What is not secret of a record, but cannot be changed either.
fn also(number: [u8; 8], kind: u8, length: usize) -> Vec<u8> {
    let length = u16::try_from(length).unwrap_or(u16::MAX).to_be_bytes();
    [&number[..], &[kind], &VERSION, &length].concat()
}

fn message(kind: u8, number: u16, body: &[u8]) -> Vec<u8> {
    let length = u32::try_from(body.len()).unwrap_or(u32::MAX).to_be_bytes();
    let length = &length[1..];
    [&[kind][..], length, &number.to_be_bytes(), &[0; 3], length, body].concat()
}

fn client_hello(random: &[u8; 32], cookie: &[u8]) -> Vec<u8> {
    let cookie_length = u8::try_from(cookie.len()).unwrap_or(u8::MAX);
    let mut hello = [&VERSION[..], random, &[0, cookie_length], cookie].concat();
    hello.extend([0, 4]);
    hello.extend(PSK_AES_128_GCM_SHA256);
    hello.extend(SAFE_RENEGOTIATION);
    // No compression.
    hello.extend([1, 0]);
    hello
}

/// Their random part, once they have taken our cipher.
fn server_random(hello: &[u8]) -> io::Result<[u8; 32]> {
    let random = hello.get(2..34).ok_or_else(nonsense)?;
    let session = usize::from(*hello.get(34).ok_or_else(nonsense)?);
    if hello.get(35 + session..38 + session) != Some(&[PSK_AES_128_GCM_SHA256[0], PSK_AES_128_GCM_SHA256[1], 0]) {
        return Err(nonsense());
    }
    random.try_into().map_err(io::Error::other)
}

fn short_bytes(bytes: &[u8]) -> Option<&[u8]> {
    let (length, bytes) = bytes.split_first()?;
    bytes.get(..usize::from(*length))
}

fn nonsense() -> io::Error {
    io::ErrorKind::InvalidData.into()
}

fn master_secret(key: &[u8], client: &[u8; 32], server: &[u8; 32]) -> Vec<u8> {
    let length = u16::try_from(key.len()).unwrap_or(u16::MAX).to_be_bytes();
    let before = [&length[..], &vec![0; key.len()], &length, key].concat();
    prf(&before, b"master secret", &[client, server], 48)
}

/// The keys of what the client sends, then of what the server does.
fn sides(master: &[u8], client: &[u8; 32], server: &[u8; 32]) -> io::Result<(Side, Side)> {
    let keys = prf(master, b"key expansion", &[server, client], 40);
    Ok((
        Side::new(&keys[..16], &keys[32..36])?,
        Side::new(&keys[16..32], &keys[36..])?,
    ))
}

/// The one function of TLS 1.2 that makes secrets out of a secret (RFC 5246, section 5).
fn prf(secret: &[u8], label: &[u8], seed: &[&[u8]], length: usize) -> Vec<u8> {
    let seed = [label, &seed.concat()].concat();
    let mut made = Vec::new();
    let mut turn = hmac(secret, &[&seed]);
    while made.len() < length {
        made.extend(hmac(secret, &[&turn, &seed]));
        turn = hmac(secret, &[&turn]);
    }
    made.truncate(length);
    made
}

fn hmac(key: &[u8], parts: &[&[u8]]) -> [u8; 32] {
    let mut block = [0; 64];
    if key.len() > block.len() {
        block[..32].copy_from_slice(&Sha256::digest(key));
    } else {
        block[..key.len()].copy_from_slice(key);
    }
    let mut inner = Sha256::new_with_prefix(block.map(|byte| byte ^ 0x36));
    for part in parts {
        inner.update(part);
    }
    let mut outer = Sha256::new_with_prefix(block.map(|byte| byte ^ 0x5C));
    outer.update(inner.finalize());
    outer.finalize().into()
}

#[cfg(test)]
pub(super) mod tests {
    use std::process::{Command, Stdio};
    use std::sync::mpsc::Sender;

    use super::*;

    /// The other end, for the tests: lets one client in, then passes on what it sends until it
    /// says that it stops. `deaf`: how many of its first packets are lost.
    pub fn serve(socket: &UdpSocket, identity: &str, key: &[u8], mut deaf: u32, heard: &Sender<Vec<u8>>) {
        let mut packet = [0; LARGEST];
        let mut plain = Side::default();
        let (mut transcript, mut keys) = (Vec::new(), None::<(Side, Side, Vec<u8>)>);
        let theirs = [7; 32];
        while let Ok((length, from)) = socket.recv_from(&mut packet) {
            if deaf > 0 {
                deaf -= 1;
                continue;
            }
            let packet = &packet[..length];
            for (kind, body) in Side::default().open_all(packet) {
                match (kind, body.first()) {
                    (HANDSHAKE, Some(&CLIENT_HELLO)) if body[12 + 35] == 0 => {
                        let verify = message(HELLO_VERIFY, 0, &[&VERSION[..], &[3, 1, 2, 3]].concat());
                        socket.send_to(&plain.seal(HANDSHAKE, &verify).unwrap(), from).unwrap();
                    }
                    (HANDSHAKE, Some(&CLIENT_HELLO)) => {
                        let hello = [&VERSION[..], &theirs, &[0], &PSK_AES_128_GCM_SHA256, &[0]].concat();
                        let hello = message(SERVER_HELLO, 1, &hello);
                        let done = message(SERVER_HELLO_DONE, 2, &[]);
                        let mut packet = plain.seal(HANDSHAKE, &hello).unwrap();
                        packet.extend(plain.seal(HANDSHAKE, &done).unwrap());
                        socket.send_to(&packet, from).unwrap();
                        let random = body[14..46].try_into().unwrap();
                        let master = master_secret(key, &random, &theirs);
                        let (client, server) = sides(&master, &random, &theirs).unwrap();
                        keys = Some((client, server, master));
                        transcript = [body, hello, done].concat();
                    }
                    (HANDSHAKE, Some(&CLIENT_KEY_EXCHANGE)) => {
                        assert_eq!(&body[14..], identity.as_bytes());
                        transcript.extend(body);
                    }
                    _ => {}
                }
            }
            let Some((client, server, master)) = &mut keys else {
                continue;
            };
            for (kind, body) in client.open_all(packet) {
                match kind {
                    HANDSHAKE => {
                        let proof = prf(master, b"client finished", &[&Sha256::digest(&transcript)], 12);
                        assert_eq!(body[12..], proof);
                        transcript.extend(body);
                        let proof = prf(master, b"server finished", &[&Sha256::digest(&transcript)], 12);
                        let mut packet = plain.seal(CHANGE_CIPHER, &[1]).unwrap();
                        packet.extend(server.seal(HANDSHAKE, &message(FINISHED, 3, &proof)).unwrap());
                        socket.send_to(&packet, from).unwrap();
                    }
                    ALERT => return,
                    _ => heard.send(body).unwrap(),
                }
            }
        }
    }

    #[test]
    fn the_secrets_are_those_of_the_standard() {
        // RFC 4231, test case 2.
        let made = hmac(b"Jefe", &[b"what do ya want ", b"for nothing?"]);
        assert_eq!(made[..4], [0x5B, 0xDC, 0xC1, 0x46]);
        assert_eq!(made[28..], [0x64, 0xEC, 0x38, 0x43]);
        // The usual test vector of the TLS 1.2 PRF with SHA-256.
        let secret = [
            0x9B, 0xBE, 0x43, 0x6B, 0xA9, 0x40, 0xF0, 0x17, 0xB1, 0x76, 0x52, 0x84, 0x9A, 0x71, 0xDB, 0x35,
        ];
        let seed = [
            0xA0, 0xBA, 0x9F, 0x93, 0x6C, 0xDA, 0x31, 0x18, 0x27, 0xA6, 0xF7, 0x96, 0xFF, 0xD5, 0x19, 0x8C,
        ];
        let made = prf(&secret, b"test label", &[&seed], 100);
        assert_eq!(made[..4], [0xE3, 0xF2, 0x29, 0xBA]);
        assert_eq!(made[96..], [0x87, 0x34, 0x7B, 0x66]);
    }

    #[test]
    fn what_is_said_arrives_even_when_a_packet_is_lost() {
        let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let address = SocketAddrV4::new(Ipv4Addr::LOCALHOST, socket.local_addr().unwrap().port());
        let (heard, said) = std::sync::mpsc::channel();
        let bridge = std::thread::spawn(move || serve(&socket, "me", &[5; 16], 1, &heard));
        let mut client = Client::connect(address, "me", &[5; 16]).unwrap();
        client.send(b"one").unwrap();
        client.send(b"two").unwrap();
        assert!(!client.is_over());
        drop(client);
        bridge.join().unwrap();
        assert_eq!(said.iter().collect::<Vec<_>>(), [b"one".to_vec(), b"two".to_vec()]);
    }

    /// Against a program that is not ours: `cargo test -p rigsapp-devices openssl -- --ignored`.
    #[test]
    #[ignore = "needs the openssl program"]
    fn openssl_understands_it_and_refuses_another_key() {
        for (key, accepted) in [([0x5A_u8; 16], true), ([0x11; 16], false)] {
            let port = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0))
                .unwrap()
                .local_addr()
                .unwrap()
                .port();
            let mut server = Command::new("openssl")
                .args([
                    "s_server",
                    "-dtls1_2",
                    "-listen",
                    "-quiet",
                    "-nocert",
                    "-psk_identity",
                    "me",
                    "-psk",
                ])
                .arg("5a".repeat(16))
                .args(["-cipher", "PSK-AES128-GCM-SHA256", "-accept"])
                .arg(format!("127.0.0.1:{port}"))
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .unwrap();
            std::thread::sleep(Duration::from_millis(500));
            let client = Client::connect(SocketAddrV4::new(Ipv4Addr::LOCALHOST, port), "me", &key);
            assert_eq!(client.is_ok(), accepted, "{:?}", client.err());
            if let Ok(mut client) = client {
                client.send(b"a light\n").unwrap();
                std::thread::sleep(Duration::from_millis(300));
                drop(client);
            }
            std::thread::sleep(Duration::from_millis(300));
            server.kill().unwrap();
            let said = server.wait_with_output().unwrap().stdout;
            assert_eq!(String::from_utf8_lossy(&said).contains("a light"), accepted);
        }
    }
}
