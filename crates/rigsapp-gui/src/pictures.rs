//! The small pictures of the pages: the icons (`Glyph` in `ui/glyph.slint`), one file each in
//! `icons/`, and Windows 11's own emojis (`Emoji` in `ui/emoji.slint`), in `emoji/`. Each is made
//! once the size it is drawn at, then only copied: the software renderer does not smooth what it
//! scales.

use std::cell::RefCell;
use std::collections::HashMap;
use std::io::Cursor;

use slint::{ComponentHandle, Image, SharedString};

use crate::app_icon::{self, Picture};
use crate::{AppWindow, Emojis, Glyphs};

// `EMOJIS` and `ICONS`: their names, in order, and what is in them (build.rs).
include!(concat!(env!("OUT_DIR"), "/pictures.rs"));

type Files = [(&'static str, &'static [u8])];
type Draw = fn(&str, u32) -> Option<Picture>;

/// Pictures kept: far more than a page shows, and those of another display's scale go.
const KEPT: usize = 256;

thread_local! {
    static PICTURES: RefCell<HashMap<(String, u32), Image>> = RefCell::default();
}

pub fn connect(window: &AppWindow) {
    window
        .global::<Emojis>()
        .on_picture(|name: SharedString, side: i32| kept("emoji", &name, side, emoji));
    connect_glyphs(&window.global());
}

pub fn connect_glyphs(glyphs: &Glyphs<'_>) {
    glyphs.on_picture(|name: SharedString, side: i32| kept("icon", &name, side, icon));
}

fn kept(family: &str, name: &str, side: i32, draw: Draw) -> Image {
    let side = side.clamp(0, 256).unsigned_abs();
    if name.is_empty() || side == 0 {
        return Image::default();
    }
    let key = (format!("{family}/{name}"), side);
    if let Some(known) = PICTURES.with_borrow(|pictures| pictures.get(&key).cloned()) {
        return known;
    }
    let drawn = draw(name, side);
    debug_assert!(drawn.is_some(), "no {family} {name}");
    let picture = drawn.map(Image::from_rgba8_premultiplied).unwrap_or_default();
    PICTURES.with_borrow_mut(|pictures| {
        if pictures.len() >= KEPT {
            pictures.clear();
        }
        pictures.insert(key, picture.clone());
    });
    picture
}

fn file(files: &'static Files, name: &str) -> Option<&'static [u8]> {
    let at = files.binary_search_by_key(&name, |(name, _)| name).ok()?;
    Some(files[at].1)
}

fn emoji(name: &str, side: u32) -> Option<Picture> {
    let mut reader = png::Decoder::new(Cursor::new(file(&EMOJIS, name)?)).read_info().ok()?;
    let mut bytes = vec![0; reader.output_buffer_size()?];
    let frame = reader.next_frame(&mut bytes).ok()?;
    let square = frame.width == frame.height && frame.color_type == png::ColorType::Rgba;
    let (pixels, _) = bytes.as_chunks::<4>();
    square.then(|| app_icon::shrink(pixels, frame.width as usize, side))
}

/// White: `Glyph` gives it its colour.
fn icon(name: &str, side: u32) -> Option<Picture> {
    let svg = std::str::from_utf8(file(&ICONS, name)?).ok()?;
    let sized = svg.replacen("<svg ", &format!("<svg width=\"{side}\" height=\"{side}\" "), 1);
    let sized = sized.replacen("currentColor", "#fff", 1);
    Image::load_from_svg_data(sized.as_bytes())
        .ok()?
        .to_rgba8_premultiplied()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_picture_is_drawn_at_its_size() {
        let every = |files: &'static Files, draw: Draw| {
            for (name, _) in files {
                let picture = draw(name, 24).unwrap_or_else(|| panic!("{name} cannot be read"));
                assert_eq!((picture.width(), picture.height()), (24, 24), "{name}");
                assert!(picture.as_slice().iter().any(|pixel| pixel.a > 200), "{name} is empty");
            }
        };
        every(&EMOJIS, emoji);
        every(&ICONS, icon);
    }

    /// A name misspelt in a page would leave a hole there, and a picture no page names would only
    /// make the program larger. The pages name them after `icon:` or `emoji:`, or on a line that
    /// ends with `// icon` or `// emoji`; the search, the copies and the settings Logitech lists name some of theirs in Rust.
    #[test]
    fn the_pages_name_every_picture_and_no_other() {
        let mut named: [Vec<String>; 2] = Default::default();
        let folder = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("ui");
        for page in std::fs::read_dir(folder).unwrap() {
            let text = std::fs::read_to_string(page.unwrap().path()).unwrap();
            for line in text.lines() {
                for (kind, names) in ["icon", "emoji"].iter().zip(&mut named) {
                    let words: Vec<&str> = line.split('"').collect();
                    let chosen = line.ends_with(&format!("// {kind}"));
                    let after = words.windows(2).step_by(2).filter(|pair| {
                        pair[0].ends_with(&format!(" {kind}: "))
                            || chosen && [": ", "? ", "[", ", "].iter().any(|end| pair[0].ends_with(end))
                    });
                    let after = after.map(|pair| pair[1].to_owned());
                    // A page may draw its own lines: not a file.
                    let after = after.filter(|name| !name.is_empty() && !name.contains(' '));
                    names.extend(after);
                }
            }
        }
        let code = [
            include_str!("search.rs"),
            include_str!("health_page.rs"),
            include_str!("logitech_page.rs"),
        ];
        let in_code = |name: &str| code.iter().any(|text| text.contains(&format!("\"{name}\"")));
        for (files, names) in [&ICONS as &Files, &EMOJIS].into_iter().zip(&named) {
            for name in names {
                assert!(known(files, name), "no picture \"{name}\"");
            }
            for (name, _) in files {
                let shown = names.iter().any(|named| named == name) || in_code(name);
                assert!(shown, "no page shows \"{name}\"");
            }
        }
    }

    fn known(files: &Files, name: &str) -> bool {
        files.binary_search_by_key(&name, |(name, _)| name).is_ok()
    }
}
