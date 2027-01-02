//! The webcam's background effects: puts Rigsapp's camera module where Windows' camera service
//! can load it, and names it for a webcam (`rigsapp_hid::camera_module`). Not a driver, but a
//! library for the whole PC: Windows asks for an administrator, once, when the user first chooses
//! a background on the Webcam page.
//!
//! A module that fails would keep the webcam from filming. So the webcam is tried before
//! anything changes, and again with the module, for longer: each kind of background in turn
//! while it films, then stopped and started again. If the pictures do not keep coming, or if
//! Windows did not load the module, everything is put back at once.
use super::os;
use crate::{Result, ensure};
use rigsapp_backdrop::{
    Picture, module,
    settings::{self, Effect},
};
use rigsapp_core::language::pick;
use rigsapp_core::{camera_use, single_instance, trusted};
use rigsapp_devices::webcam::{
    self,
    preview::{Preview, Problem},
};
use rigsapp_hid::camera_module;
use std::{
    fs,
    os::windows::process::CommandExt,
    path::PathBuf,
    process::{Command, Stdio},
    sync::mpsc,
    time::{Duration, Instant, SystemTime},
};
use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;

/// Empty in a build made before the module itself.
const MODULE: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/rigsapp_camera.dll"));
/// A webcam takes one or two seconds to start; the service, a little more the first time.
const PICTURE: Duration = Duration::from_secs(20);
/// While filming, a picture comes at least this often.
const SILENCE: Duration = Duration::from_secs(5);
/// How long each background is tried.
const EACH: Duration = Duration::from_millis(2500);
/// Windows' camera service: started again by the next program that films. It reads which modules
/// to load when it starts.
const SERVICE: &str = "FrameServer";
/// The one that watches over it.
const MONITOR: &str = "FrameServerMonitor";
/// How long a service may take to stop.
const STOP: Duration = Duration::from_secs(10);

pub fn installed() -> bool {
    camera_module::installed(&module::class_text()).is_some()
}

/// Asks Windows for an administrator, who then does the work: `on` with a webcam's path, or
/// `off` for all of them. Gives the exit code for the window: 0, [`module::REFUSED`], or a
/// failure ([`module::UNCHANGED`] or 1), which the administrator's side has explained.
pub fn ask(arguments: &[&str]) -> Result<i32> {
    // Device paths hold no quote; anything else is refused on the other side too.
    ensure(
        arguments.iter().all(|argument| !argument.contains('"')),
        "unexpected webcam",
    )?;
    if matches!(arguments, ["on", _])
        && let Some(folder) = settings::folder()
    {
        // What the trial needs, made by the user: an administrator's files would not be theirs
        // to change.
        if !folder.join("effect.txt").is_file() {
            settings::set_effect(&folder, Effect::Off)?;
        }
        if settings::picture(&folder).is_none()
            && let Some(picture) = Picture::from_rgba(1280, 720, &vec![128; 1280 * 720 * 4])
        {
            settings::set_picture(&folder, &picture)?;
        }
    }
    let quoted: Vec<String> = arguments.iter().map(|argument| format!("\"{argument}\"")).collect();
    let code = os::run_elevated(
        &std::env::current_exe()?,
        &format!("--camera-effects-elevated {}", quoted.join(" ")),
    )?;
    Ok(match code {
        None => module::REFUSED,
        Some(0) => 0,
        Some(code) if code == module::UNCHANGED as u32 => module::UNCHANGED,
        Some(_) => 1,
    })
}

/// The administrator's side. Says itself what went wrong, and gives its exit code.
pub fn run(arguments: &[&str]) -> Result<i32> {
    let _lock = single_instance::acquire(r"Local\Rigsapp.CameraSetup")?.ok_or("camera setup already running")?;
    let outcome = match arguments {
        ["on", path] => add(path),
        ["off"] => remove().map_err(|problem| {
            let problem = pick(
                format!("Some webcam effects couldn’t be removed. Try again from the Webcam page.\n\n{problem}"),
                format!(
                    "Les effets de la webcam n’ont pas tous été retirés. Réessaie depuis la page Webcam.\n\n{problem}"
                ),
            );
            (1, problem)
        }),
        _ => Err((1, "unknown camera option".into())),
    };
    if let Err((code, problem)) = outcome {
        os::error(&problem);
        return Ok(code);
    }
    Ok(0)
}

