//! The headset page: the wireless headset's own settings (sidetone, automatic switch-off, voice
//! prompts, mute), read and changed by the service through the headset's dongle.
//!
//! A change shows at once, then goes to the headset; the page then shows what the headset says.
//! The methods are the controller's (see `keyboard_page.rs`).

use rigsapp_core::inventory::{Access, Feature};
use rigsapp_ipc::{Battery, Charge, HeadsetEdit, HeadsetSettings, ReplyBody, RequestBody, State};
use slint::{ComponentHandle, Model, ModelRc, VecModel};

use crate::{Controller, HeadsetEditor, HeadsetSettingsCard, NoticeKind, Overview};

pub const HEADSET_PAGE: i32 = 9;

/// The delays offered before the headset switches itself off, in minutes (0: never). Another
/// one, set elsewhere, is listed too.
const DELAYS: [u8; 5] = [0, 10, 20, 30, 60];

/// What the page knows of the headset.
#[derive(Debug, Default)]
pub struct HeadsetView {
    settings: Option<HeadsetSettings>,
    /// As they were when the page opened: what "Undo my changes" sets again.
    opened: Option<HeadsetSettings>,
    /// Why it could not be read.
    error: String,
    /// Changes sent and not answered yet: an older answer would undo the latest on the page.
    waiting: usize,
}

impl HeadsetView {
    /// The service answered `request`. `Some`: a change was refused, or did not take (why).
    fn receive(&mut self, request: &RequestBody, reply: ReplyBody) -> Option<String> {
        let change = matches!(request, RequestBody::EditHeadsetSettings { .. });
        if change {
            self.waiting = self.waiting.saturating_sub(1);
        }
        let error = match reply {
            ReplyBody::HeadsetSettings(settings) => {
                if self.waiting == 0 {
                    // Switched off, it says nothing worth going back to.
                    if self.opened.is_none() && settings.on {
                        self.opened = Some(settings.clone());
                    }
                    self.settings = Some(settings);
                    self.error.clear();
                }
                return None;
            }
            ReplyBody::Error { message } => message,
            other => format!("unexpected reply: {other:?}"),
        };
        if change {
            return Some(error);
        }
        if self.waiting == 0 {
            self.settings = None;
            self.error = error;
        }
        None
    }

    /// The user's change, shown before the headset takes it. `false`: nothing to change.
    fn show_ahead(&mut self, edit: HeadsetEdit) -> bool {
        let Some(settings) = self.settings.as_mut().filter(|settings| settings.on) else {
            return false;
        };
        let before = settings.clone();
        match edit {
            HeadsetEdit::Sidetone { on } => settings.sidetone = Some(on),
            HeadsetEdit::AutoOff { minutes } => settings.auto_off = Some(minutes),
            HeadsetEdit::VoicePrompts { on } => settings.voice_prompts = Some(on),
            HeadsetEdit::MicrophoneMuted { muted } => settings.microphone_muted = Some(muted),
            HeadsetEdit::Unknown => return false,
        }
        *settings != before
    }

    /// What sets the headset as it was when the page opened.
    fn undo(&self) -> Vec<HeadsetEdit> {
        let (Some(opened), Some(now)) = (&self.opened, &self.settings) else {
            return Vec::new();
        };
        if !now.on {
            return Vec::new();
        }
        [
            opened
                .sidetone
                .filter(|_| opened.sidetone != now.sidetone)
                .map(|on| HeadsetEdit::Sidetone { on }),
            opened
                .auto_off
                .filter(|_| opened.auto_off != now.auto_off)
                .map(|minutes| HeadsetEdit::AutoOff { minutes }),
            opened
                .voice_prompts
                .filter(|_| opened.voice_prompts != now.voice_prompts)
                .map(|on| HeadsetEdit::VoicePrompts { on }),
            opened
                .microphone_muted
                .filter(|_| opened.microphone_muted != now.microphone_muted)
                .map(|muted| HeadsetEdit::MicrophoneMuted { muted }),
        ]
        .into_iter()
        .flatten()
        .collect()
    }

