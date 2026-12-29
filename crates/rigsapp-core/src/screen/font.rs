//! The letters of a keyboard's small screen, drawn for Rigsapp: 5 points wide at most and 7
//! high, two more above for the accents of capitals and two below for "g" or "ç".
//!
//! One character of the strings below is one row of 5 points, as a digit in base 32
//! (`0`-`9`, then `a`-`v`), the leftmost point first: `h` is 17, `#...#`.

/// Rows above a capital, for its accent.
pub const ABOVE: usize = 2;
/// Rows of a glyph: [`ABOVE`], 7, and 2 below the line.
pub const ROWS: usize = ABOVE + 7 + 2;
const SPACE: usize = 3;
const DIGIT: usize = 5;

/// A character ready to draw: its rows, the leftmost point in bit `width - 1`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Glyph {
    pub width: usize,
    pub rows: [u8; ROWS],
}

#[rustfmt::skip]
const PLAIN: &[(char, &str)] = &[
    ('0', "ehhhhhe"), ('1', "4c4444e"), ('2', "eh1248v"), ('3', "v2421he"), ('4', "26aiv22"),
    ('5', "vgu11he"), ('6', "68guhhe"), ('7', "v124888"), ('8', "ehhehhe"), ('9', "ehhf12c"),
    ('A', "ehhvhhh"), ('B', "uhhuhhu"), ('C', "ehggghe"), ('D', "sihhhis"), ('E', "vgguggv"),
    ('F', "vgguggg"), ('G', "ehgnhhf"), ('H', "hhhvhhh"), ('I', "e44444e"), ('J', "72222ic"),
    ('K', "hikokih"), ('L', "ggggggv"), ('M', "hrllhhh"), ('N', "hhpljhh"), ('O', "ehhhhhe"),
    ('P', "uhhuggg"), ('Q', "ehhhlid"), ('R', "uhhukih"), ('S', "fgge11u"), ('T', "v444444"),
    ('U', "hhhhhhe"), ('V', "hhhhha4"), ('W', "hhhllla"), ('X', "hha4ahh"), ('Y', "hhha444"),
    ('Z', "v1248gv"),
    ('a', "00e1fhf"), ('b', "ggmphhu"), ('c', "00egghe"), ('d', "11djhhf"), ('e', "00ehvge"),
    ('f', "698s888"), ('g', "00fhhhf1e"), ('h', "ggmphhh"), ('i', "40c444e"), ('j', "2062222ic"),
    ('k', "ggikoki"), ('l', "c44444e"), ('m', "00qllhh"), ('n', "00mphhh"), ('o', "00ehhhe"),
    ('p', "00uhhhugg"), ('q', "00fhhhf11"), ('r', "00mpggg"), ('s', "00fge1u"), ('t', "88s8896"),
    ('u', "00hhhjd"), ('v', "00hhha4"), ('w', "00hhlla"), ('x', "00ha4ah"), ('y', "00hhhhf1e"),
    ('z', "00v248v"), ('ı', "00c444e"),
    ('!', "4444404"), ('"', "aaa0000"), ('#', "aavavaa"), ('$', "4fke5u4"), ('%', "op248j3"),
    ('&', "cik8lid"), ('\'', "4480000"), ('(', "2488842"), (')', "8422248"), ('*', "04lel40"),
    ('+', "044v440"), (',', "0000c48"), ('-', "000e000"), ('.', "00000cc"), ('/', "01248g0"),
    (':', "0cc0cc0"), (';', "0cc0c48"), ('<', "248g842"), ('=', "00v0v00"), ('>', "8421248"),
    ('?', "eh12404"), ('@', "eh1dlle"), ('[', "e88888e"), ('\\', "0g84210"), (']', "e22222e"),
    ('^', "4ah0000"), ('_', "000000v"), ('`', "8420000"), ('{', "2448442"), ('|', "4444444"),
    ('}', "8442448"), ('~', "008l200"), ('°', "ciic000"), ('€', "69s8s96"), ('…', "000000l"),
    ('«', "05aka50"), ('»', "0ka5ak0"), ('·', "000c000"), ('œ', "00almkb"), ('æ', "00q5fkf"),
    ('Œ', "fkknkkf"), ('Æ', "fkkukkn"), ('ß', "ciikhhm"),
];

