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

fn installed(root: &Path, version: &str) -> Result<PathBuf> {
    package::plain_dir(root)?;
    package::plain_dir(&root.join("versions"))?;
    let path = distribution::directory(root, version)?;
    ensure(
        package::verify_directory(&path)? == version,
        "installed version is inconsistent",
    )?;
    Ok(path)
}

fn plan(current: Option<&Installation>, target: &str, rollback: bool) -> Result<Installation> {
    let new = distribution::version(target)?;
    if rollback {
        ensure(
            current.and_then(|c| c.previous.as_deref()) == Some(target),
            "no previous release",
        )?;
    } else if let Some(old) = current {
        ensure(
            new >= distribution::version(&old.current)?,
            "use rollback to return to the last release",
        )?;
        if old.current == target {
            return Ok(old.clone());
        }
    }
    Ok(Installation {
        current: target.into(),
        previous: current.map(|c| c.current.clone()),
    })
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
    let previous = state.map(|s| installed(root, &s.current)).transpose()?;
    let existing = running()?;
    let registered = autostart::registered_command();
    let replace_startup = previous
        .as_ref()
        .is_some_and(|old| autostart::is_enabled(&old.join(SERVICE)))
        || existing.as_ref().is_some_and(|(_, path)| autostart::is_enabled(path));
    let startup = replace_startup || answered.is_some_and(|answered| answered.startup);
    if answered.is_none()
        && existing.is_some()
        && !os::confirm(pick(
            "RigsApp is about to restart. Your microphone will cut out for a moment, even during a call. Continue now?",
            "RigsApp va redémarrer. Ton micro sera coupé un instant, même pendant un appel. Continuer maintenant ?",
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
        if startup && autostart::is_enabled(&dest.join(SERVICE)) {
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
    let _ = forget_versions(root, next);
    let _ = channel::forget_installers(&next.current);
    Ok(())
}

/// The versions neither in use nor kept to go back to. As for removal, only signed releases
/// whose files all match, and nothing else in their folders.
fn forget_versions(root: &Path, state: &Installation) -> Result<()> {
    for entry in fs::read_dir(root.join("versions"))? {
        let name = entry?.file_name();
        let Some(name) = name.to_str() else { continue };
        if superseded(name, state)
            && let Ok(path) = installed(root, name)
        {
            package::remove_files(&path)?;
        }
    }
    Ok(())
}
fn superseded(name: &str, state: &Installation) -> bool {
    distribution::version(name).is_ok() && name != state.current && state.previous.as_deref() != Some(name)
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

/// Whether `target` can take the place of `old`: not older, and `old` signed by a publisher this
/// setup knows (it could not come back to it otherwise). The same version is only repaired.
fn replaceable(root: &Path, old: &Installation, target: &str) -> bool {
    old.current == target || (plan(Some(old), target, false).is_ok() && installed(root, &old.current).is_ok())
}

/// This file was opened: its window asks everything once, then shows what is done. Nothing is
/// written before, but the window itself in a temporary folder.
fn install(root: PathBuf, bytes: &[u8]) -> Result<()> {
    let pkg = Package::read(bytes)?;
    let old = Installation::load(&root)?;
    if let Some(old) = &old
        && !replaceable(&root, old, pkg.version())
    {
        os::info(pick(
            "Another version of RigsApp is on this PC, and this one can’t replace it (a trial version, for example).\n\nUninstall RigsApp in the installed apps of Windows, then open this file again. Choose No when asked about erasing your settings: you will find them again.",
            "Une autre version de RigsApp est sur ce PC, et celle-ci ne peut pas la remplacer (une version d’essai, par exemple).\n\nDésinstalle RigsApp dans les applications installées de Windows, puis ouvre ce fichier de nouveau. Réponds Non quand on te propose d’effacer tes réglages : tu les retrouveras.",
        ));
        return Ok(());
    }
    let next = plan(old.as_ref(), pkg.version(), false)?;
    let mut window = Window::open(
        &pkg,
        Offer {
            version: pkg.version().to_owned(),
            replaces: old.as_ref().map(|old| old.current.clone()),
            // Not asked again by updates: the Microphone page has its own button.
            cable: old.is_none() && cable::missing(),
            running: running()?.is_some(),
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
        format!("Go back to RigsApp {named} for this Windows account? Your profiles will be kept."),
        format!("Revenir à RigsApp {named} ? Tes profils sont gardés."),
    )) {
        let copies = Copies::of_the_user().map_or_else(|_| Vec::new(), |copies| copies.list());
        // What that version left when it was replaced.
        let copy = copies
            .into_iter()
            .find(|copy| copy.why == Why::Update && copy.version == previous)
            .filter(|_| {
                os::ask(pick(
                    "Put back your settings from before the update too?\n\nChoose No to keep today’s settings. Either way, RigsApp keeps a copy of them.",
                    "Remettre aussi tes réglages d’avant la mise à jour ?\n\nRéponds Non pour garder ceux d’aujourd’hui. Dans les deux cas, RigsApp en garde une copie.",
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
        "Uninstall RigsApp? The voice effects will stop. Your settings, profiles and backups will be kept.",
        "Désinstaller RigsApp ? Les effets sur ta voix s’arrêtent. Tes réglages, profils et sauvegardes sont gardés.",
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
    // Only signed releases whose manifest, version, paths and files all match.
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
                pick("\n\nThe webcam effects are still installed because permission wasn’t given. To remove them, reinstall RigsApp, then click “Restore the webcam” on the Webcam page.", "\n\nLes effets de la webcam restent installés, puisque l’autorisation n’a pas été donnée. Pour les retirer, réinstalle RigsApp puis clique sur « Remettre la webcam comme avant » dans la page Webcam."),
            );
        }
    }
    if fans::installed() {
        os::info(pick(
            "Control of the PC’s fans will also be removed: they go back to how they ran before RigsApp. Windows will ask for your permission.",
            "Le réglage des ventilateurs du PC va aussi être retiré : ils tournent de nouveau comme avant RigsApp. Windows te demandera une autorisation.",
        ));
        let _ = fans::ask(&["off"]);
        if fans::installed() {
            text.push_str(
                pick("\n\nFan control is still installed because permission wasn’t given. It no longer changes anything without RigsApp. To remove it, reinstall RigsApp, then click “Remove” on the Fans page.", "\n\nLe réglage des ventilateurs reste installé, puisque l’autorisation n’a pas été donnée. Il ne change plus rien sans RigsApp. Pour le retirer, réinstalle RigsApp puis clique sur « Retirer » dans la page Ventilateurs."),
            );
        }
    }
    if cable::installed().unwrap_or(false) {
        text.push_str(
            pick("\n\nThe VB-CABLE virtual microphone is still installed: remove it with its own program, in the installed apps of Windows.", "\n\nLe micro virtuel VB-CABLE reste installé : il se retire avec son propre programme, dans les applications installées de Windows."),
        );
    }
    let erase = os::confirm(pick(
        "Also erase your settings, profiles, macros, sounds and device backups from this PC?\n\nThis can’t be undone. Choose No if you might reinstall RigsApp.",
        "Effacer aussi tes réglages, profils, macros, sons et sauvegardes d’appareils de ce PC ?\n\nC’est définitif. Réponds Non si tu penses réinstaller RigsApp un jour.",
    ));
    let outcome = match erase.then(erase_settings) {
        None => pick(
            "RigsApp has been uninstalled. Your profiles and backups have been kept.",
            "RigsApp est désinstallé. Tes profils et tes sauvegardes sont gardés.",
        )
        .to_owned(),
        Some(Ok(())) => pick(
            "RigsApp has been uninstalled and your settings erased.",
            "RigsApp a été désinstallé et tes réglages sont effacés.",
        )
        .to_owned(),
        Some(Err(problem)) => pick(
            format!("RigsApp has been uninstalled, but some of your settings couldn’t be erased: {problem}"),
            format!("RigsApp a été désinstallé, mais une partie de tes réglages n’a pas pu être effacée : {problem}"),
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
        format!("Something went wrong. Close any other copy of RigsApp, then try again.\n\n{problem}"),
        format!("L’opération n’a pas abouti. Ferme les autres copies de RigsApp, puis réessaie.\n\n{problem}"),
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

    #[test]
    fn an_update_keeps_the_version_in_use_and_the_one_before() {
        let state = Installation {
            current: "0.4.0".into(),
            previous: Some("0.3.0".into()),
        };
        assert!(superseded("0.2.0", &state));
        for kept in ["0.4.0", "0.3.0", ".stage-0.5.0-12", "notes"] {
            assert!(!superseded(kept, &state), "{kept}");
        }
    }

    #[test]
    fn a_trial_version_is_not_replaced_but_said() {
        let old = |version: &str| Installation {
            current: version.into(),
            previous: None,
        };
        let nowhere = std::env::temp_dir().join(format!("rigsapp-trial-{}", std::process::id()));
        // Newer, or not signed by a known publisher (here: not even there).
        assert!(!replaceable(&nowhere, &old("0.3.0"), "0.1.0"));
        assert!(!replaceable(&nowhere, &old("0.1.0"), "0.2.0"));
        assert!(replaceable(&nowhere, &old("0.1.0"), "0.1.0"));
    }

    #[test]
    fn only_a_known_rollback_can_downgrade_and_reinstall_preserves_history() {
        let one = plan(None, "0.2.0", false).unwrap();
        let two = plan(Some(&one), "0.3.0", false).unwrap();
        assert_eq!(two.previous.as_deref(), Some("0.2.0"));
        let again = plan(Some(&two), "0.3.0", false).unwrap();
        assert_eq!(again.previous, two.previous);
        assert!(plan(Some(&two), "0.2.0", false).is_err());
        assert!(plan(Some(&two), "0.1.0", true).is_err());
        assert_eq!(
            plan(Some(&two), "0.2.0", true).unwrap().previous.as_deref(),
            Some("0.3.0")
        );
    }
}
