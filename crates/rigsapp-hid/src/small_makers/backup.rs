//! The backup of one of these mice, or of a keyboard that keeps its settings: everything Rigsapp may change, before it does.

use std::fmt::Write as _;

use serde::Deserialize;

use super::Image;
use crate::backup_file::{BackupIdentity, parse_hex, quoted, write_hex_block};

const FORMAT: u32 = 1;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemoryBackup {
    /// The mouse, with its maker's name.
    pub model: String,
    pub image: Image,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct File {
    format: u32,
    device: String,
    usb_id: String,
    unit_id: Option<String>,
    firmware: Option<String>,
    created: String,
    model: String,
    piece: Vec<Piece>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Piece {
    place: u32,
    bytes: String,
}

impl MemoryBackup {
    pub fn to_text(&self, identity: &BackupIdentity) -> String {
        let mut text = String::from(
            "# Backup of the settings of a mouse or a keyboard by Rigsapp.\n\
                 # To put it back: `rigsapp-cli mice restore <this file>`, or `rigsapp-cli keyboards restore`.\n",
        );
        // Writing to a `String` cannot fail.
        let _ = writeln!(text, "format = {FORMAT}");
        identity.write_toml(&mut text);
        let _ = writeln!(text, "model = {}", quoted(&self.model));
        for (place, bytes) in &self.image.pieces {
            let _ = writeln!(text, "\n[[piece]]\nplace = {place}");
            write_hex_block(&mut text, "bytes", bytes);
        }
        text
    }

    pub fn from_text(text: &str) -> Result<(BackupIdentity, Self), String> {
        let file: File = toml::from_str(text).map_err(|error| error.to_string())?;
        if file.format != FORMAT {
            return Err(format!("backup format {} is not known", file.format));
        }
        let identity =
            BackupIdentity::from_fields(file.device, &file.usb_id, file.unit_id, file.firmware, file.created)?;
        let pieces = file
            .piece
            .into_iter()
            .map(|piece| Ok((piece.place, parse_hex(&piece.bytes)?)))
            .collect::<Result<_, String>>()?;
        Ok((
            identity,
            Self {
                model: file.model,
                image: Image { pieces },
            },
        ))
    }
}
