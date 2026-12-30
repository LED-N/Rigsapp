//! The check for a new version of Rigsapp every few hours, unless the user turned it off. The
//! updater does it (`rigsapp-setup.exe`); the service only wakes it, and says when a
//! version is ready to install. Nothing is installed without the user.
use crate::app::{Notice, Wake};
use crate::words::pick;
use rigsapp_core::distribution::{self, MAINTENANCE, UpdateSettings, UpdateStatus, VERSION};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Between two looks at the user's choice and at the date of the last check (two small local
/// files): a service that runs for days must not wait for the next sign-in.
const PERIOD: Duration = Duration::from_secs(3600);

/// The version ready to install, if it is newer than this one.
fn ready() -> Option<String> {
    let version = UpdateStatus::load().ok()?.ready?;
    (distribution::version(&version).ok()? > distribution::version(VERSION).ok()?).then_some(version)
}

/// `wake` is called when a version becomes ready: [`notice`] then says it.
pub fn start(wake: Wake) {
    let Ok(exe) = std::env::current_exe() else { return };
    let setup = exe.with_file_name(MAINTENANCE);
    if !setup.is_file() {
        return;
    }
    let _ = std::thread::Builder::new().name("updates".into()).spawn(move || {
        loop {
            let now = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs();
            // The updater checks the user's choice, the date and that it is alone again itself.
            if UpdateSettings::load().is_ok_and(|s| s.automatic && !s.server.is_empty())
                && UpdateStatus::load().unwrap_or_default().due(now)
            {
                let catalog = || rigsapp_core::catalog::current().ok().map(|c| c.revision);
                let (known, offered) = (catalog(), ready());
                let _ = std::process::Command::new(&setup).arg("--check-automatic").status();
                if catalog() != known
                    && let Ok(mut client) = rigsapp_ipc::Client::connect("Rigsapp update")
                {
                    let _ = client.request(rigsapp_ipc::RequestBody::RefreshInventory);
                }
                // Said once per version: the home page keeps offering it.
                let found = ready();
                if found.is_some() && found != offered {
                    wake();
                }
            }
            std::thread::sleep(PERIOD);
        }
    });
}

pub fn notice() -> Option<Notice> {
    let version = distribution::label(&ready()?);
    Some(Notice::new(
        &pick(
            format!("RigsApp {version} is available"),
            format!("RigsApp {version} est disponible"),
        ),
        pick(
            "Click here: you can install it from the home page.",
            "Clique ici : tu pourras l’installer depuis l’accueil.",
        ),
    ))
}
