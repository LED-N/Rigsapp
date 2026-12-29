//! Reads the outlines of the drawings (`M`, `L`, `H`, `V`, `C` and `Z`, absolute): shared by the
//! window and `build_drawings.rs`.

/// The points written in a row of numbers.
fn pairs(numbers: &[f32]) -> impl Iterator<Item = (f32, f32)> + '_ {
    numbers
        .chunks(2)
        .filter_map(|p| <[f32; 2]>::try_from(p).ok())
        .map(|[x, y]| (x, y))
}

/// The corners of a path, its curves cut in short lines.
pub fn points(path: &str) -> Vec<(f32, f32)> {
    let mut points: Vec<(f32, f32)> = Vec::new();
    let mut rest = path;
    while let Some(command) = rest.chars().next() {
        rest = &rest[command.len_utf8()..];
        let end = rest.find(|c: char| c.is_ascii_alphabetic()).unwrap_or(rest.len());
        let numbers: Vec<f32> = rest[..end]
            .split([' ', ','])
            .filter_map(|number| number.parse().ok())
            .collect();
        rest = &rest[end..];
        let last = points.last().copied().unwrap_or_default();
        match command {
            'M' | 'L' => points.extend(pairs(&numbers)),
            'H' => points.extend(numbers.iter().map(|x| (*x, last.1))),
            'V' => points.extend(numbers.iter().map(|y| (last.0, *y))),
            'C' => {
                let mut from = last;
                for c in numbers.chunks(6).filter_map(|c| <[f32; 6]>::try_from(c).ok()) {
                    for step in 1..=8u8 {
                        let t = f32::from(step) / 8.0;
                        let u = 1.0 - t;
                        let mix = |a: f32, b: f32, c: f32, d: f32| {
                            u * u * u * a + 3.0 * u * u * t * b + 3.0 * u * t * t * c + t * t * t * d
                        };
                        points.push((mix(from.0, c[0], c[2], c[4]), mix(from.1, c[1], c[3], c[5])));
                    }
                    from = (c[4], c[5]);
                }
            }
            _ => {}
        }
    }
    points
}
