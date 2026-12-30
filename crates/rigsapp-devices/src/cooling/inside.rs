//! What Windows says is inside this PC, for the pages that would otherwise stay empty: the
//! motherboard's name, and the boxes of fans and lights Rigsapp sees without knowing how to set
//! them. No device is opened, nothing is asked of any.

use rigsapp_hid::coolers::discovery::{self, Model};
use rigsapp_hid::listing::{HidList, Wanted};

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Inside {
    /// "Gigabyte B850 GAMING WIFI6"; empty: Windows does not know it.
    pub motherboard: String,
    /// Whose lights Rigsapp cannot set, once each. Those whose fans it can set are among them.
    pub unlit: Vec<&'static str>,
    /// Whose fans it cannot set.
    pub still: Vec<&'static str>,
}

/// A box, a cooler or a case that only its maker's program sets.
struct Unknown {
    vendor_id: u16,
    /// The first and the last one.
    products: (u16, u16),
    name: &'static str,
    /// It turns fans or a pump, more than their lights.
    turns: bool,
}

const fn unknown(vendor_id: u16, first: u16, last: u16, name: &'static str, turns: bool) -> Unknown {
    Unknown {
        vendor_id,
        products: (first, last),
        name,
        turns,
    }
}

/// From the lists of OpenRGB and liquidctl (GPL: facts only).
#[rustfmt::skip]
const UNKNOWN: &[Unknown] = &[
    unknown(0x1B1C, 0x0C1D, 0x0C1D, "Corsair Commander Core", true),
    unknown(0x1B1C, 0x0C3C, 0x0C3E, "Corsair Commander Core", true),
    unknown(0x1B1C, 0x0C0B, 0x0C0B, "Corsair Lighting Node Pro", false),
    unknown(0x1B1C, 0x0C1A, 0x0C1A, "Corsair Lighting Node Core", false),
    unknown(0x1B1C, 0x1D04, 0x1D04, "Corsair Spec Omega RGB", false),
    unknown(0x1E71, 0x2001, 0x2001, "NZXT HUE 2", false),
    unknown(0x1E71, 0x2012, 0x2012, "NZXT RGB Controller", false),
    unknown(0x1E71, 0x2021, 0x2021, "NZXT RGB Controller", false),
    unknown(0x1E71, 0x1712, 0x1712, "Cryorig H7 Quad Lumi", false),
    unknown(0x1E71, 0x1715, 0x1715, "NZXT Kraken M22", true),
    unknown(0x2516, 0x004F, 0x004F, "Cooler Master RGB Controller", false),
    unknown(0x2516, 0x1000, 0x1000, "Cooler Master ARGB Controller", false),
    unknown(0x2516, 0x1011, 0x1011, "Cooler Master ARGB Controller", false),
    unknown(0x2516, 0x0173, 0x0173, "Cooler Master ARGB Controller", false),
    unknown(0x2516, 0x01C9, 0x01C9, "Cooler Master ARGB Controller", false),
    unknown(0x2516, 0x01CB, 0x01CB, "Cooler Master ARGB Controller", false),
    unknown(0x2516, 0x0051, 0x0051, "AMD Wraith Prism", false),
    unknown(0x264A, 0x1FA5, 0x1FB5, "Thermaltake Riing", true),
    unknown(0x264A, 0x2135, 0x2145, "Thermaltake Riing Trio", true),
    unknown(0x264A, 0x2260, 0x2270, "Thermaltake Riing Quad", true),
    unknown(0x264A, 0x232B, 0x232B, "Thermaltake Riing Quad", true),
    unknown(0x1532, 0x0F1F, 0x0F1F, "Razer Chroma ARGB Controller", false),
    unknown(0x1532, 0x0F0E, 0x0F0E, "Razer Chroma PC Case Lighting Kit", false),
    unknown(0x1532, 0x0F13, 0x0F13, "Lian Li O11 Dynamic Razer Edition", false),
    unknown(0x0B05, 0x1887, 0x1887, "ASUS Ryuo", true),
    unknown(0x0B05, 0x1988, 0x1988, "ASUS Ryujin II", true),
    unknown(0x0B05, 0x1AA2, 0x1AA2, "ASUS Ryujin III", true),
    unknown(0x0B05, 0x1ADA, 0x1ADA, "ASUS Ryujin III", true),
    unknown(0x0B05, 0x1ADE, 0x1ADE, "ASUS Ryujin III", true),
    unknown(0x0B05, 0x1BCB, 0x1BCB, "ASUS Ryujin III", true),
    unknown(0x0DB0, 0xB130, 0xB130, "MSI MPG Coreliquid", true),
    unknown(0x0DB0, 0xCA00, 0xCA00, "MSI MPG Coreliquid", true),
    unknown(0x0DB0, 0xCA02, 0xCA02, "MSI MPG Coreliquid", true),
    unknown(0x0414, 0xA100, 0xA100, "Gigabyte RGB Controller", false),
    unknown(0x0CF2, 0xA200, 0xA200, "Lian Li Strimer", false),
    unknown(0x0416, 0x7371, 0x7371, "Lian Li Galahad II Trinity", true),
    unknown(0x0416, 0x7373, 0x7373, "Lian Li Galahad II Trinity", true),
    unknown(0x0416, 0x7395, 0x7395, "Lian Li Galahad II LCD", true),
    unknown(0x0C70, 0xF00D, 0xF00D, "Aquacomputer Quadro", true),
    unknown(0x0C70, 0xF00E, 0xF00E, "Aquacomputer D5 Next", true),
    unknown(0x0C70, 0xF010, 0xF010, "Aquacomputer Farbwerk 360", false),
    unknown(0x0C70, 0xF011, 0xF011, "Aquacomputer Octo", true),
];

