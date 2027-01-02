//! The PC's own fans, which only an administrator may turn: puts Rigsapp's helper
//! (`rigsapp-fans.exe`) among Windows' services, and for the motherboard's fans the PawnIO
//! driver it talks to. Only when the user asks for it on the Fans page, after Windows' prompt.
//!
//! PawnIO is its author's signed setup, unchanged. It is removed with the helper when Rigsapp
//! put it there, and left alone when another program did.
use super::os;
use crate::{Result, ensure};
use rigsapp_core::language::pick;
use rigsapp_core::{single_instance, trusted};
use rigsapp_fans::{Helper, REFUSED, Request, installation};
use std::{
    fs,
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, Instant},
};
use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;

/// Both empty in a build made without them.
const HELPER: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/rigsapp-fans.exe"));
const DRIVER: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/PawnIO_setup.exe"));
const DRIVER_SHA256: &str = include_str!("../pawnio.sha256");
const PROGRAM: &str = "rigsapp-fans.exe";
const DRIVER_SETUP: &str = "PawnIO_setup.exe";
/// There when Rigsapp installed the driver.
const OURS: &str = "driver-installed-by-rigsapp";
const ANSWERS: Duration = Duration::from_secs(15);

pub fn installed() -> bool {
    installation::installed()
}

/// Asks Windows for an administrator, who then does the work: `board`, `graphics` or `off`.
/// Gives the exit code for the window: 0, [`REFUSED`], or 1, which was explained.
pub fn ask(arguments: &[&str]) -> Result<i32> {
    ensure(
        matches!(arguments, ["board" | "graphics" | "off"]),
        "unknown fan option",
    )?;
    let code = os::run_elevated(
        &std::env::current_exe()?,
        &format!("--fans-elevated {}", arguments.join(" ")),
    )?;
    Ok(match code {
        None => REFUSED,
        Some(0) => 0,
        Some(_) => 1,
    })
}

/// The administrator's side. Says itself what went wrong, and gives its exit code.
pub fn run(arguments: &[&str]) -> Result<i32> {
    let _lock = single_instance::acquire(r"Local\Rigsapp.FansSetup")?.ok_or("fan setup already running")?;
    let outcome = match arguments {
        ["board"] => add(true),
        ["graphics"] => add(false),
        ["off"] => remove(),
        _ => Err("unknown fan option".into()),
    };
    if let Err(problem) = outcome {
        let off = arguments == ["off"];
        os::error(&pick(
            format!(
                "Control of the PC’s fans couldn’t be turned {}. Your fans run as before.\n\n{problem}",
                if off { "off" } else { "on" }
            ),
            format!(
                "Le réglage des ventilateurs du PC n’a pas pu être {}. Tes ventilateurs tournent comme avant.\n\n{problem}",
                if off { "retiré" } else { "activé" }
            ),
        ));
        return Ok(1);
    }
    Ok(0)
}

/// Only an administrator writes there: a program run by the system must not be anyone's to change.
fn folder() -> Result<PathBuf> {
    Ok(os::program_files()?.join("Rigsapp").join("Fans"))
}

