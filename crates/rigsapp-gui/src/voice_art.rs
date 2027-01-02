//! What the microphone page draws of a voice: the sheet of lines that goes through the microphone,
//! ragged before it and clean after (`VoiceStage`), the line of each voice of the voice changer,
//! and the shape of a sound of the soundboard.

use std::fmt::Write as _;
use std::fs::File;
use std::io::{Read as _, Seek as _, SeekFrom};
use std::path::Path;

use slint::{ComponentHandle, Image, Rgba8Pixel, SharedPixelBuffer};

use crate::{AppWindow, Drawings};

const LINES: usize = 18;
/// The pixels of the sheet's own measures in one pixel of the window.
const UNIT: f32 = 1.15;
/// Between two points of a line, in the sheet's own measures.
const STEP: f32 = 5.0;
const THICK: f32 = 1.5;
const BEFORE: [f32; 3] = [190.0, 198.0, 208.0];
const AFTER: [[f32; 3]; 3] = [[238.0, 222.0, 100.0], [200.0, 230.0, 108.0], [140.0, 228.0, 124.0]];

/// The sheet: when it is, in seconds, how loud the voice is before and after the microphone's
/// effects (0 to 1), where the microphone is, in pixels.
struct Voice {
    time: f32,
    heard: f32,
    sent: f32,
    centre: f32,
    /// How many pixels of the picture make one of the window.
    scale: f32,
}

impl Voice {
    /// How far under the middle this line is at `x`, in pixels of the picture.
    fn height(&self, line: usize, x: f32) -> f32 {
        let (t, l) = (self.time, line as f32);
        let u = l / (LINES - 1) as f32;
        let after = 1.0 / (1.0 + (-(x - self.centre / self.scale * UNIT) / 90.0 * 2.4).exp());
        let swell = (x * 0.021 - t * 5.0 + u * 2.2).sin() * (x * 0.0047 + t * 0.8 + u * 0.7).sin();
        let rough = ((x * 1.93 + l * 3.0 + t * 31.0).sin() + (x * 0.71 - t * 23.0 + l).sin()) * 0.5;
        let talk = |level: f32| 0.16 + 0.84 * level;
        let loud = talk(self.heard) * 80.0 * (1.0 - after) + talk(self.sent) * 160.0 * after;
        let teeth = rough * 54.0 * ((1.0 - after) * self.heard + after * 0.15 * self.sent);
        ((u - 0.5) * 46.0 + swell * loud * (0.35 + 0.65 * u) + teeth) / UNIT * self.scale
    }

    /// The colour of every line at this column, and how strong the whole is there.
    fn light(&self, x: f32, wide: f32) -> ([f32; 3], f32) {
        let past = x - self.centre;
        if past < 0.0 {
            return (BEFORE, 0.7);
        }
        let along = (past / (wide - self.centre).max(1.0)).clamp(0.0, 1.0) * 2.0;
        let (from, part) = (along.floor().min(1.0) as usize, along - along.floor().min(1.0));
        let colour = std::array::from_fn(|at| AFTER[from][at] + (AFTER[from + 1][at] - AFTER[from][at]) * part);
        (colour, 1.6)
    }

    fn picture(&self, width: u32, height: u32) -> SharedPixelBuffer<Rgba8Pixel> {
        let mut picture = SharedPixelBuffer::<Rgba8Pixel>::new(width, height);
        let pixels = picture.make_mut_slice();
        let middle = height as f32 / 2.0;
        let (step, thick) = (STEP / UNIT * self.scale, THICK * self.scale);
        let lights: Vec<_> = (0..width).map(|x| self.light(x as f32, width as f32)).collect();
        for line in 0..LINES {
            let u = line as f32 / (LINES - 1) as f32;
            let strong = 0.1 + 0.42 * u * u;
            let at = |point: f32| middle + self.height(line, point * STEP);
            let (mut from, mut to) = (at(0.0), at(1.0));
            let mut point = 0.0;
            let mut last = from;
            for x in 0..width {
                let place = (x as f32 + 1.0) / step;
                while place > point + 1.0 {
                    point += 1.0;
                    (from, to) = (to, at(point + 1.0));
                }
                let next = from + (to - from) * (place - point);
                let (top, foot) = (last.min(next) - thick / 2.0, last.max(next) + thick / 2.0);
                let (colour, much) = lights[x as usize];
                // A steep line covers more of the column than it is thick.
                let light = (strong * much).min(1.0) * (thick / (foot - top)).max(0.7);
                for y in top.floor().max(0.0) as u32..(foot.ceil().max(0.0) as u32).min(height) {
                    let covered = (foot.min(y as f32 + 1.0) - top.max(y as f32)).clamp(0.0, 1.0) * light;
                    let pixel = &mut pixels[(y * width + x) as usize];
                    let under = 1.0 - covered;
                    let mixed = |new: f32, old: u8| (new * covered + f32::from(old) * under) as u8;
                    *pixel = Rgba8Pixel {
                        r: mixed(colour[0], pixel.r),
                        g: mixed(colour[1], pixel.g),
                        b: mixed(colour[2], pixel.b),
                        a: (255.0 * covered + f32::from(pixel.a) * under).ceil() as u8,
                    };
                }
                last = next;
            }
        }
        picture
    }
}

