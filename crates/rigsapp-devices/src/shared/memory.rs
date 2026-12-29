//! Settings that are only in memory: the window's demo, and the tests.

use rigsapp_audio::preset::Preset;
use rigsapp_core::actions::Action;
use rigsapp_core::gamepad;
use rigsapp_core::keyboard_setup::{Part, Setups};
use rigsapp_core::macros::Macro;

use super::{Here, Host, Voice};
use crate::profiles::Profile;

impl Here {
    fn setups(&mut self, keyboard: &str) -> Result<&mut Setups, String> {
        self.keyboards
            .iter_mut()
            .find(|known| known.id == keyboard)
            .and_then(|known| known.setups.as_mut())
            .ok_or_else(|| "this keyboard is not plugged in".to_owned())
    }
}

impl Host for Here {
    fn here(&mut self) -> Result<Here, String> {
        Ok(self.clone())
    }

    fn add_voice(&mut self, name: &str, preset: &Preset) -> Result<(), String> {
        self.voices.push(Voice {
            name: name.to_owned(),
            own: true,
            preset: Some(preset.clone()),
        });
        Ok(())
    }

    fn remove_voice(&mut self, name: &str) -> Result<(), String> {
        self.voices.retain(|voice| !voice.own || voice.name != name);
        Ok(())
    }

    fn add_profile(&mut self, name: &str, profile: &Profile) -> Result<(), String> {
        self.profiles.push((name.to_owned(), Some(profile.clone())));
        Ok(())
    }

    fn remove_profile(&mut self, name: &str) -> Result<(), String> {
        self.profiles.retain(|(known, _)| known != name);
        Ok(())
    }

    fn add_macro(&mut self, one: &Macro) -> Result<(), String> {
        self.library.set_macro(one.clone())
    }

    fn remove_macro(&mut self, name: &str) -> Result<(), String> {
        self.library.remove_macro(name)
    }

    fn add_action(&mut self, name: &str, action: &Action) -> Result<(), String> {
        self.library.set_action(name, action.clone()).map(|_| ())
    }

    fn remove_action(&mut self, name: &str) -> Result<(), String> {
        self.library.remove_action(name)
    }

    fn set_controllers(&mut self, settings: &gamepad::Settings) -> Result<(), String> {
        settings.validate()?;
        self.controllers = Some(settings.clone());
        Ok(())
    }

    fn add_game(&mut self, keyboard: &str, name: &str, program: &str) -> Result<(), String> {
        self.setups(keyboard)?.add_game(name, program)
    }

    fn remove_game(&mut self, keyboard: &str, program: &str) -> Result<(), String> {
        self.setups(keyboard)?.remove_game(program);
        Ok(())
    }

    fn set_part(&mut self, keyboard: &str, program: Option<&str>, part: Part) -> Result<(), String> {
        let setup = self
            .setups(keyboard)?
            .setup_mut(program)
            .ok_or_else(|| "this game has no settings here".to_owned())?;
        setup.set(part);
        Ok(())
    }
}
