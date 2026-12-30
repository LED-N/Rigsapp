//! What the user has plugged in, one entry a device whatever told of it (the device base, a
//! battery, Windows): the navigation's entries, and the drawings of the home page. No I/O.

use std::collections::HashMap;

use rigsapp_core::inventory::Support;
use rigsapp_ipc::{Device, LogitechDevice};

use super::{Home, wireless_card};
use crate::logitech_page::{FIRST_PAGE, FORGETFUL_PADS};
use crate::{Gear, PadTile, WirelessCard, drawings};

/// The makers' names in front of a model's: the user knows whose device it is.
const MAKERS: [&str; 86] = [
    "Logitech ",
    "Logi ",
    "Corsair ",
    "SteelSeries ",
    "HyperX ",
    "Razer ",
    "Fnatic ",
    "Lamzu ",
    "Pulsar ",
    "Scyrox ",
    "ATK ",
    "VXE ",
    "VGN ",
    "WLMouse ",
    "Zaopin ",
    "Teevolution ",
    "Fantech ",
    "Angry Miao ",
    "RAWM ",
    "WALLHACK ",
    "G-Wolves ",
    "Endgame Gear ",
    "Dareu ",
    "Attack Shark ",
    "VAXEE ",
    "Ninjutso ",
    "Finalmouse ",
    "Hitscan ",
    "Zaunkoenig ",
    "Pwnage ",
    "Darmoshark ",
    "Microsoft ",
    "MCHOSE ",
    "Keychron ",
    "Wooting ",
    "Incott ",
    "Rapoo ",
    "Glorious ",
    "GameSir ",
    "Flydigi ",
    "8BitDo ",
    "PlayStation ",
    "ASUS ",
    "Elgato ",
    "Mirabox ",
    "Ajazz ",
    "Ulanzi ",
    "Loupedeck ",
    "ROCCAT ",
    "K-snake ",
    "Noir ",
    "Lingbao ",
    "Cooler Master ",
    "MSI ",
    "NZXT ",
    "Ducky ",
    "Cherry ",
    "Alienware ",
    "Lenovo ",
    "Mountain ",
    "AORUS ",
    "Advance ",
    "Dark Project ",
    "Audeze ",
    "Sony ",
    "EPOS ",
    "Akko ",
    "MonsGeek ",
    "Epomaker ",
    "NuPhy ",
    "EDGE ",
    "MADLIONS ",
    "YUNZII ",
    "Hator ",
    "FL Esports ",
    "iKBC ",
    "Gamakay ",
    "MageGee ",
    "Skyloong ",
    "Womier ",
    "Royal Kludge ",
    "Trust ",
    "Redragon ",
    "AULA ",
    "FIFINE ",
    "fifine ",
];

/// "Logitech G502 X LIGHTSPEED": "G502 X LIGHTSPEED".
pub fn model_name(name: &str) -> &str {
    MAKERS
        .iter()
        .find_map(|maker| name.strip_prefix(maker))
        .unwrap_or(name)
        .trim()
}

/// The drawing of this very model (`src/drawings.rs`), empty without one: any other device has
/// the drawing of its kind.
fn drawing(kind: &str, name: &str) -> &'static str {
    drawings::named(kind, name).map_or("", |model| model.id)
}

/// The kinds of devices with a drawing of their own.
const KINDS: [&str; 6] = ["mouse", "keyboard", "headset", "webcam", "microphone", "gamepad"];

/// The page of a kind of device; 0: it has none.
fn page_of(kind: &str) -> i32 {
    match kind {
        "microphone" => 1,
        "mouse" => 2,
        "keyboard" => 3,
        "gamepad" => 6,
        "headset" => 9,
        "webcam" => 10,
        "deck" => crate::decks_page::PAGE,
        _ => 0,
    }
}

fn is_pad(device: &LogitechDevice) -> bool {
    device.kind.as_deref() == Some("gamepad")
}

/// The kinds the pages know, for what a Logitech device says it is.
pub fn kind_of(said: Option<&str>) -> &str {
    match said.unwrap_or_default() {
        "trackball" | "touchpad" => "mouse",
        "numpad" => "keyboard",
        kind => kind,
    }
}