pub fn inside() -> Inside {
    let vendors = UNKNOWN.iter().map(|one| one.vendor_id);
    let vendors = vendors.chain(discovery::MODELS.iter().map(|model| model.vendor_id));
    // Fewer than all of them, in case Windows is slow to describe one.
    let list = HidList::of(vendors.map(Wanted::vendor)).unwrap_or_default();
    among(
        &list,
        &motherboard(&rigsapp_fans::board_maker(), &rigsapp_fans::board_name()),
    )
}

fn among(list: &HidList, motherboard: &str) -> Inside {
    let mut inside = Inside {
        motherboard: motherboard.to_owned(),
        ..Inside::default()
    };
    let add = |names: &mut Vec<&'static str>, name| {
        if !names.contains(&name) {
            names.push(name);
        }
    };
    for collection in list.collections() {
        let (vendor, product) = (collection.vendor_id, collection.product_id);
        if let Some(model) = Model::find(vendor, product) {
            if model.lights().is_none() && !model.has_no_light() {
                add(&mut inside.unlit, model.name);
            }
        } else if let Some(one) = UNKNOWN
            .iter()
            .find(|one| one.vendor_id == vendor && (one.products.0..=one.products.1).contains(&product))
        {
            add(&mut inside.unlit, one.name);
            if one.turns {
                add(&mut inside.still, one.name);
            }
        }
    }
    inside
}

/// "Gigabyte B850 GAMING WIFI6", as people say it. What a PC's maker never filled in is nothing.
fn motherboard(maker: &str, board: &str) -> String {
    const NOT_FILLED: [&str; 4] = ["O.E.M", "DEFAULT STRING", "SYSTEM MANUFACTURER", "NOT APPLICABLE"];
    const SHORT: [(&str, &str); 6] = [
        ("GIGABYTE", "Gigabyte"),
        ("ASUS", "ASUS"),
        ("ASROCK", "ASRock"),
        ("MICRO-STAR", "MSI"),
        ("MSI", "MSI"),
        ("LENOVO", "Lenovo"),
    ];
    let known = |text: &str| {
        let capitals = text.to_uppercase();
        !NOT_FILLED.iter().any(|nothing| capitals.contains(nothing))
    };
    let maker = Some(maker.trim()).filter(|maker| known(maker)).unwrap_or_default();
    let board = Some(board.trim()).filter(|board| known(board)).unwrap_or_default();
    let capitals = maker.to_uppercase();
    let short = SHORT.iter().find(|(long, _)| capitals.starts_with(long));
    let maker = short.map_or(maker, |(_, short)| short);
    if board.is_empty() {
        // The maker alone tells nobody which one it is.
        return String::new();
    }
    super::board::shown_name(maker, board).trim().to_owned()
}

/// One line of the log: what someone far away asks first about fans or lights that do not show.
pub(super) fn line(lights: &[&str], coolers: &[&str], helper: bool) -> String {
    let inside = inside();
    let or = |names: &[&str]| match names {
        [] => "none".to_owned(),
        _ => names.join(", "),
    };
    format!(
        "Inside the PC: motherboard \"{}\", its lights by USB: {}; coolers and hubs: {}; seen but not lit by Rigsapp: \
         {}; fan helper {}.",
        inside.motherboard,
        or(lights),
        or(coolers),
        or(&inside.unlit),
        if helper { "running" } else { "not turned on" },
    )
}

#[cfg(test)]
mod tests {
    use rigsapp_hid::listing::Collection;

    use super::*;

    #[test]
    fn a_motherboard_has_the_name_people_give_it() {
        let gigabyte = "Gigabyte Technology Co., Ltd.";
        assert_eq!(motherboard(gigabyte, "B850 GAMING WIFI6"), "Gigabyte B850 GAMING WIFI6");
        let msi = "Micro-Star International Co., Ltd.";
        assert_eq!(motherboard(msi, "B550 TOMAHAWK (MS-7C91)"), "MSI B550 TOMAHAWK");
        assert_eq!(
            motherboard("ASUSTeK COMPUTER INC.", "PRIME B650-PLUS"),
            "ASUS PRIME B650-PLUS"
        );
        assert_eq!(motherboard("Dell Inc.", "0K240Y"), "Dell Inc. 0K240Y");
        assert_eq!(motherboard("To be filled by O.E.M.", "X99"), "X99");
        assert_eq!(motherboard(gigabyte, "Default string"), "");
        assert_eq!(motherboard("", ""), "");
    }

    #[test]
    fn what_cannot_be_set_is_named_once() {
        let plugged = |ids, path| Collection::sample(ids, (0xFF00, 1), 0, path, path);
        let list = HidList::sample(vec![
            plugged((0x2516, 0x1011), "a"),
            plugged((0x2516, 0x0173), "b"),
            plugged((0x264A, 0x1FA6), "c"),
            // Its fans can be set, not its lights.
            plugged((0x1E71, 0x2011), "d"),
            // Everything of these can, or they have no light.
            plugged((0x1B1C, 0x0C10), "e"),
            plugged((0x1E71, 0x1711), "f"),
            // A mouse of the same maker.
            plugged((0x2516, 0x0141), "g"),
        ]);
        let inside = among(&list, "MSI B550 TOMAHAWK");
        assert_eq!(
            inside.unlit,
            [
                "Cooler Master ARGB Controller",
                "Thermaltake Riing",
                "NZXT RGB & Fan Controller"
            ]
        );
        assert_eq!(inside.still, ["Thermaltake Riing"]);
    }

    #[test]
    fn nothing_settable_is_among_the_unknown() {
        for one in UNKNOWN {
            for product in one.products.0..=one.products.1 {
                assert!(Model::find(one.vendor_id, product).is_none(), "{}", one.name);
            }
        }
    }
}