/// A number between 0 and 1, always the same for the same `n`.
fn chance(n: f32) -> f32 {
    ((n * 12.9898).sin() * 43_758.547).rem_euclid(1.0)
}

/// How a voice of the voice changer looks, from -1 to 1; empty: the user's own.
fn voice(name: &str, x: f32, t: f32) -> f32 {
    let wave = |speed: f32, pace: f32| (x * speed + t * pace).sin();
    match name {
        "squirrel" => wave(1.7, 14.0) * 0.55,
        "helium" => wave(1.2, 12.0) * 0.5 * (1.0 + 0.4 * (t * 3.0).sin()),
        "child" | "high" => wave(0.85, 9.0) * 0.55,
        "low" => wave(0.19, 3.0) * 0.9,
        "giant" => wave(0.13, 2.0) * 0.95,
        "monster" => wave(0.24, 3.0) * 0.65 + wave(1.4, 9.0) * 0.2,
        "demon" => wave(0.2, 3.0) * 0.6 + wave(0.9, 7.0).signum() * 0.16,
        "ghost" => wave(0.4, 3.0) * 0.6 * (0.35 + 0.65 * (x * 0.09 - t).sin().abs()),
        "alien" => (x * 0.5 + t * 5.0 + 2.0 * (x * 0.16 - t * 2.0).sin()).sin() * 0.6,
        "robot" => wave(0.55, 5.0).signum() * 0.55,
        "tuned" => (wave(0.12, 1.4) * 3.0).round() / 3.0 * 0.7,
        "console" => (wave(0.3, 4.0) * 2.0).round() / 2.0 * 0.6,
        "crowd" => (wave(0.5, 6.0) + (x * 0.43 + t * 5.0 + 2.0).sin() + (x * 0.61 - t * 7.0).sin()) * 0.3,
        "radio" => wave(0.5, 6.0).clamp(-0.35, 0.35) + (chance((x * 3.0 + t * 12.0).floor()) - 0.5) * 0.3,
        "phone" => wave(0.9, 8.0).clamp(-0.4, 0.4),
        "megaphone" => (wave(0.42, 6.0) * 2.4).clamp(-0.75, 0.75),
        "underwater" => (x * 0.22 + t * 2.0 + (x * 0.05 + t).sin() * 2.0).sin() * 0.5,
        "cave" => wave(0.5, 6.0) * 0.75 * (-((x * 0.03 + t * 0.5).rem_euclid(1.0)) * 2.0).exp(),
        "cathedral" => wave(0.5, 6.0) * 0.8 * (-((x * 0.06 + t * 0.9).rem_euclid(1.0)) * 2.2).exp(),
        _ => wave(0.5, 6.0) * 0.6,
    }
}

/// Its line, 110 wide and 36 high.
fn voice_line(name: &str, time: f32) -> String {
    let mut line = String::with_capacity(900);
    for x in (0..=110_u8).step_by(2) {
        let across = f32::from(x) / 110.0;
        let ends = (across * std::f32::consts::PI).sin().max(0.0).powf(0.6);
        let y = 18.0 + voice(name, across * 64.0, time) * 17.0 * ends;
        let _ = write!(line, "{}{x} {y:.1}", if x == 0 { 'M' } else { 'L' });
    }
    line
}

/// The bars of a sound's shape.
pub const BARS: usize = 42;