pub fn gear(kind: &str, name: &str, battery: Option<&WirelessCard>) -> Gear {
    let mut gear = Gear {
        page: page_of(kind),
        kind: kind.into(),
        name: model_name(name).into(),
        device: name.into(),
        model: drawing(kind, name).into(),
        percent: -1,
        ..Gear::default()
    };
    if let Some(card) = battery {
        gear.wireless = true;
        gear.asleep = !card.connected;
        gear.percent = card.percent;
        gear.charging = matches!(card.charge.as_str(), "charging" | "charging-slowly" | "full");
        gear.low = !gear.charging
            && if card.percent >= 0 {
                card.percent <= 15
            } else {
                matches!(card.coarse.as_str(), "low" | "critical")
            };
    }
    gear
}

/// What an output of Windows is: one of the devices known, else a headset by its name. Of no
/// kind: speakers, or a screen.
pub fn heard(name: &str, known: impl IntoIterator<Item = Gear>) -> Gear {
    if let Some(same) = known
        .into_iter()
        .find(|device| device.kind == "headset" && device.name.eq_ignore_ascii_case(name))
    {
        return same;
    }
    let headset = gear("headset", name, None);
    let lower = name.to_lowercase();
    let says = ["headset", "headphone", "earphone", "earbud", "casque", "écouteur"];
    if !headset.model.is_empty() || says.iter().any(|word| lower.contains(word)) {
        return headset;
    }
    gear("", name, None)
}

/// Without the lights of a microphone that is already there for its sound: it is one device.
pub fn each_once(mut devices: Vec<Gear>) -> Vec<Gear> {
    let sound = devices.iter().find(|device| device.page == page_of("microphone"));
    if let Some(model) = sound
        .map(|device| device.model.clone())
        .filter(|model| !model.is_empty())
    {
        devices.retain(|device| device.page < FIRST_PAGE || device.model != model);
    }
    devices
}

/// Puts in a controller that names itself. Windows lists it too, often under the name of an
/// Xbox controller: it is one device, and a DualSense Edge comes here twice.
fn add_pad(found: &mut Vec<Gear>, named: &mut Vec<String>, device: &LogitechDevice) {
    if named.contains(&device.name) {
        return;
    }
    let mut pad = logitech(page_of("gamepad"), device);
    // Its battery came by itself.
    let same = |shown: &Gear| {
        shown.kind == "gamepad" && shown.page == 0 && model_name(&shown.device).eq_ignore_ascii_case(&device.name)
    };
    if let Some(at) = found.iter().position(same) {
        pad = Gear {
            page: pad.page,
            asleep: pad.asleep,
            ..found.remove(at)
        };
    }
    // One that Windows names for good, such as a Steam Controller, is another one.
    let vague = |shown: &Gear| shown.model.is_empty() || shown.device.to_lowercase().contains("xbox");
    let listed = |shown: &Gear| {
        shown.kind == "gamepad"
            && shown.page > 0
            && vague(shown)
            && !named.iter().any(|name| *name == model_name(&shown.device))
    };
    match found.iter().position(listed) {
        Some(at) => found[at] = pad,
        None => found.push(pad),
    }
    named.push(device.name.clone());
}

/// A Logitech, Razer, Corsair, SteelSeries, HyperX or small maker's device whose battery is not known.
fn logitech(page: i32, device: &LogitechDevice) -> Gear {
    // Logitech's are known by their name alone, and some are "Logitech G".
    let name = match device.maker.as_str() {
        "Logitech" => device.name.clone(),
        maker => format!("{maker} {}", device.name),
    };
    let mut gear = gear(kind_of(device.kind.as_deref()), &name, None);
    gear.page = page;
    gear.asleep = !device.connected;
    gear
}

/// A deck of keys: its drawing is under no kind (`drawings/README.md`), and a longer name is
/// another model's.
fn deck(name: &str) -> Gear {
    let mut deck = gear("deck", name, None);
    let bare = name.split(" (").next().unwrap_or(name).to_lowercase();
    let known = drawings::named("", name).filter(|model| model.names.iter().any(|known| bare.ends_with(known)));
    deck.model = known.map_or("", |model| model.id).into();
    deck
}

