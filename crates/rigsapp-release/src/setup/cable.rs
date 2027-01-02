//! VB-CABLE, the virtual microphone other programs listen to. Its official package is embedded
//! as is; VB-Audio's own setup installs the driver, after Windows' prompt. Nothing here touches
//! a driver directly.
use super::os;
use crate::{Result, ensure};
use rigsapp_audio::{Direction, default_device, list_devices, virtual_cable_input};
use rigsapp_core::language::pick;
use rigsapp_core::{single_instance, trusted};
use std::{
    fs,
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, Instant},
};
use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;

/// Empty in a development build made without the package.
const PACKAGE: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/vb-cable.zip"));
const SHA256: &str = include_str!("../vb-cable.sha256");
const ARCHIVE: &str = "vb-cable.zip";
const PROGRAM: &str = "VBCABLE_Setup_x64.exe";
/// Install, without its window.
const SILENT: [&str; 2] = ["-i", "-h"];
/// This program, started again as administrator.
pub const ELEVATED: &str = "--install-cable-elevated";
/// Windows announces the new devices some time after the setup ends.
const APPEARS: Duration = Duration::from_secs(15);

pub fn installed() -> Result<bool> {
    Ok(virtual_cable_input(&list_devices()?).is_some())
}

/// This setup has it, and this PC does not.
pub fn missing() -> bool {
    !PACKAGE.is_empty() && !installed().unwrap_or(true)
}

/// Part of the first installation, chosen in its window: a refusal or a failure never stops it,
/// and success needs no message, since the Microphone page says what to do next.
pub fn with_the_rest() {
    if let Err(problem) = add(false) {
        os::error(&pick(
            format!(
                "The virtual microphone wasn’t installed. Rigsapp keeps installing; you can try again from the Microphone page.\n\n{problem}"
            ),
            format!(
                "Le micro virtuel n’a pas été installé. L’installation de Rigsapp continue ; tu pourras réessayer depuis la page Micro.\n\n{problem}"
            ),
        ));
    }
}

/// The button of the Microphone page.
pub fn install() -> Result<()> {
    add(true)
}

/// `tell`: says that it worked.
fn add(tell: bool) -> Result<()> {
    let _lock = single_instance::acquire(r"Local\Rigsapp.CableSetup")?.ok_or("cable setup already running")?;
    if installed()? {
        os::info(pick(
            "The virtual microphone is already installed. In your voice apps and games, choose “CABLE Output” as the microphone.",
            "Le micro virtuel est déjà installé. Dans tes applications vocales et tes jeux, choisis « CABLE Output » comme micro.",
        ));
        return Ok(());
    }
    ensure(!PACKAGE.is_empty(), "this build does not contain VB-CABLE")?;
    ensure(
        trusted::digest(PACKAGE) == SHA256.trim(),
        "VB-CABLE package failed integrity check",
    )?;
    match os::run_elevated(&std::env::current_exe()?, ELEVATED)? {
        // Refused at Windows' prompt.
        None => return Ok(()),
        Some(0) => {}
        Some(_) => return Err("VB-CABLE could not be unpacked".into()),
    }
    if !appeared() {
        os::info(pick(
            "The virtual microphone is installed. Restart Windows so that it shows up, then choose “CABLE Output” as the microphone in your voice apps and games.",
            "Le micro virtuel est installé. Redémarre Windows pour qu’il apparaisse, puis choisis « CABLE Output » comme micro dans tes applications vocales et tes jeux.",
        ));
        return Ok(());
    }
    if tell {
        os::info(pick(
            "The virtual microphone is installed. In your voice apps and games, choose “CABLE Output” as the microphone.",
            "Le micro virtuel est installé. Dans tes applications vocales et tes jeux, choisis « CABLE Output » comme micro.",
        ));
    }
    // Windows may make a new output its default one: every sound would go into the cable.
    let devices = list_devices()?;
    if default_device(&devices, Direction::Render).is_ok_and(|output| output.is_virtual_cable())
        && os::ask(pick(
            "Windows now sends your PC’s sound into the virtual microphone: you wouldn’t hear anything anymore. Open the Sound settings to choose your headset or speakers again?",
            "Windows envoie maintenant le son de ton PC dans le micro virtuel : tu n’entendrais plus rien. Ouvrir les paramètres Son pour rechoisir ton casque ou tes haut-parleurs ?",
        ))
    {
        Command::new(system("explorer.exe")?).arg("ms-settings:sound").spawn()?;
    }
    Ok(())
}

/// The administrator's side: unpacks and starts VB-Audio's setup where only an administrator
/// writes, so that no other program can swap it before it runs.
pub fn run() -> Result<()> {
    ensure(
        !PACKAGE.is_empty() && trusted::digest(PACKAGE) == SHA256.trim(),
        "VB-CABLE package failed integrity check",
    )?;
    let ours = os::program_files()?.join("Rigsapp");
    fs::create_dir_all(&ours)?;
    crate::package::plain_dir(&ours)?;
    let folder = ours.join(format!("Cable-{}", std::process::id()));
    // Fails if it exists: only a folder made here is used, then removed.
    fs::create_dir(&folder)?;
    let result = unpack(&folder);
    let _ = fs::remove_dir_all(&folder);
    // Only when nothing else of Rigsapp is there.
    let _ = fs::remove_dir(&ours);
    result
}

fn unpack(folder: &Path) -> Result<()> {
    fs::write(folder.join(ARCHIVE), PACKAGE)?;
    // Windows' own bsdtar reads zip archives (since Windows 10 1803).
    let unpacked = Command::new(system(r"System32\tar.exe")?)
        .args(["-xf", ARCHIVE])
        .current_dir(folder)
        .creation_flags(CREATE_NO_WINDOW)
        .status()?
        .success();
    let program = folder.join(PROGRAM);
    ensure(unpacked && program.is_file(), "VB-CABLE could not be unpacked")?;
    // Its exit code tells nothing sure: the new devices do.
    Command::new(&program).args(SILENT).current_dir(folder).status()?;
    Ok(())
}

fn system(name: &str) -> Result<PathBuf> {
    Ok(PathBuf::from(std::env::var_os("SystemRoot").ok_or("SystemRoot is not set")?).join(name))
}

fn appeared() -> bool {
    let deadline = Instant::now() + APPEARS;
    loop {
        if installed().unwrap_or(false) {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(500));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn the_embedded_package_is_the_reviewed_one() {
        assert_eq!(SHA256.trim().len(), 64);
        assert!(PACKAGE.is_empty() || trusted::digest(PACKAGE) == SHA256.trim());
    }
}
