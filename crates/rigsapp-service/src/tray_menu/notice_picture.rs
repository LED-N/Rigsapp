//! The picture of a notification about a device: its drawing (or the icon of its kind) on a
//! plain grey tile, on which black and white devices both stand out, whether Windows'
//! notifications are light or dark.

use rigsapp_core::device_pictures::Picture;

use super::paint::{Area, Canvas, Colour};
use crate::icon::Image;

const TILE: Colour = [0x5C, 0x62, 0x69];
const ICON: Colour = [0xFF, 0xFF, 0xFF];
/// Parts of the side: the tile's corners, and the room around a drawing and around an icon.
const CORNER: f32 = 0.2;
const AROUND_DRAWING: f32 = 0.07;
const AROUND_ICON: f32 = 0.2;

pub fn draw(drawing: Option<&Picture>, icon: &str, side: i32) -> Image {
    let side = side.max(1);
    let whole = Area {
        x: 0,
        y: 0,
        width: side,
        height: side,
    };
    let mut canvas = Canvas::new(side, side, TILE);
    let margin = |part: f32| (side as f32 * part).round() as i32;
    if let Some(drawing) = drawing {
        let around = margin(AROUND_DRAWING);
        let place = Area {
            x: around,
            y: around,
            width: side - 2 * around,
            height: side - 2 * around,
        };
        canvas.picture(drawing, place, 1.0);
    } else {
        let around = margin(AROUND_ICON);
        canvas.icon(icon, around, around, side - 2 * around, ICON, 1.0);
    }

    // A canvas is opaque: the tile's shape, white on black, is its opacity.
    let mut shape = Canvas::new(side, side, [0; 3]);
    shape.block(whole, side as f32 * CORNER, [0xFF; 3], 1.0);
    let rgba = canvas
        .bgra
        .chunks_exact(4)
        .zip(shape.bgra.chunks_exact(4))
        .flat_map(|(colour, shape)| [colour[2], colour[1], colour[0], shape[0]])
        .collect();
    Image {
        size: side.unsigned_abs(),
        rgba,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tray_menu::icon;

    fn pixel(image: &Image, x: u32, y: u32) -> [u8; 4] {
        let at = ((y * image.size + x) * 4) as usize;
        image.rgba[at..at + 4].try_into().unwrap()
    }

    #[test]
    fn the_device_stands_in_the_middle_of_a_rounded_tile() {
        let red = Picture {
            width: 2,
            height: 1,
            rgba: [0xFF, 0, 0, 0xFF].repeat(2),
        };
        let image = draw(Some(&red), icon::MOUSE, 96);
        assert_eq!((image.size, image.rgba.len()), (96, 96 * 96 * 4));
        assert_eq!(pixel(&image, 48, 48), [0xFF, 0, 0, 0xFF]);
        assert_eq!(pixel(&image, 0, 0)[3], 0, "round corners");
        assert_eq!(pixel(&image, 48, 1)[3], 0xFF);
        assert_ne!(pixel(&image, 48, 8), [0xFF, 0, 0, 0xFF], "it keeps its shape");
    }

    #[test]
    fn a_device_without_a_drawing_has_the_icon_of_its_kind() {
        let white = |image: &Image| image.rgba.chunks_exact(4).filter(|pixel| pixel[0] > 0xE0).count();
        for kind in [
            icon::MOUSE,
            icon::KEYBOARD,
            icon::HEADSET,
            icon::CONTROLLER,
            icon::BATTERY,
        ] {
            assert!(white(&draw(None, kind, 96)) > 200);
        }
    }
}