impl Home {
    /// The battery of a device of the base: it names itself without its maker.
    fn battery_card(&self, name: &str) -> Option<WirelessCard> {
        self.state
            .as_ref()?
            .batteries
            .iter()
            .find(|battery| model_name(&battery.name).eq_ignore_ascii_case(model_name(name)))
            .map(wireless_card)
    }

    /// A microphone, by the name Windows gives it.
    fn microphone_gear(&self, windows: &str) -> Gear {
        let named = self.told.named(windows);
        let mut microphone = gear("microphone", &named.name, None);
        microphone.model = named.model.into();
        microphone
    }

    fn device_gear(&self, device: &Device) -> Gear {
        let mut gear = gear(&device.kind, &device.name, self.battery_card(&device.name).as_ref());
        gear.unit = device.id.as_str().into();
        gear.model = drawings::of_device(&device.kind, &device.id, &device.name)
            .map_or("", |model| model.id)
            .into();
        if let Some(details) = self.details.get(&device.id) {
            gear.dpi = details.dpi.and_then(|dpi| i32::try_from(dpi).ok()).unwrap_or(0);
            gear.unread = details.error.is_some();
        }
        gear
    }

    /// Everything plugged in that the user knows as a device.
    /// `webcam`: the first one's name, empty without any.
    pub fn gear(&self, webcam: &str) -> Vec<Gear> {
        let Some(state) = &self.state else {
            return Vec::new();
        };
        let mut found = Vec::new();
        if self.microphone_used() {
            let windows = state.microphone.chosen.as_deref().unwrap_or_default();
            found.push(self.microphone_gear(windows));
        } else {
            // Not set up yet: there all the same, when it is known to be one.
            let inputs = state.inventory.iter().filter(|entry| entry.kind == "input");
            let known = inputs
                .map(|input| self.microphone_gear(&input.name))
                .find(|microphone| !microphone.model.is_empty());
            found.extend(known);
        }
        let known = |name: &str| {
            state
                .devices
                .iter()
                .any(|device| model_name(&device.name).eq_ignore_ascii_case(model_name(name)))
        };
        // Wireless devices Rigsapp only reads the battery of come with their kind.
        let (headsets, others): (Vec<_>, Vec<_>) = state
            .batteries
            .iter()
            .filter(|battery| battery.twin || !known(&battery.name))
            .partition(|battery| battery.kind.as_deref() == Some("headset"));
        for battery in headsets {
            let mut headset = gear("headset", &battery.name, Some(&wireless_card(battery)));
            if self.settable_headset() != Some(battery.name.as_str()) {
                headset.page = 0;
            }
            found.push(headset);
        }
        if !webcam.is_empty() {
            found.push(gear("webcam", webcam, None));
        }
        let controllers = state.inventory.iter().filter(|entry| entry.controller());
        found.extend(controllers.map(|controller| gear("gamepad", &controller.name, None)));
        found.extend(
            state
                .devices
                .iter()
                .filter(|device| device.kind == "keyboard")
                .map(|device| self.device_gear(device)),
        );
        found.extend(
            state
                .devices
                .iter()
                .filter(|device| device.kind != "keyboard")
                .map(|device| self.device_gear(device)),
        );
        for battery in others {
            let kind = kind_of(battery.kind.as_deref());
            let mut other = gear(kind, &battery.name, Some(&wireless_card(battery)));
            other.page = 0;
            found.push(other);
        }
        let mut named = Vec::new();
        for device in self.pads() {
            add_pad(&mut found, &mut named, device);
        }
        for (page, device) in self.logitech_pages() {
            let same = |shown: &&mut Gear| {
                shown.unit.is_empty()
                    && model_name(&shown.device).eq_ignore_ascii_case(model_name(&device.name))
                    && shown.page == 0
            };
            if let Some(shown) = found.iter_mut().find(same) {
                shown.page = page;
            } else {
                found.push(logitech(page, device));
            }
        }
        found.extend(state.decks.iter().map(|known| deck(&known.name)));
        found.extend(self.only_drawn(&found));
        found
    }

