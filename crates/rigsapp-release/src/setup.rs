//! Per-user activation. Verification, extraction and user prompts precede the only
//! operation that can interrupt voice: asking the local service to quit gracefully.
mod cable;
mod camera;
mod fans;
mod os;
mod window;
use crate::{
    Result, channel, ensure,
    package::{self, MAX_PACKAGE, Package},
    versions::{forget, installed, is_trial, plan, replace},
};
use rigsapp_core::language::pick;
use rigsapp_core::{
    autostart,
    distribution::{self, CLI, GUI, Installation, MAINTENANCE, SERVICE, UpdateStatus},
    game_reports, process_list,
    settings_copies::{Copies, Why},
    setup_talk::{Offer, Said, Step},
    single_instance, storage, trusted,
};
use rigsapp_ipc::{Client, ClientError, RequestBody};
use std::{
    fs, io,
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};
use window::Window;
const CLIENT: &str = "Rigsapp Setup";
const WAIT: Duration = Duration::from_secs(12);

fn running() -> Result<Option<(Client, PathBuf)>> {
    match Client::connect_any_version(CLIENT) {
        Ok(client) => {
            let file = os::process_file(client.service_process_id().ok_or("service process unknown")?)?;
            ensure(
                file.file_name().is_some_and(|n| n.eq_ignore_ascii_case(SERVICE)),
                "unknown service",
            )?;
            Ok(Some((client, file)))
        }
        Err(ClientError::NotRunning) => Ok(None),
        Err(e) => Err(e.into()),
    }
}
fn stop(mut client: Client) -> Result<()> {
    let id = client.service_process_id().ok_or("no service PID")?;
    match client.request(RequestBody::Quit) {
        Ok(_) | Err(ClientError::Closed) => {}
        Err(e) => return Err(e.into()),
    }
    drop(client);
    ensure(process_list::wait_for_exit(id, WAIT)?, "service did not stop")
}
fn launch(dir: &Path) -> Result<()> {
    // The local client checks the protocol and waits for the named pipe.
    use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;
    let ok = Command::new(dir.join(CLI))
        .args(["service", "start"])
        .current_dir(dir)
        .creation_flags(CREATE_NO_WINDOW)
        .status()?
        .success();
    ensure(ok, "service did not start")?;
    let (_, service) = running()?.ok_or("service unavailable")?;
    ensure(
        service.canonicalize()? == dir.join(SERVICE).canonicalize()?,
        "another installation is active",
    )?;
    Command::new(dir.join(GUI)).current_dir(dir).spawn()?;
    Ok(())
}

/// What the user already answered in the setup's window.
struct Answered {
    startup: bool,
    desktop: bool,
}

