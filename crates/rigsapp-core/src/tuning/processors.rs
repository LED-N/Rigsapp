//! The processors: which can be tuned, how, and what memory they are sold for.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Line {
    /// Intel Core, by generation: 6 to 14.
    Core(u8),
    /// Core Ultra 200S for desktops.
    Ultra200,
    /// The same, second edition (270K Plus, 250K Plus).
    Ultra200Plus,
    /// Ryzen, by the architecture inside rather than the first digit.
    Zen1,
    ZenPlus,
    Zen2,
    Zen3,
    Zen4,
    Zen5,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Processor {
    pub line: Line,
    /// 3, 5, 7 or 9.
    pub tier: u8,
    /// Its maker lets its speed be changed.
    pub unlocked: bool,
    /// AMD's extra cache on top (X3D), that fears heat and voltage.
    pub stacked: bool,
    /// Already pushed by its maker (KS).
    pub pushed: bool,
    /// About the most it draws.
    pub watts: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Found {
    Desktop(Processor),
    Laptop,
    /// Not in this table: too old, too new, or for servers and workstations.
    Unknown,
}

impl Processor {
    pub fn is_intel(&self) -> bool {
        matches!(self.line, Line::Core(_) | Line::Ultra200 | Line::Ultra200Plus)
    }

    /// Core of the 13th and 14th generations, that wear out for good when their voltage is too
    /// high. Intel names those of 65 W and more: the small i3 is not one.
    pub fn wears_out(&self) -> bool {
        matches!(self.line, Line::Core(13 | 14)) && self.tier >= 5
    }

    /// AMD's Curve Optimizer exists for it.
    pub fn has_curve(&self) -> bool {
        match self.line {
            // The 5800X3D and its brothers only let the memory be tuned.
            Line::Zen3 => !self.stacked,
            Line::Zen4 | Line::Zen5 => true,
            _ => false,
        }
    }

    /// The memory its maker promises, in MT/s, with two modules.
    pub fn official(&self, ddr: u8) -> Option<u32> {
        Some(match (self.line, ddr) {
            (Line::Core(6), 4) => 2133,
            (Line::Core(7), 4) => 2400,
            (Line::Core(8 | 9), 4) => {
                if self.tier == 3 {
                    2400
                } else {
                    2666
                }
            }
            (Line::Core(10), 4) => {
                if self.tier >= 7 {
                    2933
                } else {
                    2666
                }
            }
            (Line::Core(11..=14), 4) => 3200,
            (Line::Core(12), 5) => 4800,
            (Line::Core(13 | 14), 5) => {
                if self.tier >= 7 {
                    5600
                } else {
                    4800
                }
            }
            // 6400, and 7200 for Plus, only with modules that have their own clock (CUDIMM).
            (Line::Ultra200 | Line::Ultra200Plus, 5) => 5600,
            (Line::Zen1, 4) => 2666,
            (Line::ZenPlus, 4) => 2933,
            (Line::Zen2 | Line::Zen3, 4) => 3200,
            (Line::Zen4, 5) => 5200,
            (Line::Zen5, 5) => 5600,
            _ => return None,
        })
    }

    /// The fastest memory that is easy on it: past that, many do not hold, or lose more than
    /// they gain.
    pub fn comfortable(&self, ddr: u8) -> Option<u32> {
        Some(match (self.line, ddr) {
            (Line::Core(6 | 7), 4) => 3200,
            (Line::Core(8..=14), 4) => 3600,
            (Line::Core(12), 5) => 6000,
            (Line::Core(13 | 14), 5) => 6400,
            (Line::Ultra200 | Line::Ultra200Plus, 5) => 7200,
            (Line::Zen1, 4) => 2933,
            (Line::ZenPlus, 4) => 3200,
            // AMD's own sweet spots: memory and processor then work at the same pace.
            (Line::Zen2 | Line::Zen3, 4) => 3600,
            (Line::Zen4 | Line::Zen5, 5) => 6000,
            _ => return None,
        })
    }
}

/// Its number, then the letters after it.
fn split(word: &str) -> Option<(u32, &str)> {
    let end = word.find(|letter: char| !letter.is_ascii_digit()).unwrap_or(word.len());
    Some((word[..end].parse().ok()?, &word[end..]))
}

pub fn find(name: &str) -> Found {
    let plain = name.replace("(R)", " ").replace("(TM)", " ").to_ascii_uppercase();
    let words: Vec<&str> = plain.split_whitespace().collect();
    if words.contains(&"RYZEN") {
        return ryzen(&words);
    }
    if let Some(at) = words.iter().position(|word| *word == "ULTRA") {
        return ultra(&words[at + 1..]);
    }
    let core = words.iter().find_map(|word| {
        let (tier, model) = word.strip_prefix('I')?.split_once('-')?;
        Some((tier.parse().ok()?, split(model)?))
    });
    match core {
        Some((tier @ (3 | 5 | 7 | 9), (number, letters))) => intel(tier, number, letters),
        _ => Found::Unknown,
    }
}

fn intel(tier: u8, number: u32, letters: &str) -> Found {
    // i7-1165G7, i5-1235U: four digits, but of the 10th to 14th generations.
    if (1000..1500).contains(&number) || letters.starts_with(['H', 'U', 'P', 'Y', 'G', 'M', 'E']) {
        return Found::Laptop;
    }
    let generation = (number / 1000) as u8;
    // X and XE: another socket, for workstations.
    if !(6..=14).contains(&generation) || letters.starts_with('X') {
        return Found::Unknown;
    }
    let unlocked = letters.starts_with('K');
    let watts = match (generation, tier, unlocked) {
        (_, 3, _) => 90,
        (6 | 7, ..) => 120,
        (8 | 9, 5, _) => 130,
        (8 | 9, ..) => 180,
        (10 | 11, 5, _) => 180,
        (10 | 11, ..) => 250,
        (_, 5, false) => 154,
        (_, 5, true) => 181,
        (12, 7, _) => 190,
        (12, ..) => 241,
        _ => 253,
    };
    Found::Desktop(Processor {
        line: Line::Core(generation),
        tier,
        unlocked,
        stacked: false,
        pushed: letters.starts_with("KS"),
        watts,
    })
}

fn ultra(words: &[&str]) -> Found {
    let (Some(tier), Some((number, letters))) = (
        words.first().and_then(|tier| tier.parse().ok()),
        words.get(1).and_then(|word| split(word)),
    ) else {
        return Found::Unknown;
    };
    if letters.starts_with(['H', 'U', 'V', 'P']) {
        return Found::Laptop;
    }
    if !(200..300).contains(&number) || !matches!(tier, 5 | 7 | 9) {
        return Found::Unknown;
    }
    let plus = words.get(2) == Some(&"PLUS");
    Found::Desktop(Processor {
        line: if plus { Line::Ultra200Plus } else { Line::Ultra200 },
        tier,
        unlocked: letters.starts_with('K'),
        stacked: false,
        pushed: false,
        watts: if tier == 5 { 159 } else { 250 },
    })
}

fn ryzen(words: &[&str]) -> Found {
    if words.contains(&"THREADRIPPER") || words.contains(&"EMBEDDED") {
        return Found::Unknown;
    }
    // Ryzen AI, Ryzen Z1: laptops and handhelds.
    if words.contains(&"AI") || words.iter().any(|word| word.starts_with('Z') && word.len() == 2) {
        return Found::Laptop;
    }
    let Some(tier) = words.iter().find_map(|word| match *word {
        "3" => Some(3),
        "5" => Some(5),
        "7" => Some(7),
        "9" => Some(9),
        _ => None,
    }) else {
        return Found::Unknown;
    };
    let Some((number, letters)) = words
        .iter()
        .filter_map(|word| split(word))
        .find(|(number, _)| (1000..10_000).contains(number))
    else {
        return Found::Unknown;
    };
    if letters.starts_with(['U', 'H', 'C']) {
        return Found::Laptop;
    }
    let graphics = letters.starts_with('G');
    let line = match (number / 1000, graphics) {
        (1, _) | (2, true) => Line::Zen1,
        (2, false) | (3, true) => Line::ZenPlus,
        (3, false) | (4, _) => Line::Zen2,
        (5, _) => Line::Zen3,
        (7 | 8, _) => Line::Zen4,
        (9, _) => Line::Zen5,
        _ => return Found::Unknown,
    };
    let stacked = letters.starts_with("X3D");
    let new = matches!(line, Line::Zen4 | Line::Zen5);
    let watts = match (tier, new) {
        // The two with the cache on both halves draw more still.
        (9, true) if letters.starts_with("X3D2") => 270,
        (9, true) => 230,
        (7, true) => 162,
        (9 | 7, false) => 142,
        (5, true) => 142,
        _ => 90,
    };
    Found::Desktop(Processor {
        line,
        tier,
        unlocked: !(stacked && line == Line::Zen3),
        stacked,
        pushed: false,
        watts,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn desktop(name: &str) -> Processor {
        match find(name) {
            Found::Desktop(processor) => processor,
            other => panic!("{name}: {other:?}"),
        }
    }

    #[test]
    fn names_as_windows_writes_them() {
        for (name, line, tier, unlocked) in [
            ("Intel(R) Core(TM) i7-8700K CPU @ 3.70GHz", Line::Core(8), 7, true),
            ("Intel Core i5-6600 CPU @ 3.30GHz", Line::Core(6), 5, false),
            ("Intel(R) Core(TM) i9-10900KF CPU @ 3.70GHz", Line::Core(10), 9, true),
            ("12th Gen Intel(R) Core(TM) i5-12400F", Line::Core(12), 5, false),
            ("13th Gen Intel(R) Core(TM) i7-13700K", Line::Core(13), 7, true),
            ("Intel(R) Core(TM) i3-14100F", Line::Core(14), 3, false),
            ("Intel(R) Core(TM) Ultra 9 285K", Line::Ultra200, 9, true),
            ("Intel(R) Core(TM) Ultra 5 225F", Line::Ultra200, 5, false),
            ("Intel(R) Core(TM) Ultra 7 270K Plus", Line::Ultra200Plus, 7, true),
            ("AMD Ryzen 5 1600 Six-Core Processor", Line::Zen1, 5, true),
            ("AMD Ryzen 5 2400G with Radeon Vega Graphics", Line::Zen1, 5, true),
            ("AMD Ryzen 5 2600 Six-Core Processor", Line::ZenPlus, 5, true),
            ("AMD Ryzen 7 3700X 8-Core Processor", Line::Zen2, 7, true),
            ("AMD Ryzen 7 5800X3D 8-Core Processor", Line::Zen3, 7, false),
            ("AMD Ryzen 5 PRO 5650G with Radeon Graphics", Line::Zen3, 5, true),
            ("AMD Ryzen 5 7600 6-Core Processor", Line::Zen4, 5, true),
            ("AMD Ryzen 5 8400F 6-Core Processor", Line::Zen4, 5, true),
            ("AMD Ryzen 7 9800X3D 8-Core Processor", Line::Zen5, 7, true),
            (
                "AMD Ryzen 9 9950X3D2 Dual Edition 16-Core Processor",
                Line::Zen5,
                9,
                true,
            ),
        ] {
            let found = desktop(name);
            assert_eq!(
                (found.line, found.tier, found.unlocked),
                (line, tier, unlocked),
                "{name}"
            );
            assert!((60..=300).contains(&found.watts));
        }
        assert!(desktop("AMD Ryzen 7 9850X3D 8-Core Processor").stacked);
        assert!(desktop("Intel(R) Core(TM) i9-14900KS").pushed);
    }

    #[test]
    fn laptops_and_strangers_are_left_out() {
        for name in [
            "Intel(R) Core(TM) i7-1165G7 @ 2.80GHz",
            "12th Gen Intel(R) Core(TM) i7-12700H",
            "13th Gen Intel(R) Core(TM) i9-13980HX",
            "Intel(R) Core(TM) i5-8250U CPU @ 1.60GHz",
            "Intel(R) Core(TM) Ultra 7 155H",
            "Intel(R) Core(TM) Ultra 9 275HX",
            "AMD Ryzen 7 5800H with Radeon Graphics",
            "AMD Ryzen 9 7945HX3D 16-Core Processor",
            "AMD Ryzen AI 9 HX 370 w/ Radeon 890M",
            "AMD Ryzen Z1 Extreme",
        ] {
            assert_eq!(find(name), Found::Laptop, "{name}");
        }
        for name in [
            "",
            "É",
            "CPU",
            "Intel(R) Core(TM) i7-4770K CPU @ 3.50GHz",
            "Intel(R) Core(TM) i9-10980XE CPU @ 3.00GHz",
            "Intel(R) Core(TM) i7-7800X CPU @ 3.50GHz",
            "Intel(R) Xeon(R) CPU E5-2670",
            "Intel(R) Core(TM) Ultra 9 485K",
            "AMD Ryzen Threadripper 3970X 32-Core Processor",
            "AMD Ryzen 9 10950X 24-Core Processor",
            "AMD FX(tm)-8350 Eight-Core Processor",
            "Intel(R) Core(TM) 5 120F",
        ] {
            assert_eq!(find(name), Found::Unknown, "{name}");
        }
    }

    #[test]
    fn comfortable_memory_is_never_below_the_official_one() {
        for line in (6..=14).map(Line::Core).chain([
            Line::Ultra200,
            Line::Ultra200Plus,
            Line::Zen1,
            Line::ZenPlus,
            Line::Zen2,
            Line::Zen3,
            Line::Zen4,
            Line::Zen5,
        ]) {
            for (ddr, tier) in [(4, 3), (4, 9), (5, 3), (5, 9)] {
                let processor = Processor {
                    line,
                    tier,
                    unlocked: true,
                    stacked: false,
                    pushed: false,
                    watts: 100,
                };
                let (official, comfortable) = (processor.official(ddr), processor.comfortable(ddr));
                assert_eq!(official.is_some(), comfortable.is_some(), "{line:?}");
                assert!(official <= comfortable, "{line:?}");
            }
        }
    }
}
