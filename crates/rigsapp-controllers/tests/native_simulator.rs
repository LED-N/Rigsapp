//! Link a separate test process with fake HID, ViGEm and keyboard/mouse sinks.
//! None of these test adapters are linked into rigsapp-pad.exe.
#![cfg(all(windows, target_env = "msvc", target_arch = "x86_64"))]

use std::fs;
use std::path::Path;
use std::process::Command;

#[test]
fn simulated_puck_xbox_and_playstation() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let native = root.join("native");
    let out = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("rigsapp-puck-{}", std::process::id()));
    fs::create_dir_all(&out).unwrap();
    let mut cl = cc::windows_registry::find("x86_64-pc-windows-msvc", "cl.exe").expect("MSVC");
    cl.current_dir(&out).args([
        "/nologo",
        "/std:c++20",
        "/EHsc",
        "/utf-8",
        "/DUNICODE",
        "/DRIGSAPP_SIMULATED_KEYS",
        "/D_UNICODE",
        "/Fe:rigsapp-sim.exe",
        "/MT",
        "/MP",
    ]);
    for p in [native.clone(), native.join("upstream"), native.join("vigem/include")] {
        cl.arg("/I").arg(p);
    }
    cl.arg(root.join("tests/simulator.cpp"));
    for file in [
        "steam/SteamController",
        "app/ControllerManager",
        "app/VirtualController",
        "app/KeyInput",
        "app/TrackpadInput",
    ] {
        cl.arg(native.join("upstream").join(format!("{file}.cpp")));
    }
    cl.args(["/link", "user32.lib", "advapi32.lib", "ole32.lib"]);
    let built = cl.output().unwrap();
    assert!(
        built.status.success(),
        "native test build:\n{}\n{}",
        String::from_utf8_lossy(&built.stdout),
        String::from_utf8_lossy(&built.stderr)
    );
    let test = Command::new(out.join("rigsapp-sim.exe"))
        .current_dir(&out)
        .output()
        .unwrap();
    for file in [
        "rigsapp-sim.exe",
        "simulator.obj",
        "SteamController.obj",
        "ControllerManager.obj",
        "VirtualController.obj",
        "KeyInput.obj",
        "TrackpadInput.obj",
    ] {
        let _ = fs::remove_file(out.join(file));
    }
    let _ = fs::remove_dir(out);
    assert!(
        test.status.success(),
        "native simulator:\n{}\n{}",
        String::from_utf8_lossy(&test.stdout),
        String::from_utf8_lossy(&test.stderr)
    );
}
