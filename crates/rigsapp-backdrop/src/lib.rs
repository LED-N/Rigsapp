//! What is done to the pictures of a webcam: a blur or a picture behind the person, a zoom, a
//! mirror, colours ([`Adjustment`]).
//!
//! No device and no window here: pictures in, pictures out, plus the small files through which
//! the window tells the camera module what to do ([`settings`]). Two programs use it:
//! `rigsapp_camera.dll`, which Windows loads into the camera's own pipeline (so every program
//! films with the effect), and the window's preview while that module is not installed.
//!
//! The person is cut out by MediaPipe's selfie segmentation network (`model/README.md`), run on
//! the processor by [`network`]: no graphics card needed, nothing sent anywhere.
//!
//! [`landscape`] is another matter: what is behind the pages of the window itself.

mod adjust;
mod compose;
pub mod landscape;
pub mod module;
pub mod network;
pub mod settings;

pub use adjust::{Adjust, Adjustment};
pub use compose::{Backdrop, Frame, Picture};

use settings::{Effect, Watched};

/// Everything Rigsapp does to a webcam's pictures, one after another: first what the user
/// adjusted, then what is put behind them. The module and the preview both go through it.
#[derive(Default)]
pub struct Treatment {
    lens: Option<adjust::Lens>,
    /// Made at the first picture that needs it: megabytes, for nothing without a background.
    backdrop: Option<Backdrop>,
}

impl Treatment {
    /// `false`: the picture was left as it was.
    pub fn apply(&mut self, frame: &mut Frame, asked: &Watched) -> bool {
        let adjust = asked.adjust();
        let adjusted = !adjust.is_neutral() && frame.whole();
        if adjusted {
            self.lens.get_or_insert_default().apply(frame, &adjust);
        } else {
            self.lens = None;
        }
        if asked.effect() == Effect::Off {
            self.backdrop = None;
            return adjusted;
        }
        let backdrop = self.backdrop.get_or_insert_default();
        backdrop.set_sharp(adjust.get(Adjustment::Sharp) != 0);
        backdrop.apply(frame, asked.effect(), asked.picture()) || adjusted
    }
}
