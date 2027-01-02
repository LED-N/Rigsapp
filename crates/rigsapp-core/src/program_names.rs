//! The names people give to programs, from those of their files.

/// What a game is called, from its program: the names of the well-known ones, or the
/// program's without what the engines add to it.
pub fn game_name(program: &str) -> String {
    const KNOWN: [(&str, &str); 22] = [
        ("cs2.exe", "Counter-Strike 2"),
        ("dota2.exe", "Dota 2"),
        ("VALORANT-Win64-Shipping.exe", "VALORANT"),
        ("FortniteClient-Win64-Shipping.exe", "Fortnite"),
        ("r5apex.exe", "Apex Legends"),
        ("r5apex_dx12.exe", "Apex Legends"),
        ("League of Legends.exe", "League of Legends"),
        ("RocketLeague.exe", "Rocket League"),
        ("Overwatch.exe", "Overwatch 2"),
        ("GTA5.exe", "GTA V"),
        ("GTA5_Enhanced.exe", "GTA V"),
        ("RainbowSix.exe", "Rainbow Six Siege"),
        ("Minecraft.Windows.exe", "Minecraft"),
        ("javaw.exe", "Minecraft (Java)"),
        ("chrome.exe", "Chrome"),
        ("firefox.exe", "Firefox"),
        ("msedge.exe", "Edge"),
        ("obs64.exe", "OBS"),
        ("WINWORD.EXE", "Word"),
        ("EXCEL.EXE", "Excel"),
        ("POWERPNT.EXE", "PowerPoint"),
        ("Discord.exe", "Discord"),
    ];
    if let Some((_, name)) = KNOWN.iter().find(|(known, _)| known.eq_ignore_ascii_case(program)) {
        return (*name).to_owned();
    }
    let stem = program
        .len()
        .checked_sub(4)
        .filter(|&end| program.is_char_boundary(end) && program[end..].eq_ignore_ascii_case(".exe"))
        .map_or(program, |end| &program[..end]);
    stem.trim_end_matches("-Shipping").trim_end_matches("-Win64").to_owned()
}
/// Whether people talk to each other in it. With or without its `.exe`.
pub fn is_voice_chat(program: &str) -> bool {
    const TALK: [&str; 12] = [
        "discord",
        "discordptb",
        "discordcanary",
        "teamspeak3",
        "ts3client_win64",
        "teamspeak",
        "mumble",
        "teams",
        "ms-teams",
        "skype",
        "zoom",
        "whatsapp",
    ];
    let name = program.to_lowercase();
    TALK.contains(&name.strip_suffix(".exe").unwrap_or(&name))
}