/// A failure comes with the exit code that tells the window how it left the webcam.
fn add(path: &str) -> std::result::Result<(), (i32, String)> {
    let unchanged = |problem: String| {
        let problem = pick(
            format!("The effects weren’t turned on, and nothing has changed.\n\n{problem}"),
            format!("Les effets n’ont pas été activés, et rien n’a changé.\n\n{problem}"),
        );
        (module::UNCHANGED, problem)
    };
    let camera = webcam::list()
        .map_err(|error| unchanged(error.to_string()))?
        .into_iter()
        .find(|camera| camera.path == path)
        .ok_or_else(|| {
            unchanged(
                pick(
                    "This webcam is no longer plugged in.",
                    "Cette webcam n’est plus branchée.",
                )
                .to_owned(),
            )
        })?;
    if MODULE.is_empty() {
        return Err(unchanged(
            pick(
                "This version of Rigsapp was built without the webcam module.",
                "Cette version de Rigsapp a été construite sans le module de la webcam.",
            )
            .to_owned(),
        ));
    }
    let class = module::class_text();
    // Installed again: from a webcam as it was, to tell its own troubles from the module's.
    if camera_module::attached(&camera.path, &class).unwrap_or(false) {
        let _ = camera_module::detach(Some(&camera.path), &class);
        stop_services();
    }
    wake(&camera.path).map_err(unchanged)?;
    let before = trace();
    let outcome = (|| -> Result<()> {
        stop_services();
        let file = place()?;
        camera_module::install(&class, &file)?;
        camera_module::attach(&camera.path, &class)?;
        stop_services();
        try_backgrounds(&camera.path)?;
        first_picture(&camera.path)?;
        ensure(
            trace() != before,
            pick(
                "Windows didn’t load the Rigsapp module.",
                "Windows n’a pas chargé le module de Rigsapp.",
            ),
        )
    })();
    if let Err(problem) = outcome {
        let back = camera_module::detach(Some(&camera.path), &class);
        stop_services();
        // Nothing stays behind, unless another webcam films through the module.
        if back.is_ok() && camera_module::used(&class).is_ok_and(|used| !used) {
            let _ = take_away(&class);
        }
        let back = match back {
            Ok(()) => pick(
                "Your webcam is back to how it was.",
                "Ta webcam a été remise comme avant.",
            )
            .to_owned(),
            Err(error) => pick(
                format!("Your webcam couldn’t be put back as it was ({error}): click “Restore the webcam”."),
                format!(
                    "Ta webcam n’a pas pu être remise comme avant ({error}) : clique sur « Remettre la webcam comme avant »."
                ),
            ),
        };
        // The user is told of the first problem; this one leaves the webcam ready to film.
        let _ = wake(&camera.path);
        let problem = pick(
            format!(
                "The effects couldn’t be turned on for “{}”. {back}\n\n{problem}",
                camera.name
            ),
            format!(
                "Les effets n’ont pas pu être activés sur « {} ». {back}\n\n{problem}",
                camera.name
            ),
        );
        return Err((1, problem));
    }
    Ok(())
}

/// Films one picture with the webcam as it is, after what a camera that does not start may
/// need: Windows' camera service stopped, then the webcam started again as if it had just been
/// plugged in (not while a program films with it).
fn wake(path: &str) -> std::result::Result<(), String> {
    if first_picture(path).is_ok() {
        return Ok(());
    }
    stop_services();
    let outcome = first_picture(path);
    if outcome.is_ok() || !camera_use::programs().is_empty() {
        return outcome;
    }
    let Some(device) = instance(path) else {
        return outcome;
    };
    if let Some(mut command) = system("pnputil.exe") {
        let _ = command
            .args(["/restart-device", &device])
            .stdout(Stdio::null())
            .status();
        std::thread::sleep(Duration::from_secs(2));
    }
    first_picture(path)
}

