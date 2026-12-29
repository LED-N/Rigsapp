//! The little HTTP that lamps speak: one request at a time, over a connection that is kept.
//!
//! A Hue Bridge signs its own certificate. The one it shows when the user links it is remembered
//! ([`Trust::Known`]), and nothing is ever said to another one at its address: not even the key.

use std::fmt;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, SocketAddrV4, TcpStream, ToSocketAddrs};
use std::time::Duration;

use native_tls::{TlsConnector, TlsStream};
use serde_json::Value;
use sha2::{Digest, Sha256};

const CONNECTS: Duration = Duration::from_secs(2);
const ANSWERS: Duration = Duration::from_secs(5);
/// A bridge with fifty lamps and a hundred scenes says less than 1 MB.
const LONGEST: usize = 4 * 1024 * 1024;
const LONGEST_LINE: u64 = 8 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Trust {
    /// Not encrypted.
    Plain,
    /// Whoever answers, for what is no secret: see [`Http::certificate`].
    FirstSight,
    /// Only the one with this certificate (SHA-256, in hexadecimal).
    Known(String),
    /// A site of the internet, by its name.
    Site(&'static str),
}

#[derive(Debug)]
pub enum Failure {
    Silent(io::Error),
    /// Another certificate than the one known.
    Stranger,
    /// Not HTTP, or not JSON.
    Nonsense,
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Silent(error) => write!(f, "no answer ({error})"),
            Self::Stranger => f.write_str("another device answers at its address"),
            Self::Nonsense => f.write_str("it answered something else than expected"),
        }
    }
}

impl From<io::Error> for Failure {
    fn from(error: io::Error) -> Self {
        Self::Silent(error)
    }
}

pub struct Answer {
    pub status: u16,
    /// `Null` when it says nothing.
    pub body: Value,
    /// What it says of who is asking, which a Hue Bridge says beside its answer.
    pub application: Option<String>,
}

enum Stream {
    Plain(TcpStream),
    Secret(Box<TlsStream<TcpStream>>),
}

impl Read for Stream {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        match self {
            Self::Plain(stream) => stream.read(buffer),
            Self::Secret(stream) => stream.read(buffer),
        }
    }
}

impl Write for Stream {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        match self {
            Self::Plain(stream) => stream.write(bytes),
            Self::Secret(stream) => stream.write(bytes),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match self {
            Self::Plain(stream) => stream.flush(),
            Self::Secret(stream) => stream.flush(),
        }
    }
}

pub struct Http {
    host: String,
    address: Option<SocketAddrV4>,
    trust: Trust,
    live: Option<BufReader<Stream>>,
    certificate: Option<String>,
}

impl Http {
    pub fn new(address: SocketAddrV4, trust: Trust) -> Self {
        Self {
            host: address.ip().to_string(),
            address: Some(address),
            trust,
            live: None,
            certificate: None,
        }
    }

    pub fn site(name: &'static str) -> Self {
        Self {
            host: name.to_owned(),
            address: None,
            trust: Trust::Site(name),
            live: None,
            certificate: None,
        }
    }

    /// Of the last one that answered.
    pub fn certificate(&self) -> Option<&str> {
        self.certificate.as_deref()
    }

    pub fn request(
        &mut self,
        method: &str,
        path: &str,
        header: Option<(&str, &str)>,
        body: Option<&Value>,
    ) -> Result<Answer, Failure> {
        let body = body.map(Value::to_string).unwrap_or_default();
        let mut head = format!(
            "{method} {path} HTTP/1.1\r\nHost: {}\r\nAccept: application/json\r\nContent-Length: {}\r\n",
            self.host,
            body.len()
        );
        if !body.is_empty() {
            head.push_str("Content-Type: application/json\r\n");
        }
        if let Some((name, value)) = header {
            head.push_str(&format!("{name}: {value}\r\n"));
        }
        head.push_str("\r\n");
        let message = [head.as_bytes(), body.as_bytes()].concat();

        // A connection kept since the last request may have been closed at the other end.
        if let Some(mut stream) = self.live.take()
            && let Ok((answer, keep)) = exchange(&mut stream, &message)
        {
            self.live = keep.then_some(stream);
            return Ok(answer);
        }
        let mut stream = BufReader::new(self.connect()?);
        let (answer, keep) = exchange(&mut stream, &message)?;
        self.live = keep.then_some(stream);
        Ok(answer)
    }

