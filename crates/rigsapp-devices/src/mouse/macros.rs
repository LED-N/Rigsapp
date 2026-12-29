//! The user's macros in the mouse's own memory: they play without Rigsapp, on any PC. A macro
//! is written in the pages after the profiles, then the button is made to lead to it.

use rigsapp_core::device_db::DeviceSpec;
use rigsapp_core::macros::{Macro, Play, Step};
use rigsapp_hid::Transport;
use rigsapp_hid::logitech_hidpp20::onboard::{
    ButtonBinding, MACRO_FORMAT, MacroOp, Profile, Sector, Span, StoredMacro, place_macro, read_macro, sector_crc_ok,
};
use rigsapp_hid::logitech_hidpp20::{Hidpp20Device, OnboardDescription, WriteOutcome};

use super::edit::{Edit, Layer, Limits};
use super::write::ProfileWritten;
use crate::Error;
use crate::onboard::OnboardState;
use crate::safeguards::Safeguards;

/// The HID modifier keys, one bit each in a key instruction.
const MODIFIERS: std::ops::RangeInclusive<u8> = 0xE0..=0xE7;

/// Where a button finds its macro, and what is there. `None`: not one Rigsapp can write
/// (another program's, or damaged).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KnownMacro {
    pub sector: Sector,
    pub offset: u16,
    /// Without a name: the mouse keeps none.
    pub content: Option<Macro>,
}

/// The mouse's memory has pages for macros, in the format Rigsapp writes.
pub fn has_macro_memory(description: &OnboardDescription) -> bool {
    description.macro_format == MACRO_FORMAT && !macro_pages(description).is_empty()
}

fn macro_pages(description: &OnboardDescription) -> Vec<u8> {
    (description.profile_count.saturating_add(1)..description.sector_count).collect()
}

/// The instructions that play `one`.
fn to_ops(one: &Macro) -> Vec<MacroOp> {
    let mut ops: Vec<MacroOp> = one.steps.iter().flat_map(|step| step_ops(*step)).collect();
    match one.play {
        Play::Once if one.release.is_empty() => {}
        Play::Once => {
            ops.push(MacroOp::WaitRelease);
            ops.extend(one.release.iter().flat_map(|step| step_ops(*step)));
        }
        Play::WhileHeld => ops.push(MacroOp::RepeatWhileHeld),
        Play::UntilPressedAgain => ops.push(MacroOp::RepeatUntilPressed),
    }
    ops
}

fn step_ops(step: Step) -> Vec<MacroOp> {
    match step {
        // A modifier is its bit, with no key.
        Step::Key { usage, down } if MODIFIERS.contains(&usage) => vec![MacroOp::Key {
            modifiers: 1 << (usage - MODIFIERS.start()),
            usage: 0,
            down,
        }],
        Step::Key { usage, down } => vec![MacroOp::Key {
            modifiers: 0,
            usage,
            down,
        }],
        Step::Button { button, down } => vec![MacroOp::Buttons {
            mask: 1 << (button.clamp(1, 16) - 1),
            down,
        }],
        Step::Media { usage, down } => vec![MacroOp::Media { usage, down }],
        Step::Wheel { by } => vec![MacroOp::Wheel(by)],
        Step::Wait { ms } => vec![MacroOp::Pause(ms)],
    }
}

