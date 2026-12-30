//! ASUS Aura: reports of 65 bytes that start with 0xEC. Each group of lights has an effect
//! ("channel") and a number for its pictures. The effect "pictures from the PC" is asked
//! for without the flag and the command that would store it.

use super::{Board, Error};
use crate::color::Rgb;
use crate::coolers::lights::picture;
use crate::logitech_hidpp20::Light;
use crate::transport::Transport;

pub(super) const REPORT: u8 = 0xEC;
const FIRMWARE: u8 = 0x82;
const CONFIGURATION: u8 = 0xB0;
const CHOOSE_CHANNEL: u8 = 0x31;
const CHANNEL: u8 = 0xB1;
const EFFECT: u8 = 0x35;
const PICTURE: u8 = 0x40;

const FROM_THE_PC: u8 = 0xFF;
const LAST_PIECE: u8 = 0x80;
const PIECE: usize = 20;
/// The motherboard's own lights and its 12 V headers, for [`PICTURE`]; the headers of strips
/// are counted from 0.
const OWN: u8 = 0x04;
/// How long a strip is is not told: the most a header can feed.
const STRIP: usize = 120;
const CHANNELS: u8 = 16;

pub(super) fn allowed(start: &[u8]) -> bool {
    match start {
        [REPORT, FIRMWARE | CONFIGURATION | CHANNEL] => true,
        [REPORT, CHOOSE_CHANNEL, channel] | [REPORT, EFFECT, channel, 0, 0, FROM_THE_PC] => *channel < CHANNELS,
        [REPORT, PICTURE, group, _, count, colours @ ..] => {
            group & !LAST_PIECE <= OWN && colours.len() == usize::from(*count) * 3 && usize::from(*count) <= PIECE
        }
        _ => false,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Layout {
    channels: Vec<u8>,
    /// How many lights each group has, by its number for [`PICTURE`].
    groups: Vec<(u8, usize)>,
}

pub(super) fn start<T: Transport>(board: &mut Board<T>) -> Result<Layout, Error> {
    board.send(&[REPORT, CONFIGURATION], allowed)?;
    let configuration = board.receive(|report| report.starts_with(&[REPORT, 0x30]) && report.len() > 4 + 0x1D)?;
    let headers = configuration[4 + 0x02].min(OWN);
    let own = usize::from(configuration[4 + 0x1B]);
    let mut channels = Vec::new();
    for channel in 0..CHANNELS {
        board.send(&[REPORT, CHOOSE_CHANNEL, channel], allowed)?;
        board.send(&[REPORT, CHANNEL], allowed)?;
        // Older ones do not tell.
        match board.receive(|report| report.starts_with(&[REPORT, CHOOSE_CHANNEL])) {
            Ok(report) if report.get(2) == Some(&channel) && report.get(3).is_some_and(|kind| *kind != 0) => {
                channels.push(channel);
            }
            Ok(_) | Err(Error::Silent) => break,
            Err(error) => return Err(error),
        }
    }
    if channels.is_empty() {
        // Then they are one after the other, its own first.
        channels = (0..headers + u8::from(own > 0)).collect();
    }
    let mut groups = Vec::new();
    if own > 0 {
        groups.push((OWN, own));
    }
    groups.extend((0..headers).map(|header| (header, STRIP)));
    Ok(Layout { channels, groups })
}

/// The lights show Rigsapp's pictures, whatever effect another program set.
pub(super) fn take<T: Transport>(board: &mut Board<T>, layout: &Layout) -> Result<(), Error> {
    layout
        .channels
        .iter()
        .try_for_each(|channel| board.send(&[REPORT, EFFECT, *channel, 0, 0, FROM_THE_PC], allowed))
}

pub(super) fn light<T: Transport>(board: &mut Board<T>, layout: &Layout, light: &Light, ms: u64) -> Result<(), Error> {
    for &(group, count) in &layout.groups {
        let colours = picture(&[count], light, ms);
        let pieces = colours.chunks(PIECE).enumerate();
        for (piece, colours) in pieces {
            let last = (piece + 1) * PIECE >= count;
            let group = if last { group | LAST_PIECE } else { group };
            let mut report = vec![REPORT, PICTURE, group, (piece * PIECE) as u8, colours.len() as u8];
            report.extend(colours.iter().copied().flat_map(Rgb::to_bytes));
            board.send(&report, allowed)?;
        }
    }
    Ok(())
}