/// Accented letters: the letter, and the accent's two rows.
#[rustfmt::skip]
const ACCENTED: &[(&str, &str)] = &[
    ("áéíóúýÁÉÍÓÚÝ", "24"), ("àèìòùÀÈÌÒÙ", "84"), ("âêîôûÂÊÎÔÛ", "4a"), ("äëïöüÿÄËÏÖÜŸ", "a0"),
    ("ãñõÃÑÕ", "di"), ("åÅ", "44"),
];

/// The letter under an accent.
fn letter_of(accented: char) -> Option<char> {
    const LETTERS: &[(char, &str)] = &[
        ('a', "áàâäãå"),
        ('e', "éèêë"),
        ('ı', "íìîï"),
        ('o', "óòôöõ"),
        ('u', "úùûü"),
        ('y', "ýÿ"),
        ('n', "ñ"),
        ('A', "ÁÀÂÄÃÅ"),
        ('E', "ÉÈÊË"),
        ('I', "ÍÌÎÏ"),
        ('O', "ÓÒÔÖÕ"),
        ('U', "ÚÙÛÜ"),
        ('Y', "ÝŸ"),
        ('N', "Ñ"),
    ];
    LETTERS
        .iter()
        .find(|(_, accented_forms)| accented_forms.contains(accented))
        .map(|&(letter, _)| letter)
}

fn row(digit: u8) -> u8 {
    char::from(digit).to_digit(32).unwrap_or(0) as u8
}

/// How `c` is drawn; a character this font does not have is a `?`.
pub fn glyph(c: char) -> Glyph {
    let c = match c {
        '’' | '‘' | 'ʼ' => '\'',
        '“' | '”' => '"',
        '–' | '—' | '\u{2011}' => '-',
        '\u{A0}' | '\u{202F}' | '\t' => ' ',
        other => other,
    };
    if c == ' ' {
        return Glyph {
            width: SPACE,
            rows: [0; ROWS],
        };
    }
    let mut rows = [0; ROWS];
    let mut draw = |from: usize, art: &str| {
        for (to, digit) in rows[from..].iter_mut().zip(art.bytes()) {
            *to |= row(digit);
        }
    };
    if let Some(&(_, art)) = PLAIN.iter().find(|(plain, _)| *plain == c) {
        draw(ABOVE, art);
    } else if let (Some(letter), Some(&(_, accent))) =
        (letter_of(c), ACCENTED.iter().find(|(letters, _)| letters.contains(c)))
    {
        let art = PLAIN
            .iter()
            .find(|(plain, _)| *plain == letter)
            .map_or("", |&(_, art)| art);
        draw(ABOVE, art);
        // Over a capital, or in the two rows a small letter leaves free.
        draw(if letter.is_uppercase() { 0 } else { ABOVE }, accent);
    } else if matches!(c, 'ç' | 'Ç') {
        draw(ABOVE, if c == 'ç' { "00egghe48" } else { "ehggghe48" });
    } else {
        return glyph('?');
    }
    // Digits keep their width: a clock does not move about.
    if c.is_ascii_digit() {
        return Glyph { width: DIGIT, rows };
    }
    let used = rows.iter().fold(0, |used, row| used | row);
    let right = used.trailing_zeros() as usize;
    let width = 8 - used.leading_zeros() as usize - right;
    Glyph {
        width,
        rows: rows.map(|row| row >> right),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_glyph_is_well_formed() {
        for &(c, art) in PLAIN {
            assert!(matches!(art.len(), 7 | 9), "{c}");
            assert!(art.bytes().all(|digit| char::from(digit).is_digit(32)), "{c}");
            let glyph = glyph(c);
            assert!((1..=5).contains(&glyph.width), "{c}");
        }
        for (letters, _) in ACCENTED {
            for c in letters.chars() {
                assert_ne!(glyph(c), glyph('?'), "{c}");
                assert_ne!(Some(glyph(c)), letter_of(c).map(glyph), "{c}");
            }
        }
        assert_eq!(glyph('語'), glyph('?'));
        assert_eq!((glyph('1').width, glyph('i').width, glyph(' ').width), (5, 3, 3));
    }
}
