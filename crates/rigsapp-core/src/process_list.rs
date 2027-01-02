//! The running processes: their ID and executable name, and waiting for one to end.

#[cfg(windows)]
mod win32;

/// A running process.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Process {
    pub id: u32,
    /// Snapshot of the parent (which may already have exited).
    pub parent_id: u32,
    /// Executable name, e.g. `lghub_agent.exe`.
    pub name: String,
}

/// What a process uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Usage {
    /// Its own memory, in bytes.
    pub memory: u64,
    /// The processor's time since it started.
    pub busy: std::time::Duration,
}

/// The part of Edge that shows web pages inside other programs.
const EMBEDDED_BROWSER: &str = "msedgewebview2";

/// Whether this program is Edge working inside another one, whose name the user knows.
pub fn is_embedded_browser(name: &str) -> bool {
    let end = EMBEDDED_BROWSER.len();
    name.get(..end)
        .is_some_and(|start| start.eq_ignore_ascii_case(EMBEDDED_BROWSER))
        && (name.len() == end || name[end..].eq_ignore_ascii_case(".exe"))
}

/// The program that process `id` works for, when it is Edge inside another program. `None`: it
/// ended, or Windows itself started it.
pub fn embedding_program(processes: &[Process], mut id: u32) -> Option<&Process> {
    const WINDOWS: [&str; 3] = ["explorer.exe", "svchost.exe", "RuntimeBroker.exe"];
    // Edge has processes of its own under the first one.
    for _ in 0..8 {
        let process = processes.iter().find(|process| process.id == id)?;
        if !is_embedded_browser(&process.name) {
            return (!WINDOWS.iter().any(|name| name.eq_ignore_ascii_case(&process.name))).then_some(process);
        }
        id = process.parent_id;
    }
    None
}

#[cfg(windows)]
pub use win32::{program_file, running_processes, usage, wait_for_exit};

/// Process enumeration is only implemented on Windows; elsewhere nothing is reported.
#[cfg(not(windows))]
pub fn running_processes() -> std::io::Result<Vec<Process>> {
    Ok(Vec::new())
}

/// Elsewhere than on Windows, nothing is known.
#[cfg(not(windows))]
pub fn program_file(_id: u32) -> Option<std::path::PathBuf> {
    None
}

/// Elsewhere than on Windows, nothing is known.
#[cfg(not(windows))]
pub fn usage(_id: u32) -> Option<Usage> {
    None
}

/// Waits at most `timeout` for process `id` to end; `true` once it has (or no longer exists).
/// Elsewhere than on Windows, says it has.
#[cfg(not(windows))]
pub fn wait_for_exit(_id: u32, _timeout: std::time::Duration) -> std::io::Result<bool> {
    Ok(true)
}

#[cfg(all(test, windows))]
mod tests {
    use std::process::{Command, Stdio};
    use std::time::Duration;

    use super::*;

    #[test]
    fn this_very_process_uses_memory_and_time() {
        let usage = usage(std::process::id()).unwrap();
        assert!(usage.memory > 100_000);
        assert_eq!(super::usage(0), None);
    }

    #[test]
    fn waits_for_a_process_to_end() {
        // A process that ends by itself after about a second (`ping` waits 1 s between tries).
        let mut child = Command::new("ping")
            .args(["-n", "2", "127.0.0.1"])
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        assert!(
            !wait_for_exit(child.id(), Duration::from_millis(100)).unwrap(),
            "still running"
        );
        assert!(wait_for_exit(child.id(), Duration::from_secs(10)).unwrap(), "ended");
        child.wait().unwrap();
        // This one runs on.
        assert!(!wait_for_exit(std::process::id(), Duration::ZERO).unwrap());
    }
}

#[cfg(test)]
mod embedded_tests {
    use super::*;

    #[test]
    fn an_embedded_browser_goes_by_the_name_of_its_program() {
        let process = |id, parent_id, name: &str| Process {
            id,
            parent_id,
            name: name.into(),
        };
        let running = [
            process(4, 1, "explorer.exe"),
            process(10, 4, "Player.exe"),
            process(11, 10, "msedgewebview2.exe"),
            process(12, 11, "MSEdgeWebView2.exe"),
            process(20, 4, "msedgewebview2.exe"),
            process(30, 99, "msedgewebview2.exe"),
        ];
        let program = |id| embedding_program(&running, id).map(|process| process.id);
        assert_eq!([12, 11, 20, 30].map(program), [Some(10), Some(10), None, None]);
        assert!(is_embedded_browser("msedgewebview2") && !is_embedded_browser("msedge.exe"));
    }
}