    /// The other devices Windows lists whose model has a drawing: known, not set by Rigsapp
    /// (a key deck, a second webcam, a mouse it cannot reach).
    fn only_drawn(&self, found: &[Gear]) -> Vec<Gear> {
        let mut drawn: Vec<Gear> = Vec::new();
        for entry in self.state.iter().flat_map(|state| &state.inventory) {
            if matches!(entry.support, Support::Audio | Support::Controller) || entry.kind == "receiver" {
                continue;
            }
            let kind = if KINDS.contains(&entry.kind.as_str()) {
                entry.kind.as_str()
            } else {
                ""
            };
            let Some(model) = drawings::named(kind, &entry.name) else {
                continue;
            };
            let same = |shown: &Gear| {
                shown.model == model.id || model_name(&shown.device).eq_ignore_ascii_case(model_name(&entry.name))
            };
            if !found.iter().chain(&drawn).any(same) {
                let mut device = gear(kind, &entry.name, None);
                device.kind = model.kind.into();
                device.page = if model.kind == "webcam" { page_of("webcam") } else { 0 };
                drawn.push(device);
            }
        }
        drawn
    }

    /// The Logitech devices plugged in that have a page of their own, and its number.
    fn logitech_pages(&self) -> impl Iterator<Item = (i32, &LogitechDevice)> {
        let present = self.state.iter().flat_map(|state| &state.logitech);
        let present: Vec<&str> = present.map(|device| device.key.as_str()).collect();
        (FIRST_PAGE..)
            .zip(&self.logitech)
            .filter(move |(_, device)| present.contains(&device.key.as_str()) && !is_pad(device))
    }

    /// The controllers plugged in that have settings of their own: on the controllers page.
    pub fn pads(&self) -> impl Iterator<Item = &LogitechDevice> {
        let present = self.state.iter().flat_map(|state| &state.logitech);
        present.filter(|device| is_pad(device))
    }

    /// The controllers plugged in, those with settings of their own first. A `DualSense` Edge
    /// answers as two devices: it is one here.
    pub fn pad_tiles(&self) -> Vec<PadTile> {
        let mut others: Vec<Gear> = self
            .gear("")
            .into_iter()
            .filter(|gear| gear.kind == "gamepad")
            .collect();
        let mut tiles: Vec<PadTile> = Vec::new();
        for (place, device) in self.pads().enumerate() {
            let place = i32::try_from(place).unwrap_or(-1);
            let keeps = !device.key.starts_with(FORGETFUL_PADS);
            let same = |gear: &Gear| model_name(&gear.device).eq_ignore_ascii_case(&device.name);
            let free = |tile: &PadTile| if keeps { tile.own < 0 } else { tile.forgets < 0 };
            let known = tiles.iter().position(|tile| same(&tile.gear) && free(tile));
            let at = known.unwrap_or_else(|| {
                let found = others.iter().position(same).map(|at| others.remove(at));
                tiles.push(PadTile {
                    gear: found.unwrap_or_else(|| logitech(page_of("gamepad"), device)),
                    own: -1,
                    forgets: -1,
                });
                tiles.len() - 1
            });
            let slot = if keeps {
                &mut tiles[at].own
            } else {
                &mut tiles[at].forgets
            };
            *slot = place;
        }
        // Page 0: only its battery is known.
        let others = others.into_iter().filter(|gear| gear.page > 0);
        tiles.extend(others.map(|gear| PadTile {
            gear,
            own: -1,
            forgets: -1,
        }));
        tiles
    }

