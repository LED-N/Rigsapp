//! The graphics cards, and how far their family can be taken without worry.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Maker {
    Nvidia,
    Amd,
    Intel,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Family {
    Pascal,
    Turing,
    Ampere,
    Ada,
    Blackwell,
    /// RX 400 and 500, Vega and Radeon VII.
    OldRadeon,
    Rdna1,
    Rdna2,
    Rdna3,
    Rdna4,
    Alchemist,
    Battlemage,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Chips {
    Gddr5,
    Gddr5x,
    Gddr6,
    Gddr6x,
    Gddr7,
    Hbm,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Model {
    pub name: &'static str,
    pub family: Family,
    pub chips: Chips,
    /// What its maker's own version draws.
    pub watts: u32,
}

/// What a family is taken to, at most. Each is well under half of what the reviews named beside
/// it reached without touching the voltage, except where it says otherwise.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Reach {
    /// Added to the chip, in MHz.
    pub core: i32,
    /// Added to the memory, in MT/s.
    pub memory: i32,
    /// Added to the voltage, in mV: always negative.
    pub voltage: i32,
}

impl Family {
    pub fn maker(self) -> Maker {
        match self {
            Self::Pascal | Self::Turing | Self::Ampere | Self::Ada | Self::Blackwell => Maker::Nvidia,
            Self::OldRadeon | Self::Rdna1 | Self::Rdna2 | Self::Rdna3 | Self::Rdna4 => Maker::Amd,
            Self::Alchemist | Self::Battlemage => Maker::Intel,
        }
    }

    fn core(self) -> i32 {
        match self {
            // No review was read for this one: the least of its makers'.
            Self::Pascal => 45,
            // RTX 2060: +160 (TechPowerUp).
            Self::Turing => 60,
            // RTX 3060 Ti: +80 (The FPS Review): a little over half.
            Self::Ampere => 45,
            // RTX 4060 Ti: +170 (The FPS Review).
            Self::Ada => 75,
            // +275 to +350 on average chips (Igor's Lab).
            Self::Blackwell => 120,
            // Arc B580: +75 held, +100 crashed (TechPowerUp).
            Self::Battlemage => 35,
            // Radeon cards raise their speed by themselves once their voltage is lower.
            _ => 0,
        }
    }

    fn voltage(self) -> i32 {
        match self {
            // No review was read for these two.
            Self::Rdna1 | Self::Rdna2 => -20,
            // RX 7800 XT: 1150 mV from the factory, 970 held (TechPowerUp).
            Self::Rdna3 => -40,
            // RX 9070 XT: -100 held, -200 did not (HWCooling).
            Self::Rdna4 => -40,
            _ => 0,
        }
    }
}

impl Model {
    pub fn reach(&self) -> Reach {
        let memory = match (self.chips, self.family) {
            (_, Family::OldRadeon | Family::Rdna1 | Family::Alchemist | Family::Battlemage) | (Chips::Hbm, _) => 0,
            (Chips::Gddr5 | Chips::Gddr5x, _) => 200,
            // RTX 3060 Ti +1500, RTX 2060 +2700, RTX 4060 Ti +2400.
            (Chips::Gddr6, Family::Turing | Family::Ampere | Family::Ada | Family::Blackwell) => 500,
            // RX 7800 XT: +1500.
            (Chips::Gddr6, _) => 300,
            // Already close to 100 °C on many cards.
            (Chips::Gddr6x, _) => 200,
            // RTX 5070: +3000, the most the driver gave it.
            (Chips::Gddr7, _) => 1000,
        };
        Reach {
            core: self.family.core(),
            memory,
            voltage: self.family.voltage(),
        }
    }

    /// Its 16-pin power plug works close to its limit: some melted, even with less power.
    pub fn strains_its_plug(&self) -> bool {
        matches!(self.name, "RTX 4090" | "RTX 4090 D" | "RTX 5090" | "RTX 5090 D")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Found {
    Model(Model),
    /// A card, but one of a laptop.
    Laptop,
    /// The graphics inside a processor.
    Integrated,
    /// Made for work: its maker sets it for being right rather than fast.
    Workstation,
    Unknown,
}

const fn model(name: &'static str, family: Family, chips: Chips, watts: u32) -> Model {
    Model {
        name,
        family,
        chips,
        watts,
    }
}

use Chips::{Gddr5, Gddr5x, Gddr6, Gddr6x, Gddr7, Hbm};
use Family::{Ada, Alchemist, Ampere, Battlemage, Blackwell, OldRadeon, Pascal, Rdna1, Rdna2, Rdna3, Rdna4, Turing};

pub const MODELS: &[Model] = &[
    model("GT 1030", Pascal, Gddr5, 30),
    model("GTX 1050", Pascal, Gddr5, 75),
    model("GTX 1050 Ti", Pascal, Gddr5, 75),
    model("GTX 1060", Pascal, Gddr5, 120),
    model("GTX 1070", Pascal, Gddr5, 150),
    model("GTX 1070 Ti", Pascal, Gddr5, 180),
    model("GTX 1080", Pascal, Gddr5x, 180),
    model("GTX 1080 Ti", Pascal, Gddr5x, 250),
    model("GTX 1630", Turing, Gddr6, 75),
    // Sold with GDDR5 or GDDR6 under the same name: taken as the slower.
    model("GTX 1650", Turing, Gddr5, 75),
    model("GTX 1650 SUPER", Turing, Gddr6, 100),
    model("GTX 1660", Turing, Gddr5, 120),
    model("GTX 1660 SUPER", Turing, Gddr6, 125),
    model("GTX 1660 Ti", Turing, Gddr6, 120),
    model("RTX 2060", Turing, Gddr6, 160),
    model("RTX 2060 SUPER", Turing, Gddr6, 175),
    model("RTX 2070", Turing, Gddr6, 175),
    model("RTX 2070 SUPER", Turing, Gddr6, 215),
    model("RTX 2080", Turing, Gddr6, 215),
    model("RTX 2080 SUPER", Turing, Gddr6, 250),
    model("RTX 2080 Ti", Turing, Gddr6, 250),
    model("RTX 3050", Ampere, Gddr6, 130),
    model("RTX 3060", Ampere, Gddr6, 170),
    model("RTX 3060 Ti", Ampere, Gddr6, 200),
    model("RTX 3070", Ampere, Gddr6, 220),
    model("RTX 3070 Ti", Ampere, Gddr6x, 290),
    model("RTX 3080", Ampere, Gddr6x, 320),
    model("RTX 3080 Ti", Ampere, Gddr6x, 350),
    model("RTX 3090", Ampere, Gddr6x, 350),
    model("RTX 3090 Ti", Ampere, Gddr6x, 450),
    model("RTX 4060", Ada, Gddr6, 115),
    model("RTX 4060 Ti", Ada, Gddr6, 160),
    // Sold with GDDR6X, then with GDDR6.
    model("RTX 4070", Ada, Gddr6x, 200),
    model("RTX 4070 SUPER", Ada, Gddr6x, 220),
    model("RTX 4070 Ti", Ada, Gddr6x, 285),
    model("RTX 4070 Ti SUPER", Ada, Gddr6x, 285),
    model("RTX 4080", Ada, Gddr6x, 320),
    model("RTX 4080 SUPER", Ada, Gddr6x, 320),
    model("RTX 4090", Ada, Gddr6x, 450),
    model("RTX 4090 D", Ada, Gddr6x, 425),
    model("RTX 5050", Blackwell, Gddr6, 130),
    model("RTX 5060", Blackwell, Gddr7, 145),
    model("RTX 5060 Ti", Blackwell, Gddr7, 180),
    model("RTX 5070", Blackwell, Gddr7, 250),
    model("RTX 5070 Ti", Blackwell, Gddr7, 300),
    model("RTX 5080", Blackwell, Gddr7, 360),
    model("RTX 5090", Blackwell, Gddr7, 575),
    model("RTX 5090 D", Blackwell, Gddr7, 575),
    model("RX 460", OldRadeon, Gddr5, 75),
    model("RX 470", OldRadeon, Gddr5, 120),
    model("RX 480", OldRadeon, Gddr5, 150),
    model("RX 550", OldRadeon, Gddr5, 50),
    model("RX 560", OldRadeon, Gddr5, 80),
    model("RX 570", OldRadeon, Gddr5, 150),
    model("RX 580", OldRadeon, Gddr5, 185),
    model("RX 590", OldRadeon, Gddr5, 225),
    model("RX VEGA 56", OldRadeon, Hbm, 210),
    model("RX VEGA 64", OldRadeon, Hbm, 295),
    model("VII", OldRadeon, Hbm, 300),
    model("RX 5500 XT", Rdna1, Gddr6, 130),
    model("RX 5600 XT", Rdna1, Gddr6, 150),
    model("RX 5700", Rdna1, Gddr6, 180),
    model("RX 5700 XT", Rdna1, Gddr6, 225),
    model("RX 6400", Rdna2, Gddr6, 53),
    model("RX 6500 XT", Rdna2, Gddr6, 107),
    model("RX 6600", Rdna2, Gddr6, 132),
    model("RX 6600 XT", Rdna2, Gddr6, 160),
    model("RX 6650 XT", Rdna2, Gddr6, 180),
    model("RX 6700", Rdna2, Gddr6, 175),
    model("RX 6700 XT", Rdna2, Gddr6, 230),
    model("RX 6750 XT", Rdna2, Gddr6, 250),
    model("RX 6800", Rdna2, Gddr6, 250),
    model("RX 6800 XT", Rdna2, Gddr6, 300),
    model("RX 6900 XT", Rdna2, Gddr6, 300),
    model("RX 6950 XT", Rdna2, Gddr6, 335),
    model("RX 7600", Rdna3, Gddr6, 165),
    model("RX 7600 XT", Rdna3, Gddr6, 190),
    model("RX 7700 XT", Rdna3, Gddr6, 245),
    model("RX 7800 XT", Rdna3, Gddr6, 263),
    model("RX 7900 GRE", Rdna3, Gddr6, 260),
    model("RX 7900 XT", Rdna3, Gddr6, 315),
    model("RX 7900 XTX", Rdna3, Gddr6, 355),
    model("RX 9060 XT", Rdna4, Gddr6, 160),
    model("RX 9070 GRE", Rdna4, Gddr6, 220),
    model("RX 9070", Rdna4, Gddr6, 220),
    model("RX 9070 XT", Rdna4, Gddr6, 304),
    model("A310", Alchemist, Gddr6, 75),
    model("A380", Alchemist, Gddr6, 75),
    model("A580", Alchemist, Gddr6, 185),
    model("A750", Alchemist, Gddr6, 225),
    model("A770", Alchemist, Gddr6, 225),
    model("B570", Battlemage, Gddr6, 150),
    model("B580", Battlemage, Gddr6, 190),
];

pub fn find(name: &str) -> Found {
    let plain = name.replace("(R)", " ").replace("(TM)", " ").to_ascii_uppercase();
    let words: Vec<&str> = plain.split_whitespace().collect();
    let has = |word: &str| words.contains(&word);
    // "RTX 3060 Laptop GPU", "GTX 1060 with Max-Q Design", "RX 6700M", "GeForce MX450".
    let numbered = |word: &&&str| word.len() > 3 && word.starts_with(|first: char| first.is_ascii_alphanumeric());
    let of_laptop = |word: &&str| {
        let digits = word.trim_end_matches(['M', 'S']);
        (3..=4).contains(&digits.len()) && digits.len() < word.len() && digits.bytes().all(|byte| byte.is_ascii_digit())
            || word.starts_with("MX") && word[2..].bytes().all(|byte| byte.is_ascii_digit())
            // Intel's: A370M, A770M.
            || word.len() == 5 && word.starts_with('A') && word.ends_with('M')
    };
    if has("LAPTOP") || has("MAX-Q") || has("MOBILE") || words.iter().filter(numbered).any(of_laptop) {
        return Found::Laptop;
    }
    let work = ["QUADRO", "PRO", "TESLA", "TITAN", "NVS", "FIREPRO", "INSTINCT"];
    if work.into_iter().any(has) || has("RTX") && words.iter().any(|word| word.starts_with('A') || *word == "ADA") {
        return Found::Workstation;
    }
    let brand = ["GEFORCE", "RADEON", "ARC"].into_iter().find(|brand| has(brand));
    let after = |model: &Model| {
        let wanted: Vec<String> = model.name.split(' ').map(str::to_ascii_uppercase).collect();
        // A short name needs its brand beside it.
        let long = wanted.len() > 1 || brand.is_some();
        (long && words.windows(wanted.len()).any(|seen| seen == wanted)).then_some(wanted.len())
    };
    // The longest: "RTX 4070 Ti SUPER" is also an RTX 4070 and an RTX 4070 Ti.
    let best = MODELS
        .iter()
        .filter_map(|model| Some((after(model)?, model)))
        .max_by_key(|(length, _)| *length);
    if let Some((length, model)) = best {
        // "RTX 5070 Ti SUPER" is not out: a word this table does not know makes another card.
        let more = ["TI", "SUPER", "XT", "XTX", "GRE", "D", "LE"];
        let said = words.iter().filter(|word| more.contains(word)).count();
        let known = model
            .name
            .split(' ')
            .filter(|word| more.contains(&word.to_ascii_uppercase().as_str()))
            .count();
        return if said == known && length > 0 {
            Found::Model(*model)
        } else {
            Found::Unknown
        };
    }
    let inside = ["UHD", "HD", "IRIS"].into_iter().any(has)
        || has("RADEON") && !has("RX") && !has("R9") && !has("R7") && !has("HD")
        || has("INTEL") && has("GRAPHICS")
        // "Radeon RX Vega 11 Graphics" is in a processor; the card says 56 or 64.
        || has("VEGA") && has("GRAPHICS");
    if inside { Found::Integrated } else { Found::Unknown }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_as_windows_writes_them() {
        for (name, model) in [
            ("NVIDIA GeForce RTX 3060 Ti", "RTX 3060 Ti"),
            ("NVIDIA GeForce GTX 1060 6GB", "GTX 1060"),
            ("NVIDIA GeForce RTX 4070 Ti SUPER", "RTX 4070 Ti SUPER"),
            ("NVIDIA GeForce RTX 5090", "RTX 5090"),
            ("AMD Radeon RX 7900 XTX", "RX 7900 XTX"),
            ("AMD Radeon RX 9070 XT", "RX 9070 XT"),
            ("Radeon RX 580 Series", "RX 580"),
            ("AMD Radeon VII", "VII"),
            ("Radeon RX Vega 56", "RX VEGA 56"),
            ("Intel(R) Arc(TM) B580 Graphics", "B580"),
            ("Intel(R) Arc(TM) A770 Graphics", "A770"),
        ] {
            assert!(
                matches!(find(name), Found::Model(found) if found.name == model),
                "{name}: {:?}",
                find(name)
            );
        }
    }

    #[test]
    fn what_is_not_a_known_desktop_card_is_never_taken_for_one() {
        for (name, found) in [
            ("NVIDIA GeForce RTX 4070 Laptop GPU", Found::Laptop),
            ("NVIDIA GeForce GTX 1060 with Max-Q Design", Found::Laptop),
            ("AMD Radeon RX 6700M", Found::Laptop),
            ("AMD Radeon RX 7600S", Found::Laptop),
            ("NVIDIA GeForce MX450", Found::Laptop),
            ("Intel(R) Arc(TM) A370M Graphics", Found::Laptop),
            ("Intel(R) UHD Graphics 630", Found::Integrated),
            ("AMD Radeon(TM) Graphics", Found::Integrated),
            ("AMD Radeon(TM) Vega 8 Graphics", Found::Integrated),
            ("Intel(R) Arc(TM) Graphics", Found::Integrated),
            ("AMD Radeon(TM) RX Vega 11 Graphics", Found::Integrated),
            ("NVIDIA RTX A2000 12GB", Found::Workstation),
            ("NVIDIA Quadro P2000", Found::Workstation),
            ("AMD Radeon PRO W7800", Found::Workstation),
            ("NVIDIA GeForce RTX 5070 Ti SUPER", Found::Unknown),
            ("NVIDIA GeForce RTX 6080", Found::Unknown),
            ("NVIDIA GeForce GTX 970", Found::Unknown),
            ("", Found::Unknown),
            ("É", Found::Unknown),
        ] {
            assert_eq!(find(name), found, "{name}");
        }
    }

    #[test]
    fn every_model_is_found_by_its_own_name_and_kept_within_reason() {
        for model in MODELS {
            let brand = match model.family.maker() {
                Maker::Nvidia => "NVIDIA GeForce",
                Maker::Amd => "AMD Radeon",
                Maker::Intel => "Intel(R) Arc(TM)",
            };
            assert_eq!(
                find(&format!("{brand} {}", model.name)),
                Found::Model(*model),
                "{}",
                model.name
            );
            let reach = model.reach();
            assert!((0..=120).contains(&reach.core) && (0..=1000).contains(&reach.memory));
            assert!((-40..=0).contains(&reach.voltage), "a voltage is never raised");
            assert!((20..=600).contains(&model.watts));
        }
    }
}
