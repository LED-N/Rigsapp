//! What Windows knows the camera module by: said here once, for the module itself, the setup
//! that installs it and the window that shows whether it is there.

/// `{A2B077A3-6903-41B7-84C9-0CCF8228540B}`.
pub const CLASS: u128 = 0xa2b077a3_6903_41b7_84c9_0ccf8228540b;
pub const FILE: &str = "rigsapp_camera.dll";

/// To raise with each change of the module (or of this crate, which it holds): an installed
/// one with another number is offered an update. It is also the name of its folder.
pub const VERSION: u32 = 5;

/// How the setup ends when the user refused Windows' prompt; any other code but 0 is a failure,
/// after which the webcam films as before.
pub const REFUSED: i32 = 2;

/// How it ends when it stopped before changing anything: the webcam did not film as it was.
pub const UNCHANGED: i32 = 3;

/// [`CLASS`] as the registry writes it.
pub fn class_text() -> String {
    let hex = format!("{CLASS:032X}");
    format!(
        "{{{}-{}-{}-{}-{}}}",
        &hex[..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..]
    )
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_class_is_written_as_windows_does() {
        assert_eq!(super::class_text(), "{A2B077A3-6903-41B7-84C9-0CCF8228540B}");
    }
}
