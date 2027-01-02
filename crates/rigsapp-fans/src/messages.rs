//! What Rigsapp's service and the helper say to each other: one JSON object per message.

use std::io;
use std::time::Duration;

use rigsapp_ipc::pipe::{Audience, PipeClient};
use serde::{Deserialize, Serialize};

/// Of the helper: the window offers to update an older one. To raise when anything here or in
/// what the helper does changes.
pub const VERSION: u32 = 7;
/// The setup's exit code when the user said no to Windows' prompt.
pub const REFUSED: i32 = 2;
pub const PIPE: &str = r"\\.\pipe\Rigsapp.Fans";

/// Each one is answered with a [`Reply`], and tells the helper that Rigsapp is still there.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "request", rename_all = "kebab-case")]
pub enum Request {
    /// How everything turns.
    Read,
    /// Turns these fans at these speeds (in percent), as long as requests keep coming.
    Set { speeds: Vec<(String, u8)> },
    /// Gives these fans back; all of them when none is named.
    Release { fans: Vec<String> },
    /// Shows this colour on the motherboard's lights, as long as requests keep coming; `None`
    /// gives them back. The answer has no fans: it comes several times each second.
    Light { colour: Option<[u8; 3]> },
    /// What the lights' registers hold. Only reads.
    LookAtLight,
    /// Gives the lights their pins on the chip, until they are given back: a try, for a
    /// motherboard that holds its colour and shows nothing. Only while a colour is shown.
    UseLightPins,
}

/// The lights that the motherboard's chip drives.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct BoardLight {
    /// Rigsapp drives it at this moment.
    pub driven: bool,
    /// Asked for with [`Request::LookAtLight`]: register and value.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub registers: Vec<(u8, u8)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Kind {
    Motherboard,
    Graphics,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Fan {
    /// The same from one start of the PC to the next.
    pub id: String,
    pub kind: Kind,
    /// The graphics card's or the chip's name.
    pub device: String,
    /// From 1, on its device.
    pub number: u8,
    pub rpm: Option<u16>,
    /// In percent.
    pub speed: Option<u8>,
    /// The slowest it may be asked for, in percent.
    pub least: u8,
    /// Whether it can be set at all.
    pub settable: bool,
    /// Rigsapp drives it at this moment.
    pub driven: bool,
    /// It stopped turning at the speed it was asked for, and was given back.
    #[serde(default)]
    pub stalled: bool,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Reply {
    pub version: u32,
    pub processor_c: Option<f32>,
    /// The motherboard's own temperature, and the hottest memory module's.
    #[serde(default)]
    pub board_c: Option<f32>,
    #[serde(default)]
    pub memory_c: Option<f32>,
    /// What the processor draws, in watts.
    #[serde(default)]
    pub processor_w: Option<f32>,
    pub fans: Vec<Fan>,
    /// Too hot: everything runs at full speed until it has cooled.
    #[serde(default)]
    pub too_hot: bool,
    /// Why the motherboard's fans are missing, or why a request failed (in English).
    #[serde(default)]
    pub problem: Option<String>,
    /// `None`: this motherboard has none that Rigsapp knows, or cannot be reached.
    #[serde(default)]
    pub light: Option<BoardLight>,
}

/// The connection to the helper. Dropped, everything is given back.
pub struct Helper(PipeClient);

impl Helper {
    const REPLY: Duration = Duration::from_secs(4);

    /// `NotFound`: the helper is not installed (or not started yet).
    pub fn connect() -> io::Result<Self> {
        PipeClient::connect_to(PIPE, Audience::EveryoneHere, Duration::from_millis(500)).map(Self)
    }

    pub fn ask(&mut self, request: &Request) -> io::Result<Reply> {
        let bytes = serde_json::to_vec(request).map_err(io::Error::other)?;
        self.0.send(&bytes)?;
        let reply = self
            .0
            .receive(Some(Self::REPLY))?
            .ok_or_else(|| io::Error::new(io::ErrorKind::TimedOut, "the fans' helper does not answer"))?;
        serde_json::from_slice(&reply).map_err(io::Error::other)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_are_read_back() {
        for request in [
            Request::Read,
            Request::Set {
                speeds: vec![("board-0-1".to_owned(), 40)],
            },
            Request::Release { fans: Vec::new() },
            Request::Light {
                colour: Some([1, 2, 3]),
            },
            Request::Light { colour: None },
            Request::LookAtLight,
            Request::UseLightPins,
        ] {
            let text = serde_json::to_string(&request).unwrap();
            assert_eq!(serde_json::from_str::<Request>(&text).unwrap(), request, "{text}");
        }
        let reply: Reply = serde_json::from_str(r#"{"version":2,"processor_c":null,"fans":[],"new":1}"#).unwrap();
        assert_eq!((reply.version, reply.too_hot), (2, false));
    }
}
