//! Simulated PCs: to show what the advice looks like without the real parts, and for the tests.

use super::memory::Module;
use super::{Card, InGame, Pc, Power};

fn modules(count: usize, ddr: u8, gigas: u32, part: &str, running: u32) -> Vec<Module> {
    vec![
        Module {
            ddr,
            mib: gigas * 1024,
            part: part.to_owned(),
            announced: Some(running),
            running: Some(running),
        };
        count
    ]
}

fn card(name: &str, power: Option<(u32, u32, u32)>, reach: Option<(i32, i32)>) -> Vec<Card> {
    vec![Card {
        name: name.to_owned(),
        power: power.map(|(least, usual, most)| Power { least, usual, most }),
        core: reach.map(|(core, _)| (-core, core)),
        memory: reach.map(|(_, memory)| (-memory, memory)),
    }]
}

fn game(card_busy: u32, card_c: f32, processor_c: f32) -> InGame {
    InGame {
        card_busy: Some(card_busy),
        card_c: Some(card_c),
        processor_c: Some(processor_c),
    }
}

/// A name for each, and the PC.
pub fn all() -> Vec<(&'static str, Pc)> {
    let pc = |processor: &str, board: &str| Pc {
        processor: processor.to_owned(),
        board: board.to_owned(),
        laptop: Some(false),
        ..Pc::default()
    };
    vec![
        (
            "older-intel",
            Pc {
                cards: card("NVIDIA GeForce RTX 3070", Some((100, 220, 240)), Some((1000, 6000))),
                memory: modules(2, 4, 16, "CMK32GX4M2E3200C16", 2133),
                ..pc("Intel(R) Core(TM) i7-9700K CPU @ 3.60GHz", "PRIME Z390-A")
            },
        ),
        (
            "recent-amd",
            Pc {
                cards: card("AMD Radeon RX 9070 XT", None, None),
                memory: modules(2, 5, 16, "F5-6000J3038F16G", 4800),
                supply: Some(850),
                in_game: game(97, 62.0, 71.0),
                ..pc("AMD Ryzen 7 9800X3D 8-Core Processor", "B850 GAMING WIFI6")
            },
        ),
        (
            "recent-intel",
            Pc {
                cards: card("NVIDIA GeForce RTX 5080", Some((250, 360, 400)), Some((1000, 6000))),
                memory: modules(2, 5, 16, "CMK32GX5M2B6000C36", 6000),
                supply: Some(1000),
                in_game: game(98, 64.0, 82.0),
                ..pc("Intel(R) Core(TM) i9-14900K", "ROG STRIX Z790-E GAMING WIFI")
            },
        ),
        (
            "hot-card",
            Pc {
                cards: card("NVIDIA GeForce RTX 3080", Some((100, 320, 370)), Some((1000, 6000))),
                memory: modules(4, 4, 8, "F4-3600C16-8GTZNC", 3600),
                supply: Some(750),
                in_game: game(99, 86.0, 78.0),
                ..pc("AMD Ryzen 7 5800X3D 8-Core Processor", "B450 TOMAHAWK MAX")
            },
        ),
        (
            "small-supply",
            Pc {
                cards: card(
                    "NVIDIA GeForce RTX 4070 SUPER",
                    Some((100, 220, 240)),
                    Some((1000, 6000)),
                ),
                memory: modules(1, 4, 16, "KF432C16BB1/16", 2667),
                supply: Some(450),
                in_game: game(96, 68.0, 66.0),
                ..pc("12th Gen Intel(R) Core(TM) i5-12400F", "PRIME H610M-K D4")
            },
        ),
        (
            "card-that-waits",
            Pc {
                cards: card("NVIDIA GeForce RTX 5070 Ti", Some((250, 300, 350)), Some((1000, 6000))),
                memory: modules(2, 4, 8, "CMK16GX4M2B3000C15", 2133),
                supply: Some(750),
                in_game: game(61, 55.0, 70.0),
                ..pc("AMD Ryzen 5 2600 Six-Core Processor", "B450M DS3H")
            },
        ),
        (
            "intel-arc",
            Pc {
                cards: card("Intel(R) Arc(TM) B580 Graphics", None, None),
                memory: modules(2, 5, 16, "CP16G60C36U5B.M8D1", 5600),
                supply: Some(750),
                in_game: game(97, 65.0, 60.0),
                ..pc("Intel(R) Core(TM) Ultra 5 245K", "Z890 AORUS ELITE")
            },
        ),
        (
            "laptop",
            Pc {
                laptop: Some(true),
                cards: card("NVIDIA GeForce RTX 4060 Laptop GPU", None, None),
                memory: modules(2, 5, 8, "HMCG66AGBSA092N", 4800),
                ..pc("13th Gen Intel(R) Core(TM) i7-13700H", "")
            },
        ),
        (
            "not-known",
            Pc {
                laptop: None,
                cards: card("NVIDIA GeForce RTX 6080", None, None),
                memory: modules(2, 5, 16, "", 5600),
                ..pc("AMD Ryzen 9 10950X 24-Core Processor", "X970 CARBON")
            },
        ),
    ]
}