/// What the instructions play, if Rigsapp could have written them.
fn from_ops(ops: &[MacroOp]) -> Option<Macro> {
    let mut one = Macro::default();
    let mut released = false;
    for (index, op) in ops.iter().enumerate() {
        let step = match *op {
            MacroOp::WaitRelease if !released => {
                released = true;
                continue;
            }
            // Anything after these never plays.
            MacroOp::RepeatWhileHeld | MacroOp::RepeatUntilPressed if index + 1 == ops.len() && !released => {
                one.play = if *op == MacroOp::RepeatWhileHeld {
                    Play::WhileHeld
                } else {
                    Play::UntilPressedAgain
                };
                continue;
            }
            MacroOp::Key {
                modifiers,
                usage: 0,
                down,
            } if modifiers.is_power_of_two() => Step::Key {
                usage: MODIFIERS.start() + u8::try_from(modifiers.trailing_zeros()).ok()?,
                down,
            },
            MacroOp::Key {
                modifiers: 0,
                usage,
                down,
            } if usage != 0 => Step::Key { usage, down },
            MacroOp::Buttons { mask, down } if mask.is_power_of_two() => Step::Button {
                button: u8::try_from(mask.trailing_zeros() + 1).ok()?,
                down,
            },
            MacroOp::Media { usage, down } => Step::Media { usage, down },
            MacroOp::Wheel(by) => Step::Wheel { by },
            MacroOp::Pause(ms) => Step::Wait { ms },
            _ => return None,
        };
        if released {
            one.release.push(step);
        } else {
            one.steps.push(step);
        }
    }
    Some(one)
}

/// The places the buttons of `profiles` lead to, each once.
fn places<'a>(profiles: impl IntoIterator<Item = &'a Profile>, buttons: usize) -> Vec<(Sector, u16)> {
    let mut places = Vec::new();
    for profile in profiles {
        // A page that is no profile leads nowhere.
        if !profile.crc_ok() {
            continue;
        }
        for binding in (0..buttons).flat_map(|slot| [profile.binding(slot), profile.shift_binding(slot)]) {
            if let Some(ButtonBinding::Macro { sector, offset }) = binding
                && !places.contains(&(sector, offset))
            {
                places.push((sector, offset));
            }
        }
    }
    places
}

type Pages = Vec<(u8, Vec<u8>)>;

fn follow(pages: &Pages, (sector, offset): (Sector, u16)) -> Option<StoredMacro> {
    let page = |number: u8| {
        pages
            .iter()
            .find(|(page, _)| *page == number)
            .map(|(_, bytes)| bytes.as_slice())
    };
    read_macro(page, sector, offset).ok()
}

fn read_pages<T: Transport>(hidpp: &mut Hidpp20Device<T>, description: &OnboardDescription) -> Result<Pages, Error> {
    macro_pages(description)
        .into_iter()
        .map(|page| {
            Ok((
                page,
                hidpp.read_sector(Sector::writable(page), description.sector_size)?,
            ))
        })
        .collect()
}

/// The macros the buttons of `profiles` lead to. The pages are read only if there is one.
pub(super) fn read_known<T: Transport>(
    hidpp: &mut Hidpp20Device<T>,
    description: &OnboardDescription,
    profiles: &[Profile],
) -> Result<Vec<KnownMacro>, Error> {
    let places = places(profiles, usize::from(description.button_count));
    if places.is_empty() || !has_macro_memory(description) {
        return Ok(Vec::new());
    }
    let pages = read_pages(hidpp, description)?;
    Ok(places
        .into_iter()
        .map(|place| KnownMacro {
            sector: place.0,
            offset: place.1,
            content: follow(&pages, place).and_then(|stored| from_ops(&stored.ops)),
        })
        .collect())
}

/// Which button gets a macro.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Button {
    /// Profile number (1-based).
    pub profile: u8,
    pub slot: usize,
    pub layer: Layer,
}