/// `settings`: the copy of the settings to put back while nothing uses them. `answered`: `None`
/// if the user was not told yet that the microphone stops for a moment.
fn activate(
    root: &Path,
    state: Option<&Installation>,
    next: &Installation,
    settings: Option<&str>,
    answered: Option<&Answered>,
) -> Result<()> {
    let dest = installed(root, &next.current)?;
    // One that cannot be returned to (a trial) is only where the copy in use may be.
    let previous = state
        .map(|s| {
            if s.current == next.current || next.previous.as_ref() == Some(&s.current) {
                installed(root, &s.current)
            } else {
                Ok(distribution::directory(root, &s.current)?)
            }
        })
        .transpose()?;
    let existing = running()?;
    let registered = autostart::registered_command();
    // Whichever copy starts with Windows, one put there by hand included: two must not.
    let startup = answered.map_or(registered.is_some(), |answered| answered.startup);
    if answered.is_none()
        && existing.is_some()
        && !os::confirm(pick(
            "Rigsapp is about to restart. Your microphone will cut out for a moment, even during a call. Continue now?",
            "Rigsapp va redémarrer. Ton micro sera coupé un instant, même pendant un appel. Continuer maintenant ?",
        ))
    {
        return Ok(());
    }
    let old_process = existing.as_ref().map(|(_, path)| path.clone());
    if let Some((client, _)) = existing {
        stop(client)?
    }
    if let Some(state) = state
        && state.current != next.current
    {
        // Not a reason to stay on the version before.
        let _ = Copies::of_the_user().and_then(|copies| copies.make(Why::Update, &state.current));
    }
    let result = (|| -> Result<()> {
        if let Some(copy) = settings {
            Copies::of_the_user()?.restore(copy, state.map_or(&next.current, |state| &state.current))?;
        }
        os::register(&dest, &next.current, answered.is_some_and(|answered| answered.desktop))?;
        if startup {
            autostart::enable(&dest.join(SERVICE))?
        } else {
            autostart::disable()?
        }
        next.save(root)?;
        launch(&dest)?;
        Ok(())
    })();
    if let Err(problem) = result {
        // Never stop a different process just because our own activation failed.
        if let Ok(Some((client, path))) = running()
            && path == dest.join(SERVICE)
        {
            let _ = stop(client);
        }
        if let (Some(old), Some(path)) = (state, previous.as_ref()) {
            let _ = old.save(root);
            let _ = os::register(path, &old.current, false);
        } else {
            let _ = fs::remove_file(Installation::path(root));
            let _ = os::unregister();
        }
        if autostart::registered_command() != registered {
            let _ = autostart::restore_registration(registered.as_deref());
        }
        if let Some(path) = old_process {
            if let Some(old) = previous
                && old.join(SERVICE) == path
            {
                launch(&old)?
            } else if path.is_file() {
                Command::new(path).spawn()?;
            }
        }
        return Err(problem);
    }
    if let Ok(mut status) = UpdateStatus::load()
        && status.ready.as_ref() == Some(&next.current)
    {
        status.ready = None;
        let _ = status.save();
    }
    // The new version runs. A file still in use only stays until the next update.
    let _ = forget(root, next);
    let _ = channel::forget_installers(&next.current);
    Ok(())
}

/// The user just clicked "Install" in Rigsapp's window, which named the version. Only the warning
/// about the microphone is left to accept.
fn update(root: &Path, bytes: &[u8]) -> Result<()> {
    let pkg = Package::read(bytes)?;
    let old = Installation::load(root)?;
    let next = plan(old.as_ref(), pkg.version(), false)?;
    pkg.stage(root)?;
    activate(root, old.as_ref(), &next, None, None)
}

/// This file was opened: its window asks everything once, then shows what is done. Nothing is
/// written before, but the window itself in a temporary folder.
fn install(root: PathBuf, bytes: &[u8]) -> Result<()> {
    let pkg = Package::read(bytes)?;
    let old = Installation::load(&root)?;
    let next = match &old {
        None => Some(plan(None, pkg.version(), false)?),
        Some(old) => replace(&root, old, pkg.version()),
    };
    let Some(next) = next else {
        os::info(pick(
            "A newer version of Rigsapp is already on this PC, so nothing was changed.\n\nTo install this one anyway, uninstall Rigsapp in the installed apps of Windows, then open this file again. Choose No when asked about erasing your settings: you will find them again.",
            "Une version plus récente de Rigsapp est déjà sur ce PC : rien n’a été changé.\n\nPour installer celle-ci quand même, désinstalle Rigsapp dans les applications installées de Windows, puis ouvre ce fichier de nouveau. Réponds Non quand on te propose d’effacer tes réglages : tu les retrouveras.",
        ));
        return Ok(());
    };
    let mut window = Window::open(
        &pkg,
        Offer {
            version: pkg.version().to_owned(),
            replaces: old.as_ref().map(|old| {
                if is_trial(&old.current) && next.previous.is_none() && next.current != old.current {
                    // Its number would read as a later version.
                    pick("a trial version", "version d’essai").to_owned()
                } else {
                    old.current.clone()
                }
            }),
            // Not asked again by updates: the Microphone page has its own button.
            cable: old.is_none() && cable::missing(),
            running: running()?.is_some(),
            startup: autostart::registered_command().is_some(),
            folder: root.clone(),
        },
    )?;
    let Some((choices, folder)) = window.choices(root)? else {
        return Ok(());
    };
    let result = (|| {
        window.say(&Said::Doing(Step::Files));
        pkg.stage(&folder)?;
        // Before the first launch, which then finds the cable ready.
        if choices.cable {
            window.say(&Said::Doing(Step::Cable));
            cable::with_the_rest();
        }
        window.say(&Said::Doing(Step::Start));
        let answered = Answered {
            startup: choices.startup,
            desktop: choices.desktop,
        };
        activate(&folder, old.as_ref(), &next, None, Some(&answered))
    })();
    if let Err(problem) = result {
        window.failed(&problem.to_string());
    }
    Ok(())
}