    fn connect(&mut self) -> Result<Stream, Failure> {
        let address = match self.address {
            Some(address) => SocketAddr::V4(address),
            None => (self.host.as_str(), 443)
                .to_socket_addrs()?
                .find(SocketAddr::is_ipv4)
                .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?,
        };
        let stream = TcpStream::connect_timeout(&address, CONNECTS)?;
        stream.set_read_timeout(Some(ANSWERS))?;
        stream.set_write_timeout(Some(ANSWERS))?;
        stream.set_nodelay(true)?;
        let mut tls = TlsConnector::builder();
        match self.trust {
            Trust::Plain => return Ok(Stream::Plain(stream)),
            Trust::Site(_) => {}
            // Its certificate names no address, and nobody else signs it: it is compared below.
            Trust::FirstSight | Trust::Known(_) => {
                tls.danger_accept_invalid_certs(true)
                    .danger_accept_invalid_hostnames(true)
                    .use_sni(false);
            }
        }
        let other = |error: native_tls::Error| Failure::Silent(io::Error::other(error));
        let stream = tls.build().map_err(other)?.connect(&self.host, stream);
        let stream = stream.map_err(|error| Failure::Silent(io::Error::other(error.to_string())))?;
        let certificate = stream.peer_certificate().map_err(other)?.ok_or(Failure::Stranger)?;
        let certificate = certificate.to_der().map_err(other)?;
        let certificate: String = Sha256::digest(certificate)
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        if matches!(&self.trust, Trust::Known(known) if *known != certificate) {
            return Err(Failure::Stranger);
        }
        self.certificate = Some(certificate);
        Ok(Stream::Secret(Box::new(stream)))
    }
}

/// The answer, and whether the connection can be used again.
fn exchange(stream: &mut BufReader<Stream>, message: &[u8]) -> Result<(Answer, bool), Failure> {
    stream.get_mut().write_all(message)?;
    stream.get_mut().flush()?;
    let first = line(stream)?;
    let mut words = first.split_whitespace();
    let version = words.next().filter(|word| word.starts_with("HTTP/1."));
    let version = version.ok_or(Failure::Nonsense)?;
    let status: u16 = words
        .next()
        .and_then(|word| word.parse().ok())
        .ok_or(Failure::Nonsense)?;
    let (mut length, mut chunked, mut keep) = (None, false, version != "HTTP/1.0");
    let mut application = None;
    for headers in 0.. {
        let header = line(stream)?;
        if header.is_empty() {
            break;
        }
        if headers > 100 {
            return Err(Failure::Nonsense);
        }
        let Some((name, value)) = header.split_once(':') else {
            continue;
        };
        let value = value.trim();
        if name.eq_ignore_ascii_case("content-length") {
            length = Some(value.parse::<usize>().map_err(|_| Failure::Nonsense)?);
        } else if name.eq_ignore_ascii_case("transfer-encoding") {
            chunked = value.eq_ignore_ascii_case("chunked");
        } else if name.eq_ignore_ascii_case("connection") {
            keep = !value.eq_ignore_ascii_case("close");
        } else if name.eq_ignore_ascii_case("hue-application-id") {
            application = Some(value.to_owned());
        }
    }
    let mut body = Vec::new();
    if chunked {
        loop {
            let size = line(stream)?;
            let size = size.split(';').next().unwrap_or_default().trim();
            let size = usize::from_str_radix(size, 16).map_err(|_| Failure::Nonsense)?;
            take(stream, size, &mut body)?;
            // The end of the piece, or of the last one.
            line(stream)?;
            if size == 0 {
                break;
            }
        }
    } else if let Some(length) = length {
        take(stream, length, &mut body)?;
    } else if status != 204 {
        keep = false;
        stream.take(LONGEST as u64).read_to_end(&mut body)?;
    }
    let body = if body.iter().all(u8::is_ascii_whitespace) {
        Value::Null
    } else {
        match serde_json::from_slice(&body) {
            Ok(body) => body,
            // A refusal may be a page for a browser.
            Err(_) if status >= 400 => Value::Null,
            Err(_) => return Err(Failure::Nonsense),
        }
    };
    let answer = Answer {
        status,
        body,
        application,
    };
    Ok((answer, keep))
}

fn take(stream: &mut BufReader<Stream>, length: usize, body: &mut Vec<u8>) -> Result<(), Failure> {
    if body.len().saturating_add(length) > LONGEST {
        return Err(Failure::Nonsense);
    }
    let start = body.len();
    body.resize(start + length, 0);
    stream.read_exact(&mut body[start..])?;
    Ok(())
}

fn line(stream: &mut BufReader<Stream>) -> Result<String, Failure> {
    let mut line = Vec::new();
    stream.by_ref().take(LONGEST_LINE).read_until(b'\n', &mut line)?;
    if line.pop() != Some(b'\n') {
        return Err(Failure::Silent(io::ErrorKind::UnexpectedEof.into()));
    }
    if line.last() == Some(&b'\r') {
        line.pop();
    }
    String::from_utf8(line).map_err(|_| Failure::Nonsense)
}