/// The shape of the sound kept in this file, 42 wide and 10 high. Only a little of the file is
/// read, however long it is. `None`: it can't be read.
pub fn sound_line(file: &Path) -> Option<String> {
    const HEADER: u64 = 44;
    let mut file = File::open(file).ok()?;
    let size = file.metadata().ok()?.len().checked_sub(HEADER)?;
    let mut bytes = [0; 4096];
    let mut peaks = [0.0_f32; BARS];
    for (bar, peak) in peaks.iter_mut().enumerate() {
        let from = HEADER + size * bar as u64 / BARS as u64 / 2 * 2;
        file.seek(SeekFrom::Start(from)).ok()?;
        let read = file.read(&mut bytes).ok()?;
        let (samples, _) = bytes[..read].as_chunks::<2>();
        let total: f32 = samples
            .iter()
            .map(|sample| (f32::from(i16::from_le_bytes(*sample)) / 32_768.0).powi(2))
            .sum();
        *peak = (total / samples.len().max(1) as f32).sqrt();
    }
    let most = peaks.iter().copied().fold(0.0, f32::max);
    (most > 0.0).then(|| bars(|bar| peaks[bar] / most))
}

/// A made-up one, for the demo.
pub fn made_up_sound(which: usize) -> String {
    bars(|bar| {
        let (j, q) = (bar as f32, bar as f32 / BARS as f32);
        let height = match which % 6 {
            0 => (j * 2.1).sin() * chance(j) * (1.0 - q * 0.4),
            1 => {
                if q < 0.75 {
                    0.8
                } else {
                    0.2
                }
            }
            2 => (q * 22.0).sin() * (1.0 - q),
            3 => (-(q * 4.0).rem_euclid(1.0) * 3.0).exp(),
            4 => q * 0.9 * chance(j + 9.0) + 0.1,
            _ => {
                if (q * 50.0).sin() > 0.3 {
                    0.5
                } else {
                    0.08
                }
            }
        };
        height.abs()
    })
}

fn bars(height: impl Fn(usize) -> f32) -> String {
    let mut line = String::with_capacity(BARS * 20);
    for bar in 0..BARS {
        let half = (0.3 + 4.6 * height(bar).clamp(0.0, 1.0)).min(4.9);
        let _ = write!(line, "M{bar}.5 {:.1}V{:.1}", 5.0 - half, 5.0 + half);
    }
    line
}

pub fn connect(window: &AppWindow) {
    let drawings = window.global::<Drawings>();
    drawings.on_voice_line(|name, time| voice_line(&name, time).into());
    drawings.on_voice_sheet(|time, heard, sent, centre, scale, width, height| {
        if width < 20 || height < 10 {
            return Image::default();
        }
        let sheet = Voice {
            time,
            heard: heard.clamp(0.0, 1.0),
            sent: sent.clamp(0.0, 1.0),
            centre,
            scale: scale.clamp(0.5, 4.0),
        };
        Image::from_rgba8_premultiplied(sheet.picture(width.min(3_000) as u32, height.min(1_000) as u32))
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_louder_voice_goes_further_and_no_colour_is_stronger_than_its_opacity() {
        let rows = |level: f32| {
            let sheet = Voice {
                time: 1.0,
                heard: level,
                sent: level,
                centre: 150.0,
                scale: 1.0,
            };
            let picture = sheet.picture(300, 260);
            assert!(
                picture
                    .as_slice()
                    .iter()
                    .all(|p| p.r <= p.a && p.g <= p.a && p.b <= p.a)
            );
            let lit = |y: &usize| picture.as_slice()[y * 300..][..300].iter().any(|p| p.a > 0);
            (0..260).filter(lit).count()
        };
        assert!(rows(1.0) > 2 * rows(0.0), "{} {}", rows(1.0), rows(0.0));
    }

    #[test]
    fn every_voice_has_its_own_line() {
        let mut lines: Vec<String> = rigsapp_audio::dsp::DISGUISES
            .iter()
            .map(|name| voice_line(name, 0.3))
            .collect();
        lines.push(voice_line("", 0.3));
        lines.sort();
        lines.dedup();
        // "child" and "high" are drawn alike.
        assert_eq!(lines.len(), rigsapp_audio::dsp::DISGUISES.len());
    }

    #[test]
    fn the_shape_of_a_sound_follows_it() {
        let file = std::env::temp_dir().join(format!("rigsapp-shape-{}.wav", std::process::id()));
        let mut bytes = vec![0; 44];
        for sample in 0..96_000_i32 {
            let loud = if sample < 48_000 { 20_000 } else { 200 };
            bytes.extend_from_slice(&(if sample % 2 == 0 { loud } else { -loud } as i16).to_le_bytes());
        }
        std::fs::write(&file, bytes).unwrap();
        let shape = sound_line(&file);
        std::fs::remove_file(&file).unwrap();
        let shape = shape.unwrap();
        assert!(shape.starts_with("M0.5 0.1V9.9"), "{shape}");
        assert!(shape.ends_with("M41.5 4.7V5.3"), "{shape}");
        assert_eq!(sound_line(&file), None);
    }
}