fn rollback(root: &Path) -> Result<()> {
    let old = Installation::load(root)?.ok_or("not installed")?;
    let previous = old.previous.clone().ok_or("no previous version")?;
    let next = plan(Some(&old), &previous, true)?;
    let named = distribution::label(&previous);
    if os::confirm(&pick(
        format!("Go back to Rigsapp {named} for this Windows account? Your profiles will be kept."),
        format!("Revenir à Rigsapp {named} ? Tes profils sont gardés."),
    )) {
        let copies = Copies::of_the_user().map_or_else(|_| Vec::new(), |copies| copies.list());
        // What that version left when it was replaced.
        let copy = copies
            .into_iter()
            .find(|copy| copy.why == Why::Update && copy.version == previous)
            .filter(|_| {
                os::ask(pick(
                    "Put back your settings from before the update too?\n\nChoose No to keep today’s settings. Either way, Rigsapp keeps a copy of them.",
                    "Remettre aussi tes réglages d’avant la mise à jour ?\n\nRéponds Non pour garder ceux d’aujourd’hui. Dans les deux cas, Rigsapp en garde une copie.",
                ))
            });
        activate(
            root,
            Some(&old),
            &next,
            copy.as_ref().map(|copy| copy.name.as_str()),
            None,
        )?;
    }
    Ok(())
}

// One cache entry per build. A PID may be reused and cannot identify an executable.
// The system can clean its temporary files normally. Never execute an arbitrary
// pre-existing filename or delete files matching a wildcard.
fn removal_copy(stamp: &package::Stamp) -> PathBuf {
    std::env::temp_dir().join(format!("Rigsapp-Remove-{}.exe", stamp.sha256))
}
fn begin_uninstall(root: &Path) -> Result<()> {
    let state = Installation::load(root)?.ok_or("not installed")?;
    let active = installed(root, &state.current)?;
    let own = std::env::current_exe()?.canonicalize()?;
    ensure(
        own == active.join(MAINTENANCE).canonicalize()?,
        "launch removal from the installed copy",
    )?;
    // A mapped executable cannot be removed on Windows. The helper is an
    // identical, verified copy under the user's temporary files.
    let id = std::process::id();
    let bytes = trusted::read_bounded(&own, MAX_PACKAGE)?;
    let stamp = package::Stamp::from_bytes(&bytes);
    let helper = removal_copy(&stamp);
    package::restore_absent(&helper, &bytes, &stamp)?;
    package::verify_file(&helper, &stamp)?;
    Command::new(helper)
        .arg("--remove")
        .arg(id.to_string())
        .current_dir(std::env::temp_dir())
        .spawn()?;
    Ok(())
}
fn wait_for_programs(versions: &Path) -> Result<()> {
    let base = versions.canonicalize()?;
    let deadline = std::time::Instant::now() + WAIT;
    for process in process_list::running_processes()? {
        if process.id == std::process::id()
            || ![GUI, CLI, MAINTENANCE, SERVICE, distribution::PAD]
                .iter()
                .any(|name| process.name.eq_ignore_ascii_case(name))
        {
            continue;
        }
        let Ok(file) = os::process_file(process.id) else {
            continue;
        };
        if file.canonicalize().is_ok_and(|p| p.starts_with(&base)) {
            ensure(
                process_list::wait_for_exit(
                    process.id,
                    deadline.saturating_duration_since(std::time::Instant::now()),
                )?,
                "close the remaining Rigsapp windows and try again",
            )?;
        }
    }
    Ok(())
}