    fn card(&self, name: Option<&str>, battery: Option<&Battery>) -> HeadsetSettingsCard {
        let settings = self.settings.clone().unwrap_or_default();
        let switch = |value: Option<bool>| value.map_or(-1, i32::from);
        HeadsetSettingsCard {
            present: name.is_some(),
            name: crate::view::gear::model_name(name.unwrap_or_default()).into(),
            read: self.settings.is_some(),
            on: settings.on,
            error: self.error.as_str().into(),
            percent: battery.and_then(|battery| battery.percent).map_or(-1, i32::from),
            charging: battery.is_some_and(|battery| {
                matches!(
                    battery.charging,
                    Charge::Charging | Charge::ChargingSlowly | Charge::Full
                )
            }),
            sidetone: switch(settings.sidetone),
            auto_off: settings.auto_off.map_or(-1, i32::from),
            voice: switch(settings.voice_prompts),
            muted: switch(settings.microphone_muted),
            unplugged: settings.microphone_plugged == Some(false),
        }
    }

    fn delays(&self) -> Vec<i32> {
        let mut delays = DELAYS.to_vec();
        delays.extend(self.settings.as_ref().and_then(|settings| settings.auto_off));
        delays.sort_unstable();
        delays.dedup();
        delays.into_iter().map(i32::from).collect()
    }
}

/// The headset whose settings Rigsapp can change, by its name: the page and the home card.
pub fn settable(state: &State) -> Option<&str> {
    state
        .inventory
        .iter()
        .find(|entry| entry.access(Feature::HeadsetSettings) == Some(Access::Stored))
        .map(|entry| entry.name.as_str())
}

impl Controller {
    /// The page opens.
    pub(crate) fn open_headset_page(&mut self) {
        self.headset_settings = HeadsetView::default();
        self.read_headset();
        self.show_headset();
    }

    /// The service is gone: nothing it said of the headset holds.
    pub(crate) fn forget_headset(&mut self) {
        self.headset_settings = HeadsetView::default();
        self.show_headset();
    }

    /// The service's state changed while the page shows. `plugged`: a headset came or went;
    /// `changed`: its settings may have changed (its mute button, switched on or off).
    pub(crate) fn follow_the_headset(&mut self, plugged: bool, changed: bool) {
        if plugged {
            self.headset_settings = HeadsetView::default();
            // Its two ends in Windows come and go with it.
            self.read_volumes();
            self.read_headset_sound();
        }
        if plugged || changed {
            self.read_headset();
        }
        // Its battery is in the state too.
        self.show_headset();
    }

    /// Asks for the headset's settings; the page keeps what it shows until the answer.
    pub(crate) fn read_headset(&self) {
        if self.home.settable_headset().is_some() {
            self.studio(RequestBody::HeadsetSettings);
        }
    }

    pub(crate) fn headset_answered(&mut self, request: &RequestBody, reply: ReplyBody) {
        if let Some(error) = self.headset_settings.receive(request, reply) {
            if let Some(window) = self.window.upgrade() {
                self.show_notice(&window, NoticeKind::HeadsetFailed, "", vec![error]);
            }
            // The page shows what was asked: back to what is.
            self.read_headset();
        }
        self.show_headset();
    }

    fn edit_headset(&mut self, edit: HeadsetEdit) {
        if self.headset_settings.show_ahead(edit) {
            self.headset_settings.waiting += 1;
            self.studio(RequestBody::EditHeadsetSettings { edit });
        }
        // Also when nothing changes: a switch the user moved goes back.
        self.show_headset();
    }

    fn undo_headset(&mut self) {
        for edit in self.headset_settings.undo() {
            self.edit_headset(edit);
        }
        self.undo_headset_sound();
    }

    /// What the PC does to its sound can be undone with the rest.
    pub(crate) fn show_headset_undo(&self, window: &crate::AppWindow) {
        let changed = self.sound_changed();
        let editor = window.global::<HeadsetEditor>();
        editor.set_can_undo(changed || !self.headset_settings.undo().is_empty());
        self.show_logitech_undo(window, changed);
    }

    pub(crate) fn show_headset(&mut self) {
        let Some(window) = self.window.upgrade() else {
            return;
        };
        let name = self.home.settable_headset();
        window.global::<Overview>().set_headset(name.unwrap_or_default().into());
        let editor = window.global::<HeadsetEditor>();
        let battery = name.and_then(|name| self.home.battery_of(name));
        editor.set_headset(self.headset_settings.card(name, battery));
        self.show_headset_undo(&window);
        let delays = self.headset_settings.delays();
        if editor.get_delays().iter().ne(delays.iter().copied()) {
            editor.set_delays(ModelRc::new(VecModel::from(delays)));
        }
    }
}

