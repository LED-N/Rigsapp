//! Model metadata, independent of the protocol drivers. A catalog can
//! label a unit. It cannot grant capabilities, supply HID commands, select a driver,
//! enable a virtual controller, replace a built-in adapter or run a program.
use crate::{
    storage,
    trusted::{self, MAX_DOCUMENT, Purpose},
};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeSet, path::PathBuf};

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Catalog {
    pub revision: u32,
    pub models: Vec<Model>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Model {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usb: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub product: Option<String>,
    pub name: String,
    pub kind: String,
}

fn label(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 96
        && s.trim() == s
        && s.chars().all(|c| c.is_alphanumeric() || " ._()-+/#'&".contains(c))
}

fn usb_id(s: &str) -> bool {
    s.len() == 9
        && s.split_once(':').is_some_and(|(a, b)| {
            [a, b].iter().all(|v| {
                v.len() == 4
                    && v.bytes().all(|b| b.is_ascii_digit() || matches!(b, b'A'..=b'F'))
                    && *v != "0000"
                    && *v != "FFFF"
            })
        })
}

impl Catalog {
    pub fn from_source(bytes: &[u8]) -> Result<Self, String> {
        if bytes.len() > MAX_DOCUMENT {
            return Err("catalog too large".into());
        }
        let catalog: Self = serde_json::from_slice(bytes).map_err(|e| e.to_string())?;
        catalog.validate()?;
        Ok(catalog)
    }
    pub fn builtin() -> Self {
        Self::from_source(include_bytes!("../../../devices/universal.json")).expect("validated built-in catalog")
    }
    pub fn validate(&self) -> Result<(), String> {
        if self.revision == 0 || self.models.is_empty() || self.models.len() > 2048 {
            return Err("invalid catalog size or revision".into());
        }
        let mut keys = BTreeSet::new();
        for m in &self.models {
            if !matches!(
                m.kind.as_str(),
                "keyboard" | "mouse" | "headset" | "gamepad" | "receiver" | "lighting" | "cooler" | "hid"
            ) || !label(&m.name)
            {
                return Err("unsupported device label".into());
            }
            let key = match (&m.usb, &m.product) {
                (Some(usb), None) if usb_id(usb) => format!("id:{usb}"),
                (None, Some(name)) if label(name) => format!("product:{}", name.to_ascii_lowercase()),
                _ => return Err("use one canonical VID:PID or an exact product name".into()),
            };
            if !keys.insert(key) {
                return Err("duplicate model identity".into());
            }
        }
        Ok(())
    }
    pub fn lookup(&self, vid: u16, pid: u16, product: &str) -> Option<&Model> {
        let id = format!("{vid:04X}:{pid:04X}");
        self.models.iter().find(|m| m.usb.as_deref() == Some(&id)).or_else(|| {
            self.models.iter().find(|m| {
                m.product
                    .as_deref()
                    .is_some_and(|name| name.eq_ignore_ascii_case(product.trim()))
            })
        })
    }
    pub fn published(bytes: &[u8]) -> Result<Self, String> {
        let catalog: Self = trusted::open(bytes, Purpose::Catalog)?;
        catalog.validate()?;
        Ok(catalog)
    }
}

fn path() -> Result<PathBuf, String> {
    crate::user_folders::var("LOCALAPPDATA")
        .map(PathBuf::from)
        .map(|p| p.join("Rigsapp").join("models").join("catalog.json"))
        .ok_or_else(|| "missing LocalAppData".into())
}

pub fn current() -> Result<Catalog, String> {
    let path = path()?;
    let builtin = Catalog::builtin();
    match trusted::read_bounded(&path, MAX_DOCUMENT) {
        Ok(bytes) => {
            let external = Catalog::published(&bytes)?;
            if external.revision > builtin.revision {
                Ok(external)
            } else {
                Ok(builtin)
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(builtin),
        Err(e) => Err(e.to_string()),
    }
}

pub fn install(bytes: &[u8]) -> Result<u32, String> {
    let catalog = Catalog::published(bytes)?;
    #[cfg(windows)]
    let _guard = crate::single_instance::acquire(r"Local\Rigsapp.Catalog")
        .map_err(|e| e.to_string())?
        .ok_or_else(|| "another catalog installation is in progress".to_owned())?;
    let revision = current().unwrap_or_else(|_| Catalog::builtin()).revision;
    if catalog.revision <= revision {
        return Err("catalog revision must increase".into());
    }
    storage::atomic(&path()?, bytes).map_err(|e| e.to_string())?;
    Ok(catalog.revision)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_identifiers_and_product_fallback() {
        let catalog = Catalog::builtin();
        assert_eq!(catalog.lookup(0x1038, 0x1642, "").unwrap().kind, "keyboard");
        assert_eq!(catalog.lookup(0x046d, 0xc547, "").unwrap().kind, "receiver");
        assert!(catalog.lookup(0, 0, "Mercury v60 Pro").is_some());
        assert!(catalog.lookup(0, 0, "Mercury").is_none());
    }
    #[test]
    fn g6_he_is_a_mouse_for_every_identified_connection() {
        let catalog = Catalog::builtin();
        for pid in [0xd086, 0xd09d, 0xd0a2] {
            assert_eq!(catalog.lookup(0x3434, pid, "").unwrap().kind, "mouse");
        }
        for name in ["G6 HE", "Keychron G6 HE", "Keychron G6 HE 8K"] {
            assert_eq!(catalog.lookup(0x3434, 0, name).unwrap().kind, "mouse");
        }
        assert!(catalog.lookup(0x3434, 0, "Q6 HE").is_none());
    }
    #[test]
    fn catalog_has_no_active_fields_or_ambiguous_names() {
        let mut c = Catalog::builtin();
        c.models.push(c.models[0].clone());
        assert!(c.validate().is_err());
        for case in [
            r#"{"usb":"1234:abcd","name":"Board","kind":"keyboard"}"#,
            r#"{"usb":"1234:ABCD","name":"Board","kind":"keyboard","write":[]}"#,
            r#"{"usb":"1234:ABCD","name":"Board\nbad","kind":"keyboard"}"#,
            r#"{"usb":"1234:ABCD","product":"foo","name":"Board","kind":"keyboard"}"#,
        ] {
            let json = format!(r#"{{"revision":10,"models":[{case}]}}"#);
            assert!(Catalog::from_source(json.as_bytes()).is_err());
        }
        assert!(Catalog::published(include_bytes!("../../../devices/universal.json")).is_err());
    }
}
