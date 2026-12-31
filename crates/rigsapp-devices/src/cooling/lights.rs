//! The lights inside the PC: when each cooler, hub and motherboard is sent what it shows. The
//! speeds always go first: the caller asks for lights between two looks.

use std::time::{Duration, Instant};

use rigsapp_core::light_sync::{Chosen, Follower, Follows, LightProblem, LitPart, Look, OwnLight, PartNeeds, Pattern};
use rigsapp_hid::Transport;
use rigsapp_hid::board_lights::Board;
use rigsapp_hid::color::Rgb;
use rigsapp_hid::coolers::{Afterwards, Cooler, Pace, moves};
use rigsapp_hid::logitech_hidpp20::{Light, Lights};

use crate::light_sync;

/// A first failure is tried again soon, then less and less often.
const RETRY: Duration = Duration::from_secs(3);
const RETRY_MOST: Duration = Duration::from_secs(60);

/// Kinds of [`Lamp`], as the interface names them.
pub(super) const COOLER: &str = "cooler";
pub(super) const MOTHERBOARD: &str = "motherboard";

/// Something in the PC with lights that Rigsapp can set.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Lamp {
    pub key: String,
    pub name: String,
    pub kind: &'static str,
    pub lights: Lights,
    pub afterwards: Afterwards,
    pub needs: Option<PartNeeds>,
    /// Of the last light chosen for it.
    pub problem: Option<LightProblem>,
}

impl Lamp {
    /// How it shows `look`; `None` if it never can.
    pub fn follower(&self, look: &Look) -> Option<Follower> {
        let (_, follows) = light_sync::light(look, &self.lights)?;
        Some(Follower {
            id: self.key.clone(),
            name: self.name.clone(),
            kind: Some(self.kind.to_owned()),
            follows: match self.needs {
                Some(PartNeeds::Fans) => Follows::NeedsFans,
                Some(PartNeeds::Helper) => Follows::NeedsHelper,
                Some(PartNeeds::NoWay) => return None,
                None => follows,
            },
            plays: light_sync::plays_of(&self.lights),
            keeps_last: self.afterwards == Afterwards::Stays,
        })
    }

    pub fn part(&self) -> LitPart {
        let can = |pattern: &Pattern| {
            let look = Look {
                pattern: *pattern,
                ..Look::default()
            };
            light_sync::light(&look, &self.lights).is_some_and(|(_, follows)| follows == Follows::Exactly)
        };
        LitPart {
            id: self.key.clone(),
            name: self.name.clone(),
            kind: self.kind.to_owned(),
            shows: Pattern::ALL.into_iter().filter(can).collect(),
            needs: self.needs,
            problem: self.problem.clone(),
            keeps_last: self.afterwards == Afterwards::Stays,
        }
    }
}

/// What everything shows, at one moment.
#[derive(Debug, Clone, Copy)]
pub struct Moment<'a> {
    pub chosen: &'a Chosen,
    pub now: Instant,
    /// Since the clock of the lights started. It stands still while nobody looks.
    pub ms: u64,
    /// Somebody may be looking at the PC.
    pub seen: bool,
}

impl Moment<'_> {
    /// What the device `key` must show; `None`: its own light.
    pub(super) fn wanted(&self, key: &str, lights: &Lights) -> Option<Light> {
        match self.chosen.of(key)? {
            OwnLight::Dark => Some(Light::Colours {
                everywhere: Rgb::new(0, 0, 0),
                keys: Vec::new(),
            }),
            OwnLight::Look(look) => light_sync::light(&look, lights).map(|(light, _)| light),
        }
    }
}

/// What is lit: a cooler, a motherboard by USB, or one through the helper.
pub(super) trait Lantern {
    /// Its next order may let it.
    fn can_be_lit(&self) -> bool {
        true
    }
    fn pace(&self) -> Option<Pace>;
    fn light(&mut self, light: &Light, ms: u64) -> Result<(), String>;
    /// Rigsapp no longer shows `last`.
    fn end_light(&mut self, last: &Light, ms: u64) -> Result<(), String>;
}

impl<T: Transport> Lantern for Cooler<T> {
    fn can_be_lit(&self) -> bool {
        Cooler::can_be_lit(self)
    }

    fn pace(&self) -> Option<Pace> {
        self.model().pace()
    }

    fn light(&mut self, light: &Light, ms: u64) -> Result<(), String> {
        Cooler::light(self, light, ms).map_err(|error| error.to_string())
    }