/// The headset page asks for everything through the `HeadsetEditor` global.
pub fn connect(window: &crate::AppWindow) {
    use crate::with_controller;

    let editor = window.global::<HeadsetEditor>();
    let edit = |edit| with_controller(|controller| controller.edit_headset(edit));
    editor.on_set_sidetone(move |on| edit(HeadsetEdit::Sidetone { on }));
    editor.on_set_voice(move |on| edit(HeadsetEdit::VoicePrompts { on }));
    editor.on_set_muted(move |muted| edit(HeadsetEdit::MicrophoneMuted { muted }));
    editor.on_set_auto_off(move |minutes| {
        if let Ok(minutes) = u8::try_from(minutes) {
            edit(HeadsetEdit::AutoOff { minutes });
        }
    });
    editor.on_undo(|| with_controller(Controller::undo_headset));
    editor.on_read_again(|| with_controller(|controller| controller.read_headset()));
    editor.on_retry(|| with_controller(Controller::open_headset_page));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings(sidetone: bool, auto_off: u8) -> HeadsetSettings {
        HeadsetSettings {
            name: "HyperX Cloud Alpha Wireless".to_owned(),
            on: true,
            sidetone: Some(sidetone),
            auto_off: Some(auto_off),
            ..HeadsetSettings::default()
        }
    }

    fn change(edit: HeadsetEdit) -> RequestBody {
        RequestBody::EditHeadsetSettings { edit }
    }

    #[test]
    fn an_older_answer_does_not_undo_the_latest_change() {
        let mut view = HeadsetView::default();
        view.receive(
            &RequestBody::HeadsetSettings,
            ReplyBody::HeadsetSettings(settings(false, 20)),
        );
        let first = HeadsetEdit::Sidetone { on: true };
        let second = HeadsetEdit::AutoOff { minutes: 30 };
        for edit in [first, second] {
            assert!(view.show_ahead(edit));
            view.waiting += 1;
        }
        // Read back before the second change: not shown.
        view.receive(&change(first), ReplyBody::HeadsetSettings(settings(true, 20)));
        assert_eq!(view.card(Some("h"), None).auto_off, 30);
        view.receive(&change(second), ReplyBody::HeadsetSettings(settings(true, 30)));
        assert_eq!((view.waiting, view.card(Some("h"), None).sidetone), (0, 1));
        assert!(!view.show_ahead(second), "already so");
    }

    #[test]
    fn undoing_sets_again_only_what_changed_since_the_page_opened() {
        let mut view = HeadsetView::default();
        view.receive(
            &RequestBody::HeadsetSettings,
            ReplyBody::HeadsetSettings(settings(false, 20)),
        );
        assert!(view.undo().is_empty());
        view.show_ahead(HeadsetEdit::AutoOff { minutes: 60 });
        assert_eq!(view.undo(), [HeadsetEdit::AutoOff { minutes: 20 }]);
        view.show_ahead(HeadsetEdit::Sidetone { on: true });
        for edit in view.undo() {
            view.show_ahead(edit);
        }
        assert_eq!(view.settings, view.opened);
    }

    #[test]
    fn a_refused_change_is_told_and_an_unread_headset_shows_why() {
        let mut view = HeadsetView::default();
        let error = || ReplyBody::Error {
            message: "no reply".to_owned(),
        };
        assert_eq!(view.receive(&RequestBody::HeadsetSettings, error()), None);
        let card = view.card(Some("h"), None);
        assert_eq!((card.read, card.error.as_str()), (false, "no reply"));
        assert!(!view.show_ahead(HeadsetEdit::Sidetone { on: true }), "not read");
        view.waiting = 1;
        assert_eq!(
            view.receive(&change(HeadsetEdit::Sidetone { on: true }), error()),
            Some("no reply".to_owned())
        );
    }

    #[test]
    fn unknown_settings_and_an_unusual_delay_are_shown_as_such() {
        let view = HeadsetView {
            settings: Some(settings(true, 45)),
            ..HeadsetView::default()
        };
        let card = view.card(Some("h"), None);
        assert_eq!((card.sidetone, card.voice, card.muted, card.percent), (1, -1, -1, -1));
        assert!(!card.unplugged, "not said");
        assert_eq!(view.delays(), [0, 10, 20, 30, 45, 60]);
    }

    #[test]
    fn a_headset_read_again_with_its_microphone_is_no_longer_unplugged() {
        let read = |plugged| {
            ReplyBody::HeadsetSettings(HeadsetSettings {
                microphone_plugged: Some(plugged),
                ..settings(false, 20)
            })
        };
        let mut view = HeadsetView::default();
        view.receive(&RequestBody::HeadsetSettings, read(false));
        assert!(view.card(Some("h"), None).unplugged);
        view.receive(&RequestBody::HeadsetSettings, read(true));
        assert!(!view.card(Some("h"), None).unplugged);
    }
}
