//! Public, passive device inventory. A capability describes the adapter's ceiling;
//! live device limits and backup checks still apply to every edit.
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Feature {
    Dpi,
    ReportRate,
    Buttons,
    Lighting,
    Brightness,
    Profiles,
    Battery,
    /// The headset's own settings (sidetone, automatic switch-off…).
    HeadsetSettings,
    AudioInput,
    AudioOutput,
    LampArray,
    VirtualPad,
    KeyboardMouse,
    Triggers,
    Sticks,
    Touchpads,
    Motion,
    Paddles,
    ManualMapping,
    Rumble,
    Temperature,
    FanSpeed,
    PumpSpeed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Access {
    /// Interface advertised by Windows. No control implemented.
    Detected,
    Read,
    Temporary,
    Stored,
    TemporaryAndStored,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Support {
    Detected,
    /// An input adapter can drive a virtual pad with the optional output driver.
    Controller,
    /// An adapter exposes at least one control.
    Configurable,
    /// A known model is missing the required vendor interface.
    Unavailable,
    /// Model-only commands cannot safely address a specific unit.
    Ambiguous,
    Audio,
    /// A supported dongle. Actual readings arrive via the battery tracker.
    Battery,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    /// Opaque local key for display and change detection, never an address for writes.
    pub instance: String,
    pub name: String,
    pub kind: String,
    pub model: Option<String>,
    pub usb_id: Option<String>,
    pub collections: usize,
    pub support: Support,
    /// A successful live query has narrowed the adapter capabilities.
    #[serde(default)]
    pub verified: bool,
    pub capabilities: Vec<(Feature, Access)>,
}

impl Entry {
    pub fn access(&self, feature: Feature) -> Option<Access> {
        self.capabilities
            .iter()
            .find(|(f, _)| *f == feature)
            .map(|(_, access)| *access)
    }

    /// A game controller the controllers page can use, known or mapped by hand. A virtual one
    /// (made by Steam or another mapper) is not: nobody plugged it in.
    pub fn controller(&self) -> bool {
        self.kind == "gamepad" && (self.support == Support::Controller || self.access(Feature::ManualMapping).is_some())
    }

    pub fn configurable(&self) -> bool {
        self.support == Support::Configurable
            && self.model.is_some()
            && self
                .capabilities
                .iter()
                .any(|(_, access)| matches!(access, Access::Temporary | Access::Stored | Access::TemporaryAndStored))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_controller_the_page_can_use_counts() {
        let entry = |kind: &str, support, feature: Option<Feature>| Entry {
            instance: String::new(),
            name: String::new(),
            kind: kind.into(),
            model: None,
            usb_id: None,
            collections: 1,
            support,
            verified: false,
            capabilities: feature.map(|feature| (feature, Access::Detected)).into_iter().collect(),
        };
        assert!(entry("gamepad", Support::Controller, None).controller());
        assert!(entry("gamepad", Support::Detected, Some(Feature::ManualMapping)).controller());
        // A virtual controller: detected, and nothing to do with it.
        assert!(!entry("gamepad", Support::Detected, None).controller());
        // A keyboard that also has a joystick collection.
        assert!(!entry("keyboard", Support::Detected, Some(Feature::ManualMapping)).controller());
        assert!(!entry("mouse", Support::Configurable, Some(Feature::Dpi)).controller());
    }
}