/// `USB\VID_046D&PID_0942&MI_00\7&…`, as `pnputil` wants it, from the path of an interface.
fn instance(path: &str) -> Option<String> {
    let name = path.strip_prefix(r"\\?\")?;
    Some(name[..name.rfind("#{")?].replace('#', r"\"))
}

pub fn remove() -> Result<()> {
    let class = module::class_text();
    let filmed: Vec<_> = webcam::list()
        .unwrap_or_default()
        .into_iter()
        .filter(|camera| camera_module::attached(&camera.path, &class).unwrap_or(false))
        .collect();
    stop_services();
    // The module stays as long as a webcam may still name it.
    camera_module::detach(None, &class)?;
    take_away(&class)?;
    stop_services();
    // The effects are gone either way: the window says it if the webcam still does not film.
    for camera in filmed {
        let _ = wake(&camera.path);
    }
    Ok(())
}

/// Removes the module itself, once no webcam names it.
fn take_away(class: &str) -> Result<()> {
    camera_module::uninstall(class)?;
    let folder = folder()?;
    if folder.is_dir() {
        crate::package::plain_dir(&folder)?;
        // Still held by a program that films? Nothing names it any more: harmless.
        let _ = fs::remove_dir_all(&folder);
        let _ = folder.parent().map(fs::remove_dir);
    }
    Ok(())
}

/// `C:\Program Files\Rigsapp\Camera`: only an administrator can change what the service loads.
fn folder() -> Result<PathBuf> {
    Ok(os::program_files()?.join("Rigsapp").join("Camera"))
}

/// One folder per version: a module still loaded never keeps the next one from being written.
fn place() -> Result<PathBuf> {
    let versions = folder()?;
    let own = versions.join(module::VERSION.to_string());
    fs::create_dir_all(&own)?;
    for folder in [versions.parent().ok_or("missing folder")?, &versions, &own] {
        crate::package::plain_dir(folder)?;
    }
    let file = own.join(module::FILE);
    if !fs::read(&file).is_ok_and(|there| trusted::digest(&there) == trusted::digest(MODULE)) {
        fs::write(&file, MODULE)?;
    }
    for old in fs::read_dir(&versions)?.flatten().filter(|entry| entry.path() != own) {
        let _ = fs::remove_file(old.path().join(module::FILE));
        let _ = fs::remove_dir(old.path());
    }
    Ok(file)
}

/// A program of Windows, without its console.
fn system(program: &str) -> Option<Command> {
    let root = PathBuf::from(std::env::var_os("SystemRoot")?);
    let mut command = Command::new(root.join("System32").join(program));
    command.creation_flags(CREATE_NO_WINDOW).stderr(Stdio::null());
    Some(command)
}

fn stop_services() {
    // `net` waits until the service has stopped. One that was not running is fine.
    for service in [MONITOR, SERVICE] {
        if let Some(mut command) = system("net.exe") {
            let _ = command.args(["stop", service, "/y"]).stdout(Stdio::null()).status();
        }
    }
    let until = Instant::now() + STOP;
    while running() {
        if Instant::now() < until {
            std::thread::sleep(Duration::from_millis(250));
            continue;
        }

        if let Some(mut command) = system("taskkill.exe") {
            let _ = command
                .args(["/F", "/FI", &format!("SERVICES eq {SERVICE}")])
                .stdout(Stdio::null())
                .status();
            std::thread::sleep(Duration::from_secs(1));
        }
        return;
    }
}

/// Whether the camera service still runs. Its state is not translated.
fn running() -> bool {
    system("sc.exe")
        .and_then(|mut command| command.args(["queryex", SERVICE]).output().ok())
        .is_some_and(|answer| hangs(&String::from_utf8_lossy(&answer.stdout)))
}

/// What `sc` says of a service that did not stop.
fn hangs(answer: &str) -> bool {
    answer.contains("RUNNING") || answer.contains("STOP_PENDING")
}

/// Films until a picture comes. It is not looked at, nor kept.
fn first_picture(path: &str) -> std::result::Result<(), String> {
    film(path, &[])
}

/// Films with each background in turn; the user's own is back at the end.
fn try_backgrounds(path: &str) -> std::result::Result<(), String> {
    let folder = settings::folder().ok_or("Dossier ProgramData introuvable.")?;
    let chosen = settings::effect(&folder);
    let outcome = film(
        path,
        &[
            Effect::Blur(60),
            Effect::Picture,
            Effect::Off,
            Effect::Picture,
            Effect::Blur(100),
            chosen,
        ],
    );
    let _ = settings::try_effect(&folder, chosen);
    outcome
}

fn film(path: &str, effects: &[Effect]) -> std::result::Result<(), String> {
    let (sender, news) = mpsc::channel();
    let preview = Preview::start(path, move |picture| {
        let _ = sender.send(picture.map(drop));
    })
    .map_err(|error| error.to_string())?;
    let mut outcome = news.recv_timeout(PICTURE);
    if let Some(folder) = settings::folder() {
        for effect in effects {
            settings::try_effect(&folder, *effect).map_err(|error| error.to_string())?;
            let until = Instant::now() + EACH;
            while matches!(outcome, Ok(Ok(()))) && Instant::now() < until {
                outcome = news.recv_timeout(SILENCE);
            }
        }
    }
    drop(preview);
    match outcome {
        Ok(Ok(())) => Ok(()),
        Ok(Err(Problem::Busy(code))) => {
            let programs = camera_use::programs();
            Err(if programs.is_empty() {
                pick(format!(
                    "Windows can’t start the webcam ({code}). If another program is using it (Discord, OBS, a browser…), close it; otherwise, unplug the webcam and plug it back in. Then try again."
                ), format!(
                    "Windows n’arrive pas à démarrer la webcam ({code}). Si un autre programme l’utilise (Discord, OBS, navigateur…), ferme-le ; sinon, débranche-la puis rebranche-la. Réessaie ensuite."
                ))
            } else {
                pick(format!("The webcam is in use by {}: close it, then try again.", programs.join(", ")), format!("La webcam est utilisée par {} : ferme-le, puis réessaie.", programs.join(", ")))
            })
        }
        Ok(Err(Problem::Denied)) => Err(
            pick("Windows doesn’t let desktop apps use the webcam: allow it in Settings > Privacy & security > Camera.", "Windows interdit la webcam aux applications de bureau : autorise-la dans Paramètres > Confidentialité > Caméra.")
                .to_owned(),
        ),
        Ok(Err(Problem::Gone)) => Err(pick("The webcam was unplugged.", "La webcam a été débranchée.").to_owned()),
        Ok(Err(Problem::Other(details))) => Err(pick(format!("The webcam gives no picture: {details}"), format!("La webcam ne donne pas d’image : {details}"))),
        Err(_) if effects.is_empty() => Err(pick("The webcam gave no picture for 20 seconds.", "La webcam n’a donné aucune image en 20 secondes.").to_owned()),
        Err(_) => Err(pick("The webcam’s picture stopped while the backgrounds were being tried.", "L’image de la webcam s’est arrêtée pendant l’essai des arrière-plans.").to_owned()),
    }
}

/// What the module writes when a program films through it: it has changed once it was loaded.
fn trace() -> Option<(u64, SystemTime)> {
    let file = fs::metadata(settings::folder()?.join("module.log")).ok()?;
    Some((file.len(), file.modified().ok()?))
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_service_that_did_not_stop_is_seen() {
        let answer = |state| format!("SERVICE_NAME: FrameServer\r\n        ÉTAT               : {state}\r\n");
        assert!(super::hangs(&answer("4  RUNNING")));
        assert!(super::hangs(&answer("3  STOP_PENDING")));
        assert!(!super::hangs(&answer("1  STOPPED")));
        assert!(!super::hangs("[SC] EnumQueryServicesStatus:OpenService 1060"));
    }

    #[test]
    fn a_webcam_is_named_as_pnputil_wants_it() {
        let path = r"\\?\usb#vid_046d&pid_0942&mi_00#7&1&0&0000#{e5323777-f976-4f5b-9b55-b94699c46e44}\global";
        assert_eq!(
            super::instance(path).as_deref(),
            Some(r"usb\vid_046d&pid_0942&mi_00\7&1&0&0000")
        );
        assert_eq!(super::instance("demo"), None);
    }
}
