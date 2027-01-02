//! The PC's memory modules: the speed they were sold for, and the one they run at.

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Module {
    /// 3, 4 or 5; 0: another kind, or not known.
    pub ddr: u8,
    pub mib: u32,
    /// Its maker's name for it: "CMK32GX4M2D3600C18".
    pub part: String,
    /// The fastest it announces by itself, in MT/s: often less than it was sold for.
    pub announced: Option<u32>,
    /// What it runs at now, in MT/s.
    pub running: Option<u32>,
}

const DDR4: &[u32] = &[
    2133, 2400, 2666, 2800, 2933, 3000, 3200, 3333, 3400, 3466, 3600, 3733, 3800, 3866, 4000, 4133, 4266, 4400, 4600,
    4800, 5000, 5333,
];

fn is_sold(ddr: u8, speed: u32) -> bool {
    match ddr {
        4 => DDR4.contains(&speed),
        5 => (4800..=10_000).contains(&speed) && speed % 200 == 0 || speed == 7466,
        _ => false,
    }
}

impl Module {
    /// The speed it was sold for, from its maker's name for it: Windows does not give it while
    /// the memory runs slower. `None` rather than a doubt.
    pub fn sold_for(&self) -> Option<u32> {
        let part = self.part.trim().to_ascii_uppercase();
        let found = by_maker(&part).or_else(|| {
            // Corsair, G.Skill, TeamGroup, ADATA…: written in full.
            let mut full = numbers(&part)
                .filter(|(_, text)| text.len() == 4)
                .filter_map(|(_, text)| text.parse().ok())
                .filter(|speed| is_sold(self.ddr, *speed));
            let only = full.next()?;
            full.all(|other| other == only).then_some(only)
        });
        // It never does better than it announces when it announces more.
        found
            .filter(|speed| is_sold(self.ddr, *speed))
            .max(self.announced.filter(|_| found.is_some()))
    }

    /// What it runs at: some PCs give half of it, as makers used to count.
    pub fn runs_at(&self) -> Option<u32> {
        let running = self.running?;
        let slowest = match self.ddr {
            4 => 1600,
            5 => 3200,
            _ => 0,
        };
        let halved = running < slowest || self.sold_for().is_some_and(|sold| sold.abs_diff(running * 2) <= 2);
        Some(if halved { running * 2 } else { running })
    }
}

/// Kingston and Crucial, who only write the first digits.
fn by_maker(part: &str) -> Option<u32> {
    let hundreds = |text: &str| {
        let short: u32 = text.parse().ok()?;
        Some(match short {
            21 => 2133,
            26 => 2666,
            29 => 2933,
            37 => 3733,
            42 => 4266,
            short => short * 100,
        })
    };
    let after = |start: &str, skip: usize| part.strip_prefix(start)?.get(skip..skip + 2);
    // KF432C16BB, KF560C36BBE, HX432C16FB3: the kind of memory, then the speed.
    for start in ["KF4", "KF5", "HX4"] {
        if let Some(speed) = after(start, 0) {
            return hundreds(speed);
        }
    }
    if let Some(speed) = after("KVR", 0) {
        return hundreds(speed);
    }
    // BL8G36C16U4B, CP16G60C36U5B, CT16G48C40U5, CT8G4DFS832A.
    if ["BL", "CP", "CT"].iter().any(|start| part.starts_with(start)) {
        let gigas = part.find('G')?;
        let rest = &part[gigas + 1..];
        if let Some(speed) = rest.get(..2).filter(|_| rest.get(2..3) == Some("C")) {
            return hundreds(speed);
        }
        return numbers(rest).find_map(|(_, text)| match text {
            "8213" | "821" => Some(2133),
            "824" => Some(2400),
            "8266" | "826" => Some(2666),
            "832" => Some(3200),
            _ => None,
        });
    }
    None
}

fn numbers(text: &str) -> impl Iterator<Item = (usize, &str)> {
    text.split(|letter: char| !letter.is_ascii_digit())
        .filter(|digits| !digits.is_empty())
        .enumerate()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn module(ddr: u8, part: &str) -> Module {
        Module {
            ddr,
            part: part.to_owned(),
            ..Module::default()
        }
    }

    #[test]
    fn the_speed_it_was_sold_for_is_in_its_name() {
        for (ddr, part, speed) in [
            (4, "CMK32GX4M2D3600C18", 3600),
            (4, "CMK32GX4M2Z3200C16W", 3200),
            (4, "CMK16GX4M2B3000C15", 3000),
            (5, "CMP32GX5M2B6000Z30", 6000),
            (5, "CMP32GX5M2X7200C34", 7200),
            (4, "F4-3600C16-8GTZNC", 3600),
            (5, "F5-6000J3038F16G", 6000),
            (4, "KF432C16BB12AK2/32", 3200),
            (4, "KF436C18BBK2/16", 3600),
            (5, "KF560C36BBE2AK2-32", 6000),
            (4, "HX426C16FB3/8", 2666),
            (5, "KVR56U46BD8-32", 5600),
            (4, "BL8G36C16U4B.M8FE1", 3600),
            (5, "CP16G60C36U5B.M8D1", 6000),
            (5, "CT16G48C40U5.M8A1", 4800),
            (4, "CT8G4DFS832A.C8FE", 3200),
            (4, "CT8G4DFS824A.C8FBR1", 2400),
            (4, "TEAMGROUP-UD4-3200", 3200),
            (5, "UD5-6000", 6000),
            (4, "AX4U32008G16A-SB10", 0),
        ] {
            assert_eq!(module(ddr, part).sold_for(), (speed != 0).then_some(speed), "{part}");
        }
    }

    #[test]
    fn a_doubt_is_no_speed() {
        for (ddr, part) in [
            (4, ""),
            (4, "M378A1K43CB2-CRC"),
            (5, "HMCG66AGBUA084N"),
            // Two speeds, or one this kind of memory never had.
            (4, "X3200Y3600"),
            (5, "CMK16GX4M2B3200C16"),
            (3, "CMZ8GX3M2A1600C9"),
            (4, "É3"),
            (4, "CTÉ"),
        ] {
            assert_eq!(module(ddr, part).sold_for(), None, "{part}");
        }
    }

    #[test]
    fn half_speeds_are_understood() {
        let at = |part: &str, running| {
            Module {
                running: Some(running),
                ..module(4, part)
            }
            .runs_at()
        };
        assert_eq!(at("CMK32GX4M2D3600C18", 1800), Some(3600));
        assert_eq!(at("CMK32GX4M2D3600C18", 2133), Some(2133));
        assert_eq!(at("", 1067), Some(2134));
        assert_eq!(at("", 3200), Some(3200));
    }
}
