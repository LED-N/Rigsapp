//! The setup's window (`ui/install.slint`). The setup started this program with
//! `--install`, from a temporary folder: nothing is installed yet, and nothing here writes
//! anywhere, not even in the log. It shows what the setup says and says what the user chose
//! (`rigsapp_core::setup_talk`).

use std::io;
use std::process::ExitCode;

use rigsapp_core::distribution;
use rigsapp_core::setup_talk::{Answer, Choices, Offer, Said, Step, hear, say};
use slint::{ComponentHandle, PlatformError, SharedString};

use crate::{InstallStage, InstallWindow, pictures, preferences};

pub fn run() -> ExitCode {
    let Ok(Some(Said::Offer(offer))) = hear(&mut io::stdin().lock()) else {
        return ExitCode::FAILURE;
    };
    match show(&offer) {
        Ok(()) => ExitCode::SUCCESS,
        Err(_) => ExitCode::FAILURE,
    }
}

fn show(offer: &Offer) -> Result<(), PlatformError> {
    let window = open(offer)?;
    window.on_leave(|| {
        let _ = slint::quit_event_loop();
    });
    window.on_browse(|| answer(&Answer::Browse { window: own_window() }));
    let weak = window.as_weak();
    window.on_install(move || {
        let Some(window) = weak.upgrade() else { return };
        window.set_stage(InstallStage::Files);
        answer(&Answer::Install(choices(&window)));
    });
    let weak = window.as_weak();
    std::thread::spawn(move || {
        while let Ok(Some(said)) = hear::<Said>(&mut io::stdin().lock()) {
            let _ = weak.upgrade_in_event_loop(move |window| heard(&window, said));
        }
        // The setup ended: nobody is left to answer. What went wrong stays readable.
        let _ = weak.upgrade_in_event_loop(|window| {
            if window.get_stage() != InstallStage::Failed {
                let _ = slint::quit_event_loop();
            }
        });
    });
    window.show()?;
    crate::dress_frame(window.window());
    centre(&window);
    slint::run_event_loop()?;
    window.hide()
}

/// The window as `offer` makes it, connected to nothing yet.
pub fn open(offer: &Offer) -> Result<InstallWindow, PlatformError> {
    let window = InstallWindow::new()?;
    preferences::translate();
    pictures::connect_glyphs(&window.global());
    window.set_brand(crate::brand());
    window.set_version(distribution::label(&offer.version).into());
    window.set_replaces(distribution::label(offer.replaces.as_deref().unwrap_or_default()).into());
    window.set_cable_there(offer.cable);
    window.set_running(offer.running);
    window.set_startup(offer.startup);
    window.set_folder(folder_text(&offer.folder));
    Ok(window)
}

/// In the middle of the screen, as a setup's window is expected.
fn centre(window: &InstallWindow) {
    use slint::winit_030::WinitWindowAccessor;
    window.window().with_winit_window(|window| {
        let Some(screen) = window.current_monitor() else { return };
        let (own, whole, corner) = (window.outer_size(), screen.size(), screen.position());
        window.set_outer_position(slint::winit_030::winit::dpi::PhysicalPosition::new(
            corner.x + whole.width.saturating_sub(own.width).cast_signed() / 2,
            corner.y + whole.height.saturating_sub(own.height).cast_signed() / 2,
        ));
    });
}

fn folder_text(folder: &std::path::Path) -> SharedString {
    folder.display().to_string().into()
}

pub fn choices(window: &InstallWindow) -> Choices {
    Choices {
        cable: window.get_cable_there() && window.get_cable(),
        startup: window.get_startup(),
        desktop: window.get_desktop(),
        window: own_window(),
    }
}

pub fn heard(window: &InstallWindow, said: Said) {
    match said {
        Said::Folder(folder) => window.set_folder(folder_text(&folder)),
        Said::Doing(step) => window.set_stage(match step {
            Step::Files => InstallStage::Files,
            Step::Cable => InstallStage::Cable,
            Step::Start => InstallStage::Starting,
        }),
        Said::Failed(problem) => {
            window.set_problem(problem.into());
            window.set_stage(InstallStage::Failed);
        }
        Said::Done => {
            // The window that opens next may come to the front.
            let_others_forward();
            let _ = slint::quit_event_loop();
        }
        Said::Offer(_) => {}
    }
}

/// The setup, gone meanwhile, is noticed by the thread that listens to it.
fn answer(answer: &Answer) {
    let_others_forward();
    let _ = say(&mut io::stdout().lock(), answer);
}

#[cfg(windows)]
use crate::foreground::{let_others_forward, own_window};
#[cfg(not(windows))]
fn let_others_forward() {}
#[cfg(not(windows))]
fn own_window() -> isize {
    0
}
