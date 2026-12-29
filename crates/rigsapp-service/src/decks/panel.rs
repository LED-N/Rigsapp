//! A deck as the runner sees it: what it can show. The real one, or a made-up one in the tests.

use rigsapp_core::decks::face::Raster;
use rigsapp_hid::decks::Deck;
use rigsapp_hid::decks::picture::Picture;
use rigsapp_hid::{Transport, TransportError};

/// Each call says why it failed, in words.
pub type Done = Result<(), TransportError>;

pub trait Panel: Send {
    fn brightness(&mut self, percent: u8) -> Done;
    fn key(&mut self, key: u8, picture: Raster) -> Done;
    fn dial(&mut self, dial: u8, picture: Raster) -> Done;
    fn info(&mut self, picture: Raster) -> Done;
    fn button_colour(&mut self, button: u8, colour: [u8; 3]) -> Done;
    fn dial_colour(&mut self, dial: u8, colour: [u8; 3]) -> Done;
    fn glow(&mut self, colour: [u8; 3]) -> Done;
    fn show(&mut self) -> Done;
    fn keep_alive_every(&self) -> Option<std::time::Duration>;
    fn keep_alive(&mut self) -> Done;
    fn leave(&mut self) -> Done;
}

fn picture(raster: Raster) -> Picture {
    Picture {
        width: raster.width,
        height: raster.height,
        rgb: raster.rgb,
    }
}

impl<T: Transport + Send> Panel for Deck<T> {
    fn brightness(&mut self, percent: u8) -> Done {
        self.set_brightness(percent)
    }

    fn key(&mut self, key: u8, raster: Raster) -> Done {
        self.set_key(key, &picture(raster))
    }

    fn dial(&mut self, dial: u8, raster: Raster) -> Done {
        self.set_dial(dial, &picture(raster))
    }

    fn info(&mut self, raster: Raster) -> Done {
        self.set_info(&picture(raster))
    }

    fn button_colour(&mut self, button: u8, colour: [u8; 3]) -> Done {
        self.set_button_colour(button, colour)
    }

    fn dial_colour(&mut self, dial: u8, colour: [u8; 3]) -> Done {
        self.set_dial_colour(dial, colour)
    }

    fn glow(&mut self, colour: [u8; 3]) -> Done {
        self.set_glow(colour)
    }

    fn show(&mut self) -> Done {
        Self::show(self)
    }

    fn keep_alive_every(&self) -> Option<std::time::Duration> {
        Self::keep_alive_every(self)
    }

    fn keep_alive(&mut self) -> Done {
        Self::keep_alive(self)
    }

    fn leave(&mut self) -> Done {
        Self::leave(self)
    }
}