fn uninstall(root: &Path) -> Result<()> {
    let own = std::env::current_exe()?;
    let old = Installation::load(root)?.ok_or("not installed")?;
    let active = installed(root, &old.current)?;
    let stamp = package::Stamp::from_bytes(&trusted::read_bounded(&active.join(MAINTENANCE), MAX_PACKAGE)?);
    ensure(
        own.canonicalize()? == removal_copy(&stamp).canonicalize()?,
        "unexpected removal helper",
    )?;
    package::verify_file(&own, &stamp)?;
    if !os::confirm(pick(
        "Uninstall Rigsapp? The voice effects will stop. Your settings, profiles and backups will be kept.",
        "Désinstaller Rigsapp ? Les effets sur ta voix s’arrêtent. Tes réglages, profils et sauvegardes sont gardés.",
    )) {
        return Ok(());
    }
    if let Some((client, path)) = running()?
        && path.canonicalize()? == active.join(SERVICE).canonicalize()?
    {
        stop(client)?;
    }
    let versions = root.join("versions");
    wait_for_programs(&versions)?;
    if autostart::is_enabled(&active.join(SERVICE)) {
        autostart::disable()?;
    }
    os::unregister()?;
    // Only releases whose manifest, version, paths and files all match.
    // Unknown files and folders are always left alone.
    for entry in fs::read_dir(&versions)? {
        let entry = entry?;
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        if let Ok(path) = installed(root, &name) {
            package::remove_files(&path)?;
        }
    }
    fs::remove_file(Installation::path(root))?;
    let _ = fs::remove_dir(&versions);
    let _ = fs::remove_dir(root);
    // Of no use without Rigsapp, and in folders that are not its own.
    game_reports::remove();
    let mut text = String::new();
    if camera::installed() {
        os::info(pick(
            "The webcam background effects will also be removed: your webcam goes back to how it was. Windows will ask for your permission.",
            "Les effets de fond de la webcam vont aussi être retirés : ta webcam redevient comme avant. Windows te demandera une autorisation.",
        ));
        let _ = camera::ask(&["off"]);
        if camera::installed() {
            text.push_str(
                pick("\n\nThe webcam effects are still installed because permission wasn’t given. To remove them, reinstall Rigsapp, then click “Restore the webcam” on the Webcam page.", "\n\nLes effets de la webcam restent installés, puisque l’autorisation n’a pas été donnée. Pour les retirer, réinstalle Rigsapp puis clique sur « Remettre la webcam comme avant » dans la page Webcam."),
            );
        }
    }
    if fans::installed() {
        os::info(pick(
            "Control of the PC’s fans will also be removed: they go back to how they ran before Rigsapp. Windows will ask for your permission.",
            "Le réglage des ventilateurs du PC va aussi être retiré : ils tournent de nouveau comme avant Rigsapp. Windows te demandera une autorisation.",
        ));
        let _ = fans::ask(&["off"]);
        if fans::installed() {
            text.push_str(
                pick("\n\nFan control is still installed because permission wasn’t given. It no longer changes anything without Rigsapp. To remove it, reinstall Rigsapp, then click “Remove” on the Fans page.", "\n\nLe réglage des ventilateurs reste installé, puisque l’autorisation n’a pas été donnée. Il ne change plus rien sans Rigsapp. Pour le retirer, réinstalle Rigsapp puis clique sur « Retirer » dans la page Ventilateurs."),
            );
        }
    }
    if cable::installed().unwrap_or(false) {
        text.push_str(
            pick("\n\nThe VB-CABLE virtual microphone is still installed: remove it with its own program, in the installed apps of Windows.", "\n\nLe micro virtuel VB-CABLE reste installé : il se retire avec son propre programme, dans les applications installées de Windows."),
        );
    }
    let erase = os::confirm(pick(
        "Also erase your settings, profiles, macros, sounds and device backups from this PC?\n\nThis can’t be undone. Choose No if you might reinstall Rigsapp.",
        "Effacer aussi tes réglages, profils, macros, sons et sauvegardes d’appareils de ce PC ?\n\nC’est définitif. Réponds Non si tu penses réinstaller Rigsapp un jour.",
    ));
    let outcome = match erase.then(erase_settings) {
        None => pick(
            "Rigsapp has been uninstalled. Your profiles and backups have been kept.",
            "Rigsapp est désinstallé. Tes profils et tes sauvegardes sont gardés.",
        )
        .to_owned(),
        Some(Ok(())) => pick(
            "Rigsapp has been uninstalled and your settings erased.",
            "Rigsapp a été désinstallé et tes réglages sont effacés.",
        )
        .to_owned(),
        Some(Err(problem)) => pick(
            format!("Rigsapp has been uninstalled, but some of your settings couldn’t be erased: {problem}"),
            format!("Rigsapp a été désinstallé, mais une partie de tes réglages n’a pas pu être effacée : {problem}"),
        ),
    };
    let outcome = outcome + &text;
    os::info(&outcome);
    Ok(())
}

