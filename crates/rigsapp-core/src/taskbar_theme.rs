//! Whether Windows draws its taskbar light or dark (Settings, Personalization, Colours:
//! "Windows mode"), from the registry, only read. A missing value means dark: what Windows
//! does without it.

/// `true`: a light taskbar, on which text must be dark.
#[cfg(windows)]
pub fn is_light() -> bool {
    const KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize";
    crate::registry::read_user_dword(KEY, "SystemUsesLightTheme").is_some_and(|value| value != 0)
}

#[cfg(not(windows))]
pub fn is_light() -> bool {
    false
}
