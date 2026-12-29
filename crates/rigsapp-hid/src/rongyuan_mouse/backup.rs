//! A backup of what the mouse keeps, as a file: its blocks, byte for byte.

use std::fmt::Write as _;

use serde::Deserialize;

use super::config::{Action, Config, SLOTS};
use super::{Block, Dialect, Model, REPORT_LEN};
use crate::backup_file::{BackupIdentity, parse_hex, write_hex_block};

const FORMAT: u32 = 1;

/// One profile's DPI stages and buttons.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Kept {
    number: u8,
    dpi: Block,
    actions: [Action; SLOTS],
}

/// See the module.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Backup {
    model: Model,
    /// The profile in use, whose other settings `options` are.
    profile: u8,
    options: Block,
    profiles: Vec<Kept>,
    pub(super) macros: Vec<(u8, Vec<u8>)>,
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
    dialect: String,
    /// The number the mouse gives itself; the first backups, of an X3 Pro, do not have it.
    model: Option<u32>,
    profile_in_use: u8,
    options: String,
    #[serde(default)]
    profile: Vec<FileProfile>,
    #[serde(default, rename = "macro")]
    macros: Vec<FileMacro>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FileProfile {
    number: u8,
    dpi: String,
    buttons: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FileMacro {
    place: u8,
    data: String,
}

impl Backup {
    pub(super) fn of(config: &Config) -> Self {
        Self {
            model: config.model(),
            profile: config.profile(),
            options: *config.options(),
            profiles: Vec::new(),
            macros: Vec::new(),
        }
    }

    pub(super) fn add_profile(&mut self, number: u8, dpi: Block, actions: [Action; SLOTS]) {
        self.profiles.push(Kept { number, dpi, actions });
    }

    pub fn dialect(&self) -> Dialect {
        self.model.dialect
    }

    pub fn model(&self) -> Model {
        self.model
    }

    /// The profile that was in use (from 0).
    pub fn profile(&self) -> u8 {
        self.profile
    }

    /// The macros its buttons played: their places and bytes.
    pub fn macros(&self) -> &[(u8, Vec<u8>)] {
        &self.macros
    }

    /// The profile that was in use, whole.
    pub fn config(&self) -> Result<Config, String> {
        let kept = self
            .profiles
            .iter()
            .find(|kept| kept.number == self.profile)
            .ok_or("the profile in use is missing from this backup")?;
        Config::new(self.model, self.profile, self.options, kept.dpi, kept.actions)
    }

    pub fn to_text(&self, identity: &BackupIdentity) -> String {
        let mut text = String::from("# Backup of a mouse's memory by Rigsapp (`rigsapp-cli memory restore`).\n");
        // Writing to a `String` cannot fail.
        let _ = writeln!(text, "format = {FORMAT}");
        identity.write_toml(&mut text);
        let dialect = match self.model.dialect {
            Dialect::Block => "block",
            Dialect::Single => "single",
        };
        let _ = writeln!(
            text,
            "dialect = \"{dialect}\"\nmodel = {}\nprofile_in_use = {}",
            self.model.id, self.profile
        );
        write_hex_block(&mut text, "options", &self.options);
        for kept in &self.profiles {
            let _ = writeln!(text, "\n[[profile]]\nnumber = {}", kept.number);
            write_hex_block(&mut text, "dpi", &kept.dpi);
            let buttons: Vec<u8> = kept.actions.iter().flat_map(|action| action.0).collect();
            write_hex_block(&mut text, "buttons", &buttons);
        }
        for (place, data) in &self.macros {
            let _ = writeln!(text, "\n[[macro]]\nplace = {place}");
            write_hex_block(&mut text, "data", data);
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
        let dialect = match file.dialect.as_str() {
            "block" => Dialect::Block,
            "single" => Dialect::Single,
            other => return Err(format!("unknown dialect \"{other}\"")),
        };
        let id = file.model.unwrap_or(match dialect {
            Dialect::Block => 1660,
            Dialect::Single => 3015,
        });
        let model = Model::of(id).filter(|model| model.dialect == dialect);
        let model = model.ok_or_else(|| format!("mouse model {id} is not known"))?;
        let mut profiles = Vec::new();
        for profile in file.profile {
            let buttons = block(&profile.buttons)?;
            let mut actions = [Action::default(); SLOTS];
            for (action, bytes) in actions.iter_mut().zip(buttons.chunks_exact(4)) {
                action.0.copy_from_slice(bytes);
            }
            profiles.push(Kept {
                number: profile.number,
                dpi: block(&profile.dpi)?,
                actions,
            });
        }
        let macros = file
            .macros
            .into_iter()
            .map(|one| Ok((one.place, parse_hex(&one.data)?)))
            .collect::<Result<_, String>>()?;
        let backup = Self {
            model,
            profile: file.profile_in_use,
            options: block(&file.options)?,
            profiles,
            macros,
        };
        backup.config()?;
        Ok((identity, backup))
    }
}

fn block(text: &str) -> Result<Block, String> {
    let bytes = parse_hex(text)?;
    Block::try_from(bytes).map_err(|bytes| format!("{} bytes instead of {REPORT_LEN}", bytes.len()))
}