    /// The navigation's entries: one a kind of device, the one its page shows. The page open
    /// keeps its entry when its device goes.
    pub fn navigation(&self, devices: &[Gear], page: i32) -> Vec<Gear> {
        let shown = [self.mouse(), self.keyboard()].map(|device| device.map(|device| device.id.as_str()));
        let mut entries: Vec<Gear> = [
            "mouse",
            "keyboard",
            "headset",
            "webcam",
            "gamepad",
            "deck",
            "microphone",
        ]
        .into_iter()
        .flat_map(|kind| {
            let shared = devices
                .iter()
                .filter(|device| device.page > 0 && device.page < FIRST_PAGE && device.kind == kind)
                .find(|device| device.unit.is_empty() || shown.contains(&Some(device.unit.as_str())))
                .cloned()
                .or_else(|| (kind == "microphone" || page_of(kind) == page).then(|| gear(kind, "", None)));
            let own = devices
                .iter()
                .filter(move |device| device.page >= FIRST_PAGE && device.kind == kind)
                .cloned();
            shared.into_iter().chain(own)
        })
        .collect();
        let known = |entries: &[Gear], page| entries.iter().any(|entry| entry.page == page);
        for device in devices.iter().filter(|device| device.page >= FIRST_PAGE) {
            if !known(&entries, device.page) {
                entries.push(device.clone());
            }
        }
        if let Some(device) = self.logitech_device(page).filter(|_| !known(&entries, page)) {
            entries.push(logitech(page, device));
        }
        let mut kinds = HashMap::new();
        for entry in &entries {
            *kinds.entry(entry.kind.clone()).or_insert(0) += 1;
        }
        for entry in &mut entries {
            // The lights of a microphone already have a name of their own.
            entry.several = entry.kind != "microphone" && kinds[&entry.kind] > 1;
        }
        entries
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_model_without_a_drawing_has_the_one_of_its_kind() {
        assert_eq!(model_name("Logitech G502 X LIGHTSPEED"), "G502 X LIGHTSPEED");
        assert_eq!(model_name("HyperX Cloud Alpha Wireless"), "Cloud Alpha Wireless");
        assert_eq!(drawing("mouse", "Logitech G502 X LIGHTSPEED"), "g502x");
        assert_eq!(drawing("microphone", "Yeti Classic"), "yeti");
        assert_eq!(drawing("headset", "Unknown headset"), "");
    }

    #[test]
    fn a_controller_is_there_once_under_its_own_name() {
        let own = |key: &str, name: &str| LogitechDevice {
            key: key.to_owned(),
            maker: "PlayStation".to_owned(),
            name: name.to_owned(),
            kind: Some("gamepad".to_owned()),
            base: None,
            connected: true,
        };
        // As Windows lists them, and the battery one of them told.
        let mut battery = gear("gamepad", "PlayStation DualSense Edge", None);
        (battery.page, battery.percent) = (0, 60);
        let mut found = vec![
            gear("gamepad", "Wireless Controller", None),
            gear("gamepad", "Xbox Controller", None),
            battery,
        ];
        let mut named = Vec::new();
        for device in [own("a", "DualSense Edge"), own("b", "DualSense Edge")] {
            add_pad(&mut found, &mut named, &device);
        }
        let shown: Vec<_> = found
            .iter()
            .map(|pad| (pad.name.as_str(), pad.page, pad.percent))
            .collect();
        assert_eq!(shown, [("DualSense Edge", 6, 60), ("Xbox Controller", 6, -1)]);
    }

    #[test]
    fn a_microphone_with_lights_is_on_the_desk_once() {
        let lights = Gear {
            page: FIRST_PAGE,
            ..gear("microphone", "HyperX QuadCast S", None)
        };
        let sound = |name| gear("microphone", name, None);
        assert_eq!(each_once(vec![sound("HyperX QuadCast S"), lights.clone()]).len(), 1);
        assert_eq!(each_once(vec![sound("Yeti Classic"), lights.clone()]).len(), 2);
        assert_eq!(each_once(vec![lights]).len(), 1);
    }

    #[test]
    fn a_battery_is_low_only_while_it_drains() {
        let card = |percent, coarse: &str, charge: &str| WirelessCard {
            connected: true,
            percent,
            coarse: coarse.into(),
            charge: charge.into(),
            ..WirelessCard::default()
        };
        assert!(gear("headset", "", Some(&card(12, "", "discharging"))).low);
        assert!(!gear("headset", "", Some(&card(12, "", "charging"))).low);
        assert!(!gear("headset", "", Some(&card(40, "", "discharging"))).low);
        assert!(gear("headset", "", Some(&card(-1, "critical", "unknown"))).low);
    }
}
