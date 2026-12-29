//! Manual start. Discard both samples and any late result after cancellation,
//! changing input, leaving the page or closing the window.
use crate::{AppWindow, Calibration, Command, Controller, with_controller};
use rigsapp_audio::{
    calibration::{self, Problem, Suggestion},
    preset,
};
use slint::{ComponentHandle, Timer, TimerMode};
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicU32, Ordering},
};
use std::time::Duration;

#[derive(Default)]
pub struct Session {
    device: String,
    stop: Arc<AtomicBool>,
    progress: Timer,
    result: Option<Suggestion>,
}

impl Drop for Session {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

impl Controller {
    fn current_input(&self) -> Option<&str> {
        self.microphones
            .ids
            .get(self.microphones.chosen as usize)
            .map(String::as_str)
    }

    pub(crate) fn cancel_calibration(&mut self) {
        self.calibration = Session::default();
        if let Some(window) = self.window.upgrade() {
            let c = window.global::<Calibration>();
            c.set_busy(false);
            c.set_result("".into());
            c.set_milliseconds(0);
        }
    }

    pub(crate) fn check_calibration_device(&mut self) {
        if !self.calibration.device.is_empty()
            && (Some(self.calibration.device.as_str()) != self.current_input() || self.microphones.unplugged)
        {
            self.cancel_calibration();
        }
    }

    fn measure(&mut self) {
        self.cancel_calibration();
        let Some(window) = self.window.upgrade() else { return };
        let c = window.global::<Calibration>();
        let Some(id) = self
            .current_input()
            .filter(|_| !self.microphones.unplugged)
            .map(str::to_owned)
        else {
            c.set_result("device".into());
            return;
        };
        if window.get_demo() {
            c.set_result("ok".into());
            c.set_gain("+2.0".into());
            c.set_voice("-26.0".into());
            c.set_noise("-59.5".into());
            return;
        }
        self.calibration.device = id.clone();
        let stop = Arc::clone(&self.calibration.stop);
        let progress = Arc::new(AtomicU32::new(0));
        let current = Arc::clone(&progress);
        let weak = self.window.clone();
        self.calibration
            .progress
            .start(TimerMode::Repeated, Duration::from_millis(80), move || {
                if let Some(window) = weak.upgrade() {
                    window
                        .global::<Calibration>()
                        .set_milliseconds(current.load(Ordering::Relaxed) as i32);
                }
            });
        c.set_busy(true);
        if std::thread::Builder::new()
            .name("voice calibration".into())
            .spawn(move || {
                let result = calibration::measure(&id, &stop, &progress);
                let _ = slint::invoke_from_event_loop(move || {
                    with_controller(|controller| {
                        if !Arc::ptr_eq(&controller.calibration.stop, &stop) {
                            return;
                        }
                        controller.calibration.progress.stop();
                        let Some(window) = controller.window.upgrade() else {
                            return;
                        };
                        let c = window.global::<Calibration>();
                        c.set_busy(false);
                        match result {
                            Ok(s) => {
                                c.set_gain(format!("{:+.1}", s.gain).into());
                                c.set_voice(format!("{:.1}", s.voice).into());
                                c.set_noise(format!("{:.1}", s.noise).into());
                                controller.calibration.result = Some(s);
                                c.set_result("ok".into());
                            }
                            Err(problem) => c.set_result(
                                match problem {
                                    Problem::Cancelled => "",
                                    Problem::Clipped => "clip",
                                    Problem::TooQuiet => "quiet",
                                    Problem::NoSeparation => "noise",
                                    Problem::Unavailable => "device",
                                    Problem::Invalid => "invalid",
                                }
                                .into(),
                            ),
                        }
                    })
                });
            })
            .is_err()
        {
            self.cancel_calibration();
            c.set_result("device".into());
        }
    }

    fn use_measurement(&mut self) {
        let Some(window) = self.window.upgrade() else { return };
        let c = window.global::<Calibration>();
        if window.get_demo() {
            self.cancel_calibration();
            return;
        }
        self.check_calibration_device();
        let Some(result) = self.calibration.result.take() else {
            return;
        };
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let name = format!("{}{stamp}", rigsapp_audio::calibration::NAME_PREFIX);
        let Some(dir) = preset::user_preset_dir() else {
            c.set_result("invalid".into());
            return;
        };
        if preset::create_preset(&name, &result.preset, &dir).is_err() {
            c.set_result("invalid".into());
            return;
        }
        self.send(Command::ChoosePreset(name.clone()));
        self.send(Command::ReadPresets);
        c.set_saved_name(name.into());
        c.set_result("saved".into());
    }
}

pub fn connect(window: &AppWindow) {
    let c = window.global::<Calibration>();
    c.on_start(|| with_controller(Controller::measure));
    c.on_cancel(|| with_controller(Controller::cancel_calibration));
    c.on_use(|| with_controller(Controller::use_measurement));
}
