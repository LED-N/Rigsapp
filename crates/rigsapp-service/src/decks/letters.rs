//! The letters on the keys, in Windows' own font.

use rigsapp_core::decks::face::Writer;

#[cfg(windows)]
mod win32;

pub fn writer() -> Box<dyn Writer> {
    #[cfg(windows)]
    match win32::Letters::new() {
        Ok(letters) => return Box::new(letters),
        Err(error) => crate::log::line(format_args!("Decks: nothing can be written on the keys ({error}).")),
    }
    Box::new(Blocks)
}

/// A bar where the text would be: elsewhere than on Windows, and in the tests.
pub struct Blocks;

impl Writer for Blocks {
    fn write(&mut self, text: &str, height: usize, width: usize, _: usize) -> rigsapp_core::decks::face::Shape {
        let width = (text.chars().count() * height / 2).min(width);
        rigsapp_core::decks::face::Shape {
            width,
            height,
            covered: vec![255; width * height],
        }
    }
}
