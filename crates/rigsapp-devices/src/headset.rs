//! A wireless headset's own settings: sidetone, automatic switch-off, voice prompts, mute.
//! For now, the HyperX headsets whose dongle takes them (`rigsapp_hid::hyperx`).
//!
//! The first such headset plugged in is the one read and set: two of them on one PC would be
//! two people's.

use rigsapp_hid::Transport;
use rigsapp_hid::hid_transport::HidTransport;
use rigsapp_hid::hyperx::{self, Dongle};
use rigsapp_hid::listing::HidList;

use crate::Error;
use crate::battery::dongle;
use crate::vendor;

pub use rigsapp_hid::hyperx::{MAX_AUTO_OFF, Setting, Settings};

/// A headset, and what it says of its settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Headset {
    pub name: String,
    /// `None`: switched off or out of range.
    pub settings: Option<Settings>,
    /// Its replies, raw: for the log, these headsets being tried from afar.
    pub replies: Vec<Vec<u8>>,
}

/// What [`change`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Changed {
    /// The headset after the change.
    pub headset: Headset,
    /// Its settings before.
    pub before: Settings,
    /// `false`: it had this value already, nothing was sent.
    pub sent: bool,
}

/// The settings of the headset plugged in. `None`: no headset that Rigsapp can set.
pub fn read() -> Result<Option<Headset>, Error> {
    let Some((name, mut dongle)) = open()? else {
        return Ok(None);
    };
    Ok(Some(read_from(name, &mut dongle)?))
}

/// Changes one setting of the headset plugged in, and reads it back.
pub fn change(setting: Setting) -> Result<Changed, Error> {
    let (name, mut dongle) = open()?.ok_or("no headset that Rigsapp can set is plugged in")?;
    change_on(name, &mut dongle, setting)
}

/// Why the headset could not be read or set, for the user: when its dongle does not answer while
/// HyperX's own program runs, that program is the first thing to close.
pub fn explain(error: &Error) -> String {
    explain_with(error, || vendor::running_vendor_app(hyperx::VENDOR_ID).ok().flatten())
}

fn explain_with(error: &Error, running: impl FnOnce() -> Option<&'static str>) -> String {
    let silent = matches!(
        error,
        Error::Hyperx(hyperx::Error::NotTaken { .. } | hyperx::Error::Timeout(_))
    );
    match silent.then(running).flatten() {
        Some(app) => format!("{app} is running: quit it, then try again ({error})"),
        None => error.to_string(),
    }
}

fn open() -> Result<Option<(&'static str, Dongle<HidTransport>)>, Error> {
    let list = HidList::of(dongle::wanted())?;
    let endpoint = hyperx::find_dongles(&list)
        .into_iter()
        .find(|endpoint| endpoint.dialect().has_settings());
    let Some(endpoint) = endpoint else {
        return Ok(None);
    };
    Ok(Some((
        endpoint.model.name,
        Dongle::new(endpoint.open()?, endpoint.dialect()),
    )))
}

fn read_from<T: Transport>(name: &str, dongle: &mut Dongle<T>) -> Result<Headset, Error> {
    let settings = dongle.settings()?;
    Ok(Headset {
        name: name.to_owned(),
        settings,
        replies: dongle.last_replies().to_vec(),
    })
}

fn change_on<T: Transport>(name: &str, dongle: &mut Dongle<T>, setting: Setting) -> Result<Changed, Error> {
    let before = dongle.settings()?.ok_or(hyperx::Error::HeadsetOff)?;
    let sent = dongle.set(setting)?;
    Ok(Changed {
        headset: read_from(name, dongle)?,
        before,
        sent,
    })
}

#[cfg(test)]
mod tests {
    use rigsapp_hid::fake::SimulatedHeadset;
    use rigsapp_hid::hyperx::Dialect;

    use super::*;

    fn dongle(headset: &SimulatedHeadset) -> Dongle<SimulatedHeadset> {
        Dongle::new(headset.clone(), Dialect::CloudAlpha)
    }

    #[test]
    fn a_change_reads_before_and_after() {
        let headset = SimulatedHeadset::cloud_alpha();
        let mut dongle = dongle(&headset);
        let changed = change_on("Headset", &mut dongle, Setting::AutoOff(30)).unwrap();
        assert!(changed.sent);
        assert_eq!(changed.before.auto_off, Some(20));
        assert_eq!(changed.headset.settings.unwrap().auto_off, Some(30));
        assert_eq!(headset.sent_settings(), [vec![0x21, 0xBB, 0x12, 30]]);

        // The same value again: nothing goes out.
        let same = change_on("Headset", &mut dongle, Setting::AutoOff(30)).unwrap();
        assert!(!same.sent);
        assert_eq!(headset.sent_settings().len(), 1);
    }

    #[test]
    fn a_silent_dongle_names_the_program_to_close() {
        let silent = Error::Hyperx(hyperx::Error::Timeout("21 BB 03".to_owned()));
        assert!(explain_with(&silent, || Some("HyperX NGENUITY")).starts_with("HyperX NGENUITY is running: quit it"));
        assert_eq!(explain_with(&silent, || None), silent.to_string());
        let off = Error::Hyperx(hyperx::Error::HeadsetOff);
        assert_eq!(explain_with(&off, || Some("HyperX NGENUITY")), off.to_string());
    }

    #[test]
    fn a_headset_that_is_off_is_read_as_such_and_never_set() {
        let headset = SimulatedHeadset::cloud_alpha();
        headset.switch(false);
        let mut dongle = dongle(&headset);
        assert_eq!(read_from("Headset", &mut dongle).unwrap().settings, None);
        let error = change_on("Headset", &mut dongle, Setting::Sidetone(false)).unwrap_err();
        assert!(matches!(error, Error::Hyperx(hyperx::Error::HeadsetOff)), "{error}");
        assert!(headset.sent_settings().is_empty());
    }
}
