//! What the looks that follow the PC ([`Motion::Spectrum`], [`Motion::Mirror`]) need, on the
//! devices drawn away from a keyboard's own thread: fans, lamps, headsets. The program that knows it says
//! so once ([`come_from`]); it is only asked while such a look is being drawn.

use std::sync::{Arc, OnceLock};

use super::{Colour, Motion, Sound};

#[derive(Debug, Clone, Default)]
pub struct Felt {
    pub sound: Sound,
    /// As [`super::Moment::mirrored`]; `None`: not readable.
    pub mirrored: Option<Arc<Vec<Colour>>>,
}

/// What is felt for this motion, `ms` after the lights began.
type Source = fn(Motion, u64) -> Felt;

static SOURCE: OnceLock<Source> = OnceLock::new();

/// The first one stays.
pub fn come_from(source: Source) {
    let _ = SOURCE.set(source);
}

pub fn feel(motion: Motion, ms: u64) -> Felt {
    match (motion, SOURCE.get()) {
        (Motion::Spectrum | Motion::Mirror, Some(source)) => source(motion, ms),
        _ => Felt::default(),
    }
}
