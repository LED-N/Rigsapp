#[path = "../../scripts/windows_resources.rs"]
mod resources;

fn main() {
    resources::embed("rigsapp-pad", "Rigsapp controller engine");
    println!("cargo:rerun-if-changed=native");
    if std::env::var("CARGO_CFG_WINDOWS").is_err() {
        return;
    }
    let mut build = cc::Build::new();
    build
        .cpp(true)
        .std("c++20")
        .flag("/EHsc")
        .flag("/utf-8")
        .flag("/wd4828")
        .define("UNICODE", None)
        .define("_UNICODE", None)
        .include("native")
        .include("native/upstream")
        .include("native/vigem/include")
        .file("native/vigem/src/ViGEmClient.cpp")
        .file("native/bridge.cpp")
        .file("native/gamepads.cpp")
        .file("native/library.cpp");
    for name in [
        "hid/HidDevice",
        "steam/SteamController",
        "app/ControllerManager",
        "app/GameLibrary",
        "app/LauncherGames",
        "app/SteamAppLocator",
        "app/ProcessIdentity",
        "app/VirtualController",
        "app/KeyInput",
        "app/TrackpadInput",
        "app/TouchKeyboard",
        "app/InputInjection",
        "app/ViGEmBusInfo",
    ] {
        build.file(format!("native/upstream/{name}.cpp"));
    }
    build.compile("rigs_controllers");
    for lib in [
        "hid",
        "setupapi",
        "cfgmgr32",
        "ole32",
        "shell32",
        "comdlg32",
        "version",
        "shlwapi",
        "uuid",
        "advapi32",
        "user32",
        "windowsapp",
    ] {
        println!("cargo:rustc-link-lib={lib}");
    }
}