fn add(board: bool) -> Result<()> {
    ensure(
        !HELPER.is_empty() && (!board || !DRIVER.is_empty()),
        pick(
            "This version of Rigsapp was built without what the fans need.",
            "Cette version de Rigsapp a été construite sans ce qu’il faut pour les ventilateurs.",
        ),
    )?;
    let folder = folder()?;
    fs::create_dir_all(&folder)?;
    for folder in [folder.parent().ok_or("missing folder")?, &folder] {
        crate::package::plain_dir(folder)?;
    }
    let there = installed();
    let program = folder.join(PROGRAM);
    // What worked before, to put it back.
    let before = if there { fs::read(&program).ok() } else { None };
    let result = (|| -> Result<()> {
        // The one before gives the fans back, and frees its file.
        installation::remove()?;
        if board && !installation::driver_installed() {
            driver(&folder, "-install -silent")?;
            fs::write(folder.join(OURS), [])?;
        }
        // Stopped for Windows a moment before its program ends and frees the file.
        patiently(|| fs::write(&program, HELPER))?;
        installation::install(&program)?;
        answers(board)
    })();
    let Err(problem) = result else { return Ok(()) };
    // Nothing half done stays. What worked before is not taken away.
    if !there {
        let _ = remove();
        return Err(problem);
    }
    let back = before.is_some_and(|before| {
        let again = || -> Result<()> {
            installation::remove()?;
            patiently(|| fs::write(&program, &before))?;
            Ok(installation::install(&program)?)
        };
        again().is_ok()
    });
    let more = if back {
        pick(
            "The version you had before is back.",
            "La version que tu avais avant est remise en place.",
        )
    } else {
        pick(
            "The version you had before couldn’t be put back: turn fan control on again from the Fans page.",
            "La version que tu avais avant n’a pas pu être remise : active de nouveau le réglage depuis la page Ventilateurs.",
        )
    };
    Err(format!("{problem}\n\n{more}").into())
}

/// Tries for a few seconds.
fn patiently(mut action: impl FnMut() -> std::io::Result<()>) -> std::io::Result<()> {
    let until = Instant::now() + Duration::from_secs(5);
    loop {
        match action() {
            Err(_) if Instant::now() < until => std::thread::sleep(Duration::from_millis(100)),
            outcome => return outcome,
        }
    }
}

/// The helper answers, and sees the driver when it needs it.
fn answers(board: bool) -> Result<()> {
    let until = Instant::now() + ANSWERS;
    loop {
        let reply = Helper::connect().and_then(|mut helper| helper.ask(&Request::Read));
        match reply {
            Ok(reply) if board && reply.problem.as_deref() == Some("no-driver") => {
                return Err(pick("Windows didn’t load the driver.", "Windows n’a pas chargé le pilote.").into());
            }
            Ok(_) => return Ok(()),
            Err(error) if Instant::now() >= until => return Err(error.into()),
            Err(_) => std::thread::sleep(Duration::from_millis(300)),
        }
    }
}

pub fn remove() -> Result<()> {
    installation::remove()?;
    let folder = folder()?;
    if !folder.is_dir() {
        return Ok(());
    }
    crate::package::plain_dir(&folder)?;
    if folder.join(OURS).is_file() {
        if installation::driver_installed() {
            driver(&folder, "-uninstall -silent")?;
        }
        fs::remove_file(folder.join(OURS))?;
    }
    for name in [PROGRAM, rigsapp_fans::server::KEPT] {
        let file = folder.join(name);
        if file.exists() {
            let _ = patiently(|| fs::remove_file(&file));
        }
    }
    let _ = fs::remove_dir(&folder);
    // Fails when the webcam's module is still there.
    let _ = folder.parent().map(fs::remove_dir);
    Ok(())
}

/// Runs PawnIO's own setup.
fn driver(folder: &Path, arguments: &str) -> Result<()> {
    ensure(!DRIVER.is_empty(), "this build does not contain PawnIO")?;
    ensure(
        trusted::digest(DRIVER) == DRIVER_SHA256.trim(),
        "PawnIO's setup failed its integrity check",
    )?;
    let program = folder.join(DRIVER_SETUP);
    fs::write(&program, DRIVER)?;
    let status = Command::new(&program)
        .args(arguments.split(' '))
        .current_dir(folder)
        .creation_flags(CREATE_NO_WINDOW)
        .status();
    let _ = fs::remove_file(&program);
    let code = status?.code();
    // 3010: done, complete after a restart of Windows.
    ensure(
        matches!(code, Some(0 | 3010)),
        &pick(
            format!("The setup of the PawnIO driver failed (code {code:?})."),
            format!("L’installateur du pilote PawnIO a échoué (code {code:?})."),
        ),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_embedded_driver_is_the_reviewed_one() {
        assert_eq!(DRIVER_SHA256.trim().len(), 64);
        assert!(DRIVER.is_empty() || trusted::digest(DRIVER) == DRIVER_SHA256.trim());
    }
}