/// Everything Rigsapp kept for this Windows account. The devices keep what they were given.
fn erase_settings() -> io::Result<()> {
    let local = distribution::updates()?;
    let local = local
        .parent()
        .ok_or_else(|| io::Error::other("missing folder"))?
        .to_owned();
    for folder in [storage::folder()?, local] {
        // A link is not followed.
        match fs::symlink_metadata(&folder) {
            Ok(there) if there.is_dir() => fs::remove_dir_all(&folder)?,
            _ => {}
        }
    }
    Ok(())
}

pub fn run(args: &[&str]) -> Result<()> {
    match args {
        ["--check"] => return channel::check(false),
        ["--check-automatic"] => return channel::check(true),
        ["--verify"] => {
            let bytes = trusted::read_bounded(&std::env::current_exe()?, MAX_PACKAGE)?;
            return Package::read(&bytes)?.inspect();
        }
        ["--install-cable"] => return cable::install(),
        [cable::ELEVATED] => std::process::exit(i32::from(cable::run().is_err())),
        ["--camera-effects", rest @ ..] => std::process::exit(camera::ask(rest)?),
        ["--camera-effects-elevated", rest @ ..] => std::process::exit(camera::run(rest)?),
        ["--fans", rest @ ..] => std::process::exit(fans::ask(rest)?),
        ["--fans-elevated", rest @ ..] => std::process::exit(fans::run(rest)?),
        ["--remove", id] => {
            ensure(
                process_list::wait_for_exit(id.parse()?, WAIT)?,
                "installer still active",
            )?;
        }
        _ => {}
    }
    let _lock = single_instance::acquire(r"Local\Rigsapp.Setup")?.ok_or("setup already running")?;
    let root = distribution::root()?;
    match args {
        [] => install(root, &trusted::read_bounded(&std::env::current_exe()?, MAX_PACKAGE)?),
        ["--apply"] => update(&root, &channel::pending()?),
        ["--rollback"] => rollback(&root),
        ["--uninstall"] => begin_uninstall(&root),
        ["--remove", _] => uninstall(&root),
        _ => Err(io::Error::other("unknown setup option").into()),
    }
}

pub fn failure(problem: &str) {
    os::error(&pick(
        format!("Something went wrong. Close any other copy of Rigsapp, then try again.\n\n{problem}"),
        format!("L’opération n’a pas abouti. Ferme les autres copies de Rigsapp, puis réessaie.\n\n{problem}"),
    ))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn removal_helper_reuses_only_an_identical_stub() {
        let path = |bytes| removal_copy(&package::Stamp::from_bytes(bytes));
        assert_eq!(path(b"build1"), path(b"build1"));
        assert_ne!(path(b"build1"), path(b"build2"));
        assert_eq!(path(b"build1").parent().unwrap(), std::env::temp_dir());
    }
}
