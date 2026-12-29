//! The user's macros in the form the mouse keeps (`rigsapp_hid::rongyuan_mouse::macros`).

use rigsapp_core::macros::{Macro, Play, Step};
use rigsapp_hid::rongyuan_mouse::macros::{DOWN, MAX_LEN, MOUSE, end};

/// How a button plays a macro: the second byte of its action.
pub fn mode(play: Play) -> u8 {
    match play {
        Play::Once => 0,
        Play::UntilPressedAgain => 1,
        Play::WhileHeld => 2,
    }
}

fn play_of(mode: u8) -> Option<Play> {
    [Play::Once, Play::UntilPressedAgain, Play::WhileHeld]
        .into_iter()
        .find(|play| self::mode(*play) == mode)
}

/// The bytes of a macro, or why this mouse cannot play it by itself.
pub fn encode(one: &Macro) -> Result<Vec<u8>, String> {
    one.check()?;
    if !one.release.is_empty() {
        return Err("this mouse cannot play something else when the button is released".to_owned());
    }
    // Played once; the other modes repeat by themselves.
    let mut bytes = vec![1, 0];
    let mut steps = one.steps.iter().peekable();
    while let Some(step) = steps.next() {
        let (code, down) = match *step {
            Step::Key { usage, down } => (usage, down),
            Step::Button { button, down } => (MOUSE + button - 1, down),
            Step::Wait { .. } => return Err("this mouse cannot start a macro with a pause".to_owned()),
            Step::Media { .. } | Step::Wheel { .. } => {
                return Err("in this mouse, a macro has keys, clicks and pauses only".to_owned());
            }
        };
        let mut wait = 0_u32;
        while let Some(Step::Wait { ms }) = steps.next_if(|step| matches!(step, Step::Wait { .. })) {
            wait += u32::from(*ms);
        }
        let wait = u16::try_from(wait).map_err(|_| "a pause is too long for this mouse")?;
        let pressed = if down { DOWN } else { 0 };
        match u8::try_from(wait) {
            Ok(short @ 1..=0x7F) => bytes.extend([code, pressed | short]),
            _ => {
                let [low, high] = wait.to_le_bytes();
                bytes.extend([code, pressed, low, high]);
            }
        }
    }
    if bytes.len() > MAX_LEN {
        return Err("this macro is too long for the mouse".to_owned());
    }
    Ok(bytes)
}

/// A stored macro, without a name; `None` when it does something Rigsapp cannot say.
pub fn decode(bytes: &[u8], mode: u8) -> Option<Macro> {
    let end = end(bytes)?;
    if bytes.get(..2)? != [1, 0] {
        return None;
    }
    let mut steps = Vec::new();
    let mut at = 2;
    while at < end {
        let (code, second) = (bytes[at], bytes[at + 1]);
        let down = second & DOWN != 0;
        steps.push(match code {
            MOUSE..=0xF4 => Step::Button {
                button: code - MOUSE + 1,
                down,
            },
            0x04..=0xE7 => Step::Key { usage: code, down },
            _ => return None,
        });
        let ms = match second & !DOWN {
            0 => {
                at += 4;
                u16::from_le_bytes([bytes[at - 2], bytes[at - 1]])
            }
            short => {
                at += 2;
                u16::from(short)
            }
        };
        if ms > 0 {
            steps.push(Step::Wait { ms });
        }
    }
    Some(Macro {
        play: play_of(mode)?,
        steps,
        ..Macro::default()
    })
}