/// Puts `one` in the mouse and has `button` play it. `keep`: other versions of the profiles
/// whose macros must stay ("undo my changes"). `None`: the button plays it already.
///
/// The same safeguards as [`super::write_profile`]. The macro is written before the profile
/// that leads to it, away from every macro a button uses; one already there is used again.
pub fn assign_macro<T: Transport>(
    hidpp: &mut Hidpp20Device<T>,
    spec: &DeviceSpec,
    safeguards: &mut Safeguards,
    button: Button,
    one: &Macro,
    keep: &[Profile],
) -> Result<Option<ProfileWritten>, Error> {
    one.check()?;
    safeguards.refuse_if_vendor_app_runs(spec.vendor_id)?;
    let _lock = safeguards.lock()?;
    let limits = Limits::read(hidpp, spec)?;
    let description = limits.description;
    if !has_macro_memory(&description) {
        return Err(Error::Message(
            "this mouse has no memory for macros: have the PC play it instead".to_owned(),
        ));
    }
    let state = OnboardState::read(hidpp)?;
    let mut profiles = Vec::with_capacity(state.directory.len());
    for number in 1..=state.directory.len() {
        let number = u8::try_from(number).map_err(|_| "too many profiles in the directory")?;
        profiles.push(state.read_profile(hidpp, number)?);
    }
    let sector = state.sector_of(button.profile)?;
    let before = profiles[usize::from(button.profile) - 1].clone();
    if !before.crc_ok() {
        return Err(Error::Message(format!(
            "profile {} has a wrong CRC: Rigsapp will not build on it",
            button.profile
        )));
    }

    let pages = read_pages(hidpp, &description)?;
    let ops = to_ops(one);
    let mut used: Vec<Span> = Vec::new();
    let mut there = None;
    for place in places(profiles.iter().chain(keep), usize::from(description.button_count)) {
        match follow(&pages, place) {
            Some(stored) => {
                if stored.ops == ops {
                    there = Some(place);
                }
                used.extend(stored.spans);
            }
            // Where it goes on is not known: every page that was ever written is kept.
            None => used.extend(
                pages
                    .iter()
                    .filter(|(_, bytes)| sector_crc_ok(bytes))
                    .map(|(page, bytes)| Span {
                        page: *page,
                        bytes: 0..bytes.len(),
                    }),
            ),
        }
    }
    let ((macro_sector, offset), written) = match there {
        Some(place) => (place, Vec::new()),
        None => {
            let pages: Vec<(u8, &[u8])> = pages.iter().map(|(page, bytes)| (*page, bytes.as_slice())).collect();
            let placed = place_macro(&ops, &pages, &used)?;
            ((placed.sector, placed.offset), placed.pages)
        }
    };
    let mut after = before.clone();
    Edit::Button {
        slot: button.slot,
        layer: button.layer,
        binding: ButtonBinding::Macro {
            sector: macro_sector,
            offset,
        },
    }
    .apply(&mut after, &limits)?;
    if after == before {
        return Ok(None);
    }
    let (backup, snapshot) = safeguards.mouse_backup(hidpp, spec)?;
    for (page, bytes) in &written {
        hidpp.write_sector(*page, bytes, &snapshot)?;
    }
    let outcome = hidpp.write_sector(sector, after.bytes(), &snapshot)?;
    Ok(Some(ProfileWritten {
        number: button.profile,
        sector,
        before,
        after,
        backup,
        read_back: outcome == WriteOutcome::Written,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_macro_survives_the_mouse_format() {
        let key = |usage, down| Step::Key { usage, down };
        let steps = vec![
            key(0xE1, true),
            key(0x04, true),
            Step::Wait { ms: 50 },
            key(0x04, false),
            key(0xE1, false),
            Step::Button { button: 5, down: true },
            Step::Button { button: 5, down: false },
            Step::Media {
                usage: 0xCD,
                down: true,
            },
            Step::Media {
                usage: 0xCD,
                down: false,
            },
            Step::Wheel { by: -1 },
        ];
        for play in [Play::Once, Play::WhileHeld, Play::UntilPressedAgain] {
            let one = Macro {
                play,
                steps: steps.clone(),
                ..Macro::default()
            };
            assert_eq!(from_ops(&to_ops(&one)), Some(one));
        }
        let sequence = Macro {
            steps: vec![key(0x1A, true)],
            release: vec![key(0x1A, false)],
            ..Macro::default()
        };
        assert_eq!(
            to_ops(&sequence)[1],
            MacroOp::WaitRelease,
            "the key is held as long as the button"
        );
        assert_eq!(from_ops(&to_ops(&sequence)), Some(sequence));
        // Another program's: shown as a macro, without saying which.
        assert_eq!(from_ops(&[MacroOp::Move { x: 1, y: 1 }]), None);
    }
}
