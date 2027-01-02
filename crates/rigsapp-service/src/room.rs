//! What a profile sets that is neither in a device nor in a file of its own: how loud the
//! headset is, its equalizer, and whether the devices share their light. No Win32 here:
//! `tray.rs` says what there is now, and puts it in place.

use rigsapp_devices::apply::Room;
use rigsapp_devices::profiles::{HeadsetSettings, LightsSettings};

/// What is reached of the PC; something else in the tests.
pub trait Home {
    /// What there is now; `None` where nothing can be set.
    fn now(&self) -> Room;
    /// `keep`: also after a restart. Why something was not done.
    fn put(&self, room: &Room, keep: bool) -> Vec<String>;
}

/// What the devices' thread did, for the room to follow.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    /// A profile the user chose.
    Keep(Room),
    /// One in use for now: for a program, or for some hours.
    Enter(Room),
    Leave,
}

/// The room while a profile is in use for now.
#[derive(Default)]
pub struct Rooms {
    /// What the profile made of it, then what it was.
    held: Option<(Room, Room)>,
}

impl Rooms {
    /// Why something was not done.
    pub fn follow(&mut self, step: Step, home: &impl Home) -> Vec<String> {
        match step {
            Step::Keep(room) => {
                // The user's own choice: nothing to go back to.
                self.held = None;
                if room.is_empty() {
                    Vec::new()
                } else {
                    home.put(&room, true)
                }
            }
            Step::Enter(room) => {
                let mut errors = self.leave(home);
                if !room.is_empty() {
                    let before = home.now();
                    errors.extend(home.put(&room, false));
                    // Read again: Windows rounds a volume.
                    self.held = Some((where_set(&home.now(), &room), where_set(&before, &room)));
                }
                errors
            }
            Step::Leave => self.leave(home),
        }
    }

    /// Everything as it was, but for what the user changed meanwhile.
    fn leave(&mut self, home: &impl Home) -> Vec<String> {
        let Some((made, before)) = self.held.take() else {
            return Vec::new();
        };
        let back = untouched(&home.now(), &made, before);
        if back.is_empty() {
            Vec::new()
        } else {
            home.put(&back, false)
        }
    }
}

/// `room` where `wanted` sets something.
fn where_set(room: &Room, wanted: &Room) -> Room {
    let headset = room.headset.clone().unwrap_or_default();
    let set = wanted.headset.clone().unwrap_or_default();
    room_of(
        headset.volume.filter(|_| set.volume.is_some()),
        headset.bands.filter(|_| set.bands.is_some()),
        room.lights.filter(|_| wanted.lights.is_some()),
    )
}

/// `before` where `now` is still what the profile `made`.
fn untouched(now: &Room, made: &Room, before: Room) -> Room {
    let (now_headset, made_headset) = (
        now.headset.clone().unwrap_or_default(),
        made.headset.clone().unwrap_or_default(),
    );
    let headset = before.headset.unwrap_or_default();
    room_of(
        headset.volume.filter(|_| now_headset.volume == made_headset.volume),
        headset.bands.filter(|_| now_headset.bands == made_headset.bands),
        before.lights.filter(|_| now.lights == made.lights),
    )
}

fn room_of(
    volume: Option<u8>,
    bands: Option<[i8; rigsapp_audio::equalizer::BANDS]>,
    lights: Option<LightsSettings>,
) -> Room {
    let headset = HeadsetSettings { volume, bands };
    Room {
        headset: (headset != HeadsetSettings::default()).then_some(headset),
        lights,
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use super::*;

    const FLAT: [i8; 10] = [0; 10];
    const BASS: [i8; 10] = [6, 5, 3, 0, 0, 0, 0, 0, 0, 0];

    struct Pc {
        room: RefCell<Room>,
        kept: RefCell<Vec<bool>>,
    }

    impl Pc {
        fn new(volume: u8) -> Self {
            Self {
                room: RefCell::new(room_of(Some(volume), Some(FLAT), together(false))),
                kept: RefCell::default(),
            }
        }

        fn volume(&self) -> Option<u8> {
            self.room.borrow().headset.as_ref().unwrap().volume
        }
    }

    impl Home for Pc {
        fn now(&self) -> Room {
            self.room.borrow().clone()
        }

        fn put(&self, room: &Room, keep: bool) -> Vec<String> {
            let mut now = self.room.borrow_mut();
            let headset = now.headset.clone().unwrap();
            let wanted = room.headset.clone().unwrap_or_default();
            *now = room_of(
                // As Windows, which has its own steps.
                wanted.volume.map(|volume| volume / 2 * 2).or(headset.volume),
                wanted.bands.or(headset.bands),
                room.lights.or(now.lights),
            );
            self.kept.borrow_mut().push(keep);
            Vec::new()
        }
    }

    fn together(together: bool) -> Option<LightsSettings> {
        Some(LightsSettings { together })
    }

    #[test]
    fn what_a_profile_changed_for_now_comes_back() {
        let (pc, mut rooms) = (Pc::new(60), Rooms::default());
        let usual = pc.now();
        let game = room_of(Some(25), Some(BASS), together(true));
        rooms.follow(Step::Enter(game), &pc);
        assert_eq!(pc.now(), room_of(Some(24), Some(BASS), together(true)));
        // Another one, which only has a volume: the rest is the user's again.
        rooms.follow(Step::Enter(room_of(Some(80), None, None)), &pc);
        assert_eq!(pc.now(), room_of(Some(80), Some(FLAT), together(false)));
        rooms.follow(Step::Leave, &pc);
        assert_eq!(pc.now(), usual);
        assert!(pc.kept.borrow().iter().all(|kept| !kept));
        let steps = pc.kept.borrow().len();
        rooms.follow(Step::Leave, &pc);
        assert_eq!(pc.kept.borrow().len(), steps, "once");
    }

    #[test]
    fn what_the_user_changed_meanwhile_stays() {
        let (pc, mut rooms) = (Pc::new(60), Rooms::default());
        rooms.follow(Step::Enter(room_of(Some(20), Some(BASS), None)), &pc);
        pc.put(&room_of(Some(50), None, None), false);
        rooms.follow(Step::Leave, &pc);
        assert_eq!(pc.now(), room_of(Some(50), Some(FLAT), together(false)));
    }

    #[test]
    fn a_profile_the_user_chooses_stays() {
        let (pc, mut rooms) = (Pc::new(60), Rooms::default());
        rooms.follow(Step::Enter(room_of(Some(20), None, None)), &pc);
        rooms.follow(Step::Keep(room_of(Some(40), None, together(true))), &pc);
        assert_eq!(pc.kept.borrow().last(), Some(&true));
        rooms.follow(Step::Leave, &pc);
        assert_eq!(pc.volume(), Some(40));
    }
}
