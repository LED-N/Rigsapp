//! Run the packaged executable to install. The embedded stub also manages updates.
#![cfg_attr(windows, windows_subsystem = "windows")]
#[cfg(windows)]
fn main() -> std::process::ExitCode {
    use rigsapp_release::{channel, setup};
    let args: Vec<_> = std::env::args().skip(1).collect();
    let args: Vec<_> = args.iter().map(String::as_str).collect();
    match setup::run(&args) {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            if !matches!(args.as_slice(), ["--check-automatic" | "--check" | "--verify"]) {
                setup::failure(&e.to_string());
            }
            if e.is::<channel::NothingPublished>() {
                return channel::NOTHING_PUBLISHED.into();
            }
            std::process::ExitCode::FAILURE
        }
    }
}
#[cfg(not(windows))]
fn main() {
    eprintln!("Rigsapp setup requires Windows.")
}
