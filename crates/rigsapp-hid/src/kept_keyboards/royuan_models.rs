//! The keyboards with a RongYuan chip, by the number each gives when asked: hundreds of models of
//! dozens of brands share a few USB numbers. The list is in `royuan_models.txt`.

const LIST: &str = include_str!("royuan_models.txt");

/// Which commands a keyboard has.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dialect {
    New,
    Old,
    /// The older ones, but for the keys.
    OldLights,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Model {
    pub id: u32,
    /// Empty: a brand Rigsapp has no name for.
    pub brand: &'static str,
    pub name: &'static str,
    pub dialect: Dialect,
    /// The numbers of "one colour" and "rainbow" are swapped, as on Akko's and MonsGeek's.
    pub swapped: bool,
    /// How far its magnetic keys go, in tenths of a millimetre.
    pub travel: Option<u8>,
    pub has_rates: bool,
    pub has_side_lights: bool,
    pub is_wireless: bool,
    pub profiles: u8,
}

fn usb(line: &str) -> Option<(u16, u16)> {
    let (vendor, product) = line.strip_prefix('@')?.split_once(':')?;
    Some((
        u16::from_str_radix(vendor, 16).ok()?,
        u16::from_str_radix(product, 16).ok()?,
    ))
}

/// Every USB `(vendor, product)` of these keyboards; those of their mice, receivers and
/// bootloaders are not in the list.
pub fn usb_numbers() -> impl Iterator<Item = (u16, u16)> {
    LIST.lines().filter_map(usb)
}

fn model(line: &'static str) -> Option<Model> {
    let mut parts = line.split(';');
    let id = parts.next()?.parse().ok()?;
    let (has, profiles) = parts.next()?.split_once('p')?;
    let digits = has.trim_start_matches(|letter: char| !letter.is_ascii_digit());
    let digits: String = digits.chars().take_while(char::is_ascii_digit).collect();
    Some(Model {
        id,
        brand: parts.next()?,
        name: parts.next()?,
        dialect: match has.chars().next()? {
            'n' => Dialect::New,
            'o' => Dialect::Old,
            _ => Dialect::OldLights,
        },
        swapped: has.contains('s'),
        travel: has.contains('m').then(|| digits.parse().unwrap_or(33)),
        has_rates: has.contains('r'),
        has_side_lights: has.contains('d'),
        is_wireless: has.contains('w'),
        profiles: profiles.parse().ok()?,
    })
}

/// The keyboard with this USB number that says it is `id`.
pub fn find(numbers: (u16, u16), id: u32) -> Option<Model> {
    LIST.lines()
        .skip_while(|line| usb(line) != Some(numbers))
        .skip(1)
        .take_while(|line| !line.starts_with('@'))
        .filter_map(model)
        .find(|model| model.id == id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_line_is_understood() {
        let lines: Vec<&str> = LIST.lines().filter(|line| !line.starts_with(['#', '@'])).collect();
        assert_eq!(lines.len(), 947);
        for line in lines {
            let model = model(line).unwrap_or_else(|| panic!("{line}"));
            assert!((1..=4).contains(&model.profiles), "{line}");
            assert!(model.travel.is_none_or(|travel| (33..=40).contains(&travel)), "{line}");
            assert!(!model.name.is_empty(), "{line}");
        }
        assert_eq!(usb_numbers().count(), 64);
        // A mouse, a receiver, two bootloaders.
        for product in [0x402A, 0x5007, 0x5038, 0x502A, 0x5047] {
            assert!(
                !usb_numbers().any(|numbers| numbers == (0x3151, product)),
                "{product:04X}"
            );
        }
    }

    #[test]
    fn a_number_says_which_keyboard_it_is() {
        let monsgeek = find((0x3151, 0x5030), 2949).unwrap();
        assert_eq!((monsgeek.brand, monsgeek.name), ("MonsGeek", "M1 V5 TMR"));
        assert_eq!(
            (monsgeek.dialect, monsgeek.swapped, monsgeek.travel),
            (Dialect::New, true, Some(33))
        );
        assert!(monsgeek.has_rates && monsgeek.is_wireless);
        let strike = find((0x0DB0, 0x32C0), 3409).unwrap();
        assert_eq!((strike.brand, strike.name), ("MSI", "STRIKE 700 HE"));
        let k85 = find((0x3151, 0x502D), 1466).unwrap();
        assert_eq!((k85.dialect, k85.swapped), (Dialect::Old, false));
        assert_eq!(find((0x3151, 0x502D), 2949), None);
    }
}
