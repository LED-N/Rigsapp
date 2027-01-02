//! What a motherboard's chipset lets be tuned, from the board's name.

use super::processors::Processor;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Chipset {
    pub name: &'static str,
    pub processor: bool,
    /// Memory faster than what the processor is officially sold for.
    pub memory: bool,
}

/// Name, processor, memory. Intel opened memory on the B and H series from B560 and H570 on.
const CHIPSETS: &[(&str, bool, bool)] = &[
    // AMD, AM4.
    ("X570", true, true),
    ("X470", true, true),
    ("X370", true, true),
    ("B550", true, true),
    ("B450", true, true),
    ("B350", true, true),
    ("A520", false, true),
    ("A320", false, true),
    // AMD, AM5.
    ("X870", true, true),
    ("X670", true, true),
    ("B850", true, true),
    ("B650", true, true),
    ("B840", false, true),
    ("A620", false, true),
    // Intel.
    ("Z890", true, true),
    ("W880", false, true),
    ("Q870", false, false),
    ("B860", false, true),
    ("H810", false, false),
    ("Z790", true, true),
    ("H770", false, true),
    ("B760", false, true),
    ("Z690", true, true),
    ("Q670", false, false),
    ("H670", false, true),
    ("B660", false, true),
    ("H610", false, false),
    ("Z590", true, true),
    ("H570", false, true),
    ("B560", false, true),
    ("H510", false, false),
    ("Z490", true, true),
    ("H470", false, false),
    ("B460", false, false),
    ("H410", false, false),
    ("Z390", true, true),
    ("B365", false, false),
    ("Z370", true, true),
    ("H370", false, false),
    ("B360", false, false),
    ("H310", false, false),
    ("Z270", true, true),
    ("H270", false, false),
    ("B250", false, false),
    ("Z170", true, true),
    ("H170", false, false),
    ("B150", false, false),
    ("H110", false, false),
];

/// `None`: the name does not say it (most ready-made PCs).
pub fn chipset(board: &str) -> Option<Chipset> {
    let board = board.to_ascii_uppercase();
    CHIPSETS.iter().find_map(|&(name, processor, memory)| {
        let at = board.find(name)?;
        // "B650M" and "ROG STRIX Z790-E", not "1B6501".
        let alone = |near: Option<char>| near.is_none_or(|near| !near.is_ascii_digit());
        let whole = alone(board[..at].chars().next_back()) && alone(board[at + name.len()..].chars().next());
        whole.then_some(Chipset {
            name,
            processor,
            memory,
        })
    })
}

/// Whether memory may go past the processor's official speed on this board; `None`: not known.
pub fn frees_memory(board: &str, processor: Option<&Processor>) -> Option<bool> {
    let chipset = chipset(board)?;
    // On these two, only with a Core i5 or better.
    let small = processor.is_some_and(|processor| processor.tier < 5);
    Some(chipset.memory && !(small && matches!(chipset.name, "B560" | "H570")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_chipset_is_found_in_the_names_makers_give() {
        for (board, name, processor, memory) in [
            ("Z370 GAMING PRO CARBON (MS-7B45)", "Z370", true, true),
            ("A620M GAMING X", "A620", false, true),
            ("ROG STRIX B650E-F GAMING WIFI", "B650", true, true),
            ("PRIME H610M-K D4", "H610", false, false),
            ("X870E Taichi", "X870", true, true),
            ("b460m pro4", "B460", false, false),
        ] {
            let found = chipset(board).unwrap();
            assert_eq!(
                (found.name, found.processor, found.memory),
                (name, processor, memory),
                "{board}"
            );
        }
        for board in ["", "0KJG5X", "8B3E", "LNVNB161216", "1B6501"] {
            assert_eq!(chipset(board), None, "{board}");
        }
    }
}
