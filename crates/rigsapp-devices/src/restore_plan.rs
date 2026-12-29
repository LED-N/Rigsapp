//! What putting a backup back would change in a device that keeps its settings: shown before
//! anything is written.

use rigsapp_hid::small_makers::Image;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RestorePlan {
    pub model: String,
    /// The settings that differ and have a name: which one, as it is, as in the backup.
    pub settings: Vec<(String, String, String)>,
    /// Every place of the memory that differs, and how many of its bytes do.
    pub places: Vec<(u32, usize)>,
}

impl RestorePlan {
    pub(crate) fn new(model: String, now: &Image, wanted: &Image) -> Self {
        let places = wanted
            .pieces
            .iter()
            .filter_map(|(place, bytes)| {
                let known = now.pieces.iter().find(|(at, _)| at == place).map(|(_, known)| known);
                let differ = match known {
                    Some(known) => {
                        let common = known.iter().zip(bytes).filter(|(now, then)| now != then).count();
                        common + known.len().abs_diff(bytes.len())
                    }
                    None => bytes.len(),
                };
                (differ > 0).then_some((*place, differ))
            })
            .collect();
        Self {
            model,
            settings: Vec::new(),
            places,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tells_every_place_that_differs() {
        let image = |pieces: &[(u32, &[u8])]| Image {
            pieces: pieces.iter().map(|(place, bytes)| (*place, bytes.to_vec())).collect(),
        };
        let now = image(&[(1, &[1, 2, 3]), (2, &[4]), (3, &[5, 6])]);
        assert_eq!(RestorePlan::new("A".to_owned(), &now, &now).places, []);
        let wanted = image(&[(1, &[1, 9, 9]), (2, &[4]), (3, &[5]), (4, &[7, 8])]);
        let plan = RestorePlan::new("A".to_owned(), &now, &wanted);
        assert_eq!(plan.places, [(1, 2), (3, 1), (4, 2)]);
    }
}