    fn end_light(&mut self, last: &Light, ms: u64) -> Result<(), String> {
        Cooler::end_light(self, last, ms).map_err(|error| error.to_string())
    }
}

impl<T: Transport> Lantern for Board<T> {
    fn pace(&self) -> Option<Pace> {
        Some(self.family().pace())
    }

    fn light(&mut self, light: &Light, ms: u64) -> Result<(), String> {
        Board::light(self, light, ms).map_err(|error| error.to_string())
    }

    fn end_light(&mut self, last: &Light, ms: u64) -> Result<(), String> {
        Board::end_light(self, last, ms).map_err(|error| error.to_string())
    }
}

/// How it went.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Shown {
    /// When to come back, if a light moves or a device did not answer.
    pub next: Option<Instant>,
    /// The devices that just stopped taking it, each with why.
    pub problems: Vec<(String, String)>,
}

/// What one device was sent.
#[derive(Debug, Default)]
pub(super) struct Lit {
    shown: Option<Light>,
    sent: Option<Instant>,
    failures: u32,
    retry: Option<Instant>,
}

impl Lit {
    /// The device may have forgotten what it was sent.
    pub fn forget(&mut self) {
        self.shown = None;
    }

    /// Something shows, or did not end yet.
    pub fn shows(&self) -> bool {
        self.shown.is_some()
    }

    /// Not to be bothered before then: it did not answer.
    pub fn resting(&self, now: Instant) -> Option<Instant> {
        self.retry.filter(|&retry| retry > now)
    }

    pub fn rest(&mut self, now: Instant) -> Instant {
        self.forget();
        let wait = RETRY.saturating_mul(1 << self.failures.min(5)).min(RETRY_MOST);
        self.failures += 1;
        *self.retry.insert(now + wait)
    }

    /// Has `lantern` show `wanted`, if it is time to; answers when to come back.
    pub fn show(
        &mut self,
        lantern: &mut impl Lantern,
        wanted: Option<Light>,
        at: &Moment<'_>,
    ) -> Result<Option<Instant>, String> {
        let Some(wanted) = wanted else {
            return match self.shown.take() {
                Some(last) => lantern.end_light(&last, at.ms).map(|()| None),
                None => Ok(None),
            };
        };
        if !lantern.can_be_lit() {
            // Its next order lets it.
            self.forget();
            return Ok(None);
        }
        let every = match lantern.pace() {
            Some(Pace::Drawn { moving, .. }) if at.seen && moves(&wanted) => Some(moving),
            Some(Pace::Drawn { still, .. }) => still,
            Some(Pace::Once) | None => None,
        };
        let next = every.and_then(|every| Some(self.sent? + every));
        if self.shown.as_ref() == Some(&wanted) && next.is_none_or(|next| next > at.now) {
            return Ok(next);
        }
        lantern.light(&wanted, at.ms)?;
        self.shown = Some(wanted);
        self.sent = Some(at.now);
        (self.failures, self.retry) = (0, None);
        Ok(every.map(|every| at.now + every))
    }
}

#[cfg(test)]
mod tests {
    use rigsapp_hid::coolers::discovery::Model;
    use rigsapp_hid::transport::TransportError;

    use super::*;

    /// Takes everything, says nothing but that it is there.
    #[derive(Default)]
    struct Quiet {
        written: usize,
        waiting: usize,
        broken: bool,
    }

    impl Transport for &mut Quiet {
        fn can_write(&self, _: u8) -> bool {
            true
        }

        fn write(&mut self, _: &[u8]) -> Result<(), TransportError> {
            if self.broken {
                return Err(TransportError::Disconnected("gone".to_owned()));
            }
            self.written += 1;
            self.waiting += 1;
            Ok(())
        }

        fn read(&mut self, _: Duration) -> Result<Option<Vec<u8>>, TransportError> {
            let some = self.waiting > 0;
            self.waiting = self.waiting.saturating_sub(1);
            Ok(some.then(|| vec![0; 16]))
        }
    }

    fn light(pattern: Pattern) -> Option<Light> {
        let look = Look {
            pattern,
            ..Look::default()
        };
        let commander = Model::find(0x1B1C, 0x0C10).unwrap();
        light_sync::light(&look, &commander.lights().unwrap()).map(|(light, _)| light)
    }

