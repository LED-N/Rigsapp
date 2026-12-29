//! "Start with Windows": a value in the current user's `Run` key, which Windows reads at
//! sign-in. Per user, so no administrator rights are needed. Off unless the user turns it on.
//!
//! Known limit: Task Manager's "Startup apps" tab can turn the entry off without deleting it
//! (in an undocumented key). Rigsapp does not read that state yet.

use std::io;
use std::path::Path;

/// Where Windows looks for the programs to start at sign-in.
const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
/// Rigsapp's value in that key.
const VALUE_NAME: &str = "Rigsapp";

/// The command line Windows runs for `program`: its path in quotes (it may contain spaces).
pub fn command_for(program: &Path) -> String {
    format!("\"{}\"", program.display())
}

/// The command Windows runs for Rigsapp at sign-in, if any (it may be another copy of Rigsapp).
pub fn registered_command() -> Option<String> {
    Entry::RUN.command()
}

/// Whether Windows starts this very `program` at sign-in.
pub fn is_enabled(program: &Path) -> bool {
    Entry::RUN.is_enabled(program)
}

/// Makes Windows start `program` at sign-in (replacing any other copy of Rigsapp).
pub fn enable(program: &Path) -> io::Result<()> {
    Entry::RUN.enable(program)
}

/// Stops Windows from starting Rigsapp at sign-in. Nothing to do if it was not registered.
pub fn disable() -> io::Result<()> {
    Entry::RUN.disable()
}

/// Restore the exact previous per-user value if an activation failed.
#[cfg(windows)]
pub fn restore_registration(previous: Option<&str>) -> io::Result<()> {
    match previous {
        Some(text) => crate::registry::write_user_string(RUN_KEY, VALUE_NAME, text),
        None => disable(),
    }
}

/// Tests use a throwaway key instead of the Run value.
struct Entry<'a> {
    key: &'a str,
    value: &'a str,
}

impl Entry<'static> {
    const RUN: Self = Self {
        key: RUN_KEY,
        value: VALUE_NAME,
    };
}

impl Entry<'_> {
    fn command(&self) -> Option<String> {
        #[cfg(windows)]
        return crate::registry::read_user_string(self.key, self.value);
        #[cfg(not(windows))]
        return None;
    }

    /// Paths are not case-sensitive on Windows.
    fn is_enabled(&self, program: &Path) -> bool {
        self.command()
            .is_some_and(|command| command.eq_ignore_ascii_case(&command_for(program)))
    }

    fn enable(&self, program: &Path) -> io::Result<()> {
        #[cfg(windows)]
        return crate::registry::write_user_string(self.key, self.value, &command_for(program));
        #[cfg(not(windows))]
        return Err(io::Error::new(
            io::ErrorKind::Unsupported,
            format!("cannot start {} with the system", program.display()),
        ));
    }

    fn disable(&self) -> io::Result<()> {
        #[cfg(windows)]
        return crate::registry::delete_user_value(self.key, self.value);
        #[cfg(not(windows))]
        return Ok(());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quotes_the_program_path() {
        let program = Path::new(r"C:\Program Files\Rigsapp\rigsapp-service.exe");
        assert_eq!(
            command_for(program),
            r#""C:\Program Files\Rigsapp\rigsapp-service.exe""#
        );
    }

    #[cfg(windows)]
    #[test]
    fn turns_on_and_off_for_one_program() {
        let key = crate::registry::TestKey::new("autostart");
        let entry = Entry {
            key: &key.0,
            value: VALUE_NAME,
        };
        let program = Path::new(r"C:\Program Files\Rigsapp\rigsapp-service.exe");
        let other_copy = Path::new(r"D:\Old\rigsapp-service.exe");

        assert!(!entry.is_enabled(program));
        entry.disable().expect("turning off what is off is not an error");

        entry.enable(other_copy).unwrap();
        assert!(!entry.is_enabled(program), "another copy is registered, not this one");
        entry.enable(program).unwrap();
        assert!(entry.is_enabled(program));
        assert!(entry.is_enabled(Path::new(r"c:\program files\rigsapp\RIGSAPP-SERVICE.EXE")));
        assert!(!entry.is_enabled(other_copy));
        assert_eq!(entry.command(), Some(command_for(program)));

        entry.disable().unwrap();
        assert!(!entry.is_enabled(program));
        assert_eq!(entry.command(), None);
    }
}
