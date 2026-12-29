//! The preview's pictures, without I/O: which of the camera's formats to film in, and turning a
//! picture into what the window draws.

/// Wide enough for the page's preview.
const WIDTH: u32 = 640;

/// A picture: red, green, blue and an opaque alpha, line by line from the top, mirrored as in a
/// mirror (what people expect of themselves on a screen; programs that film get it straight).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// What a camera can film in.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Format {
    pub width: u32,
    pub height: u32,
    pub per_second: u32,
}

/// The place in `formats` of the smallest one that fills the preview, in the widescreen shape
/// if there is one, fast enough not to jerk and no faster than useful.
pub fn best_format(formats: &[Format]) -> Option<usize> {
    let cost = |format: &Format| {
        let wide = format.width * 9 == format.height * 16;
        (
            !(15..=30).contains(&format.per_second),
            format.width < WIDTH,
            !wide,
            format.width.abs_diff(WIDTH),
            format.per_second.abs_diff(30),
        )
    };
    formats
        .iter()
        .enumerate()
        .filter(|(_, format)| format.width > 0 && format.height > 0)
        .min_by_key(|(_, format)| cost(format))
        .map(|(index, _)| index)
}

/// Whether two device paths are the same camera: each interface class it is in gives it a path
/// that differs only by the class at the end.
pub fn same_camera(one: &str, other: &str) -> bool {
    let device = |path: &str| path.rfind("#{").map(|end| path[..end].to_ascii_lowercase());
    device(one).is_some_and(|device_one| Some(device_one) == device(other))
}

/// Turns a picture of blue, green, red and unused bytes into a [`Frame`], one pixel in two (or
/// three…) when it is much wider than the preview. `line` gives the line `y` from the top.
pub fn to_rgba<'a>(width: u32, height: u32, line: impl Fn(usize) -> &'a [u8]) -> Frame {
    let every = (width / WIDTH).max(1) as usize;
    let (columns, lines) = (width as usize / every, height as usize / every);
    let mut rgba = Vec::with_capacity(columns * lines * 4);
    for y in 0..lines {
        let source = line(y * every);
        for x in (0..columns).rev() {
            let at = x * every * 4;
            rgba.extend([source[at + 2], source[at + 1], source[at], 0xFF]);
        }
    }
    Frame {
        width: columns as u32,
        height: lines as u32,
        rgba,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn films_in_the_smallest_format_that_fills_the_preview() {
        let format = |width, height, per_second| Format {
            width,
            height,
            per_second,
        };
        let brio = [
            format(1920, 1080, 30),
            format(640, 480, 30),
            format(320, 180, 30),
            format(640, 360, 5),
            format(640, 360, 24),
            format(640, 360, 30),
            format(0, 0, 0),
        ];
        assert_eq!(best_format(&brio), Some(5));
        assert_eq!(best_format(&brio[..3]), Some(0));
        assert_eq!(best_format(&brio[1..3]), Some(0));
        // Better a slow picture than none.
        assert_eq!(best_format(&brio[3..4]), Some(0));
        assert_eq!(best_format(&brio[6..]), None);
    }

    #[test]
    fn pictures_are_mirrored_and_reduced() {
        // Blue, green, red, unused.
        let lines = [[1, 2, 3, 0, 4, 5, 6, 0], [7, 8, 9, 0, 10, 11, 12, 0]];
        let frame = to_rgba(2, 2, |y| &lines[y]);
        assert_eq!((frame.width, frame.height), (2, 2));
        assert_eq!(frame.rgba, [6, 5, 4, 255, 3, 2, 1, 255, 12, 11, 10, 255, 9, 8, 7, 255]);
        let full = vec![0u8; 1920 * 4];
        let frame = to_rgba(1920, 1080, |_| &full);
        assert_eq!((frame.width, frame.height, frame.rgba.len()), (640, 360, 640 * 360 * 4));
    }

    #[test]
    fn a_camera_is_the_same_in_each_interface_class() {
        let camera = r"\\?\usb#vid_046d&pid_0942&mi_00#6&1&0&0000#{e5323777-f976-4f5b-9b55-b94699c46e44}\global";
        let filming = r"\\?\USB#VID_046D&PID_0942&MI_00#6&1&0&0000#{65e8773d-8f56-11d0-a3b9-00a0c9223196}\global";
        assert!(same_camera(camera, filming));
        assert!(!same_camera(camera, &filming.replace("0942", "0943")));
        assert!(!same_camera("", ""));
    }
}