    fn at(chosen: &Chosen, now: Instant, seen: bool) -> Moment<'_> {
        Moment {
            chosen,
            now,
            ms: 0,
            seen,
        }
    }

    #[test]
    fn an_effect_of_its_own_is_asked_for_once() {
        let mut io = Quiet::default();
        let mut kraken = Cooler::new(&mut io, Model::find(0x1E71, 0x2007).unwrap());
        let (mut lit, chosen, now) = (Lit::default(), Chosen::default(), Instant::now());
        for seconds in [0, 1, 100] {
            let at = at(&chosen, now + Duration::from_secs(seconds), true);
            assert_eq!(lit.show(&mut kraken, light(Pattern::Wave), &at).unwrap(), None);
        }
        lit.show(&mut kraken, None, &at(&chosen, now, true)).unwrap();
        assert!(!lit.shows());
        drop(kraken);
        assert_eq!(io.written, 2 + 3, "its start, then one effect for each of its lights");
    }

    #[test]
    fn a_picture_moves_only_while_it_is_seen() {
        let mut io = Quiet::default();
        let mut commander = Cooler::new(&mut io, Model::find(0x1B1C, 0x0C10).unwrap());
        let (mut lit, chosen, now) = (Lit::default(), Chosen::default(), Instant::now());
        let ms = Duration::from_millis;
        let mut show = |after, pattern, seen| {
            let next = lit.show(&mut commander, light(pattern), &at(&chosen, now + ms(after), seen));
            next.unwrap().map(|next| next - now)
        };
        assert_eq!(show(0, Pattern::Wave, true), Some(ms(250)));
        assert_eq!(show(100, Pattern::Wave, true), Some(ms(250)), "not yet");
        assert_eq!(show(250, Pattern::Wave, true), Some(ms(500)));
        // It takes its own light back after a long silence.
        assert_eq!(show(500, Pattern::Wave, false), Some(ms(5250)));
        assert_eq!(show(5250, Pattern::Wave, false), Some(ms(10_250)));
        assert_eq!(show(5300, Pattern::Fixed, true), Some(ms(10_300)));
    }

    #[test]
    fn a_device_that_does_not_answer_is_left_to_rest() {
        let mut io = Quiet {
            broken: true,
            ..Quiet::default()
        };
        let mut commander = Cooler::new(&mut io, Model::find(0x1B1C, 0x0C10).unwrap());
        let (mut lit, chosen, now) = (Lit::default(), Chosen::default(), Instant::now());
        assert!(
            lit.show(&mut commander, light(Pattern::Wave), &at(&chosen, now, true))
                .is_err()
        );
        assert_eq!(lit.rest(now), now + RETRY);
        assert!(lit.resting(now).is_some() && lit.resting(now + RETRY).is_none());
        assert_eq!(lit.rest(now), now + RETRY * 2);
        for _ in 0..40 {
            lit.rest(now);
        }
        assert_eq!(lit.rest(now), now + RETRY_MOST);
    }

    #[test]
    fn a_hub_whose_fans_are_not_ours_says_so() {
        let model = Model::find(0x1B1C, 0x0C1C).unwrap();
        let mut io = Quiet::default();
        let mut hub = Cooler::new(&mut io, model);
        let (mut lit, chosen) = (Lit::default(), Chosen::default());
        let at = at(&chosen, Instant::now(), true);
        assert_eq!(lit.show(&mut hub, light(Pattern::Wave), &at).unwrap(), None);
        drop(hub);
        assert_eq!(io.written, 0);
        let mut lamp = Lamp {
            key: "hub".to_owned(),
            name: model.name.to_owned(),
            kind: COOLER,
            lights: model.lights().unwrap(),
            afterwards: model.afterwards(),
            needs: Some(PartNeeds::Fans),
            problem: None,
        };
        assert_eq!(lamp.follower(&chosen.sync.look).unwrap().follows, Follows::NeedsFans);
        lamp.needs = None;
        assert_eq!(lamp.follower(&chosen.sync.look).unwrap().follows, Follows::Exactly);
    }

    #[test]
    fn each_shows_what_was_chosen_for_it() {
        let lights = Model::find(0x1B1C, 0x0C10).unwrap().lights().unwrap();
        let mut chosen = Chosen::default();
        let wanted = |chosen: &Chosen| at(chosen, Instant::now(), true).wanted("hub", &lights);
        assert_eq!(wanted(&chosen), None, "its own");
        chosen.own.insert("hub".to_owned(), OwnLight::Dark);
        assert!(!moves(&wanted(&chosen).unwrap()));
        chosen.own.insert("hub".to_owned(), OwnLight::Look(Look::default()));
        assert_eq!(wanted(&chosen), light(Pattern::Wave));
    }
}
