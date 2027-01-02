#[path = "../../scripts/windows_resources.rs"]
mod resources;
use std::{
    env, fs,
    path::{Path, PathBuf},
};

/// The VB-CABLE package, when `scripts/vb-cable.ps1` fetched it: embedded in the setup, which
/// checks its hash before using it.
fn vb_cable() {
    let folder = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").unwrap()).join("../../third_party/vb-cable");
    println!("cargo:rerun-if-changed={}", folder.display());
    let archive = folder.join("VBCABLE_Driver_Pack46.zip");
    let bytes = if archive.is_file() {
        fs::read(archive).unwrap()
    } else {
        println!("cargo:warning=no VB-CABLE package: this setup cannot install it (scripts/vb-cable.ps1)");
        Vec::new()
    };
    // Copied: the path of the source tree never enters the executable.
    fs::write(
        PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("vb-cable.zip"),
        bytes,
    )
    .unwrap();
}

/// The webcam's module, built before (`cargo build -p rigsapp-camera`): embedded in the setup,
/// which installs it. It is no file of the package: installed versions must be able to read the
/// packages of the next ones.
fn camera_module() {
    from_profile(
        "rigsapp_camera.dll",
        "cannot add the webcam's effects",
        "rigsapp-camera",
    );
}

/// The helper for the PC's fans, built before in the same way, and the setup of the driver it
/// needs, when `scripts/pawnio.ps1` fetched it.
fn fans() {
    from_profile("rigsapp-fans.exe", "cannot drive the PC's fans", "rigsapp-fans");
    let folder = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").unwrap()).join("../../third_party/pawnio");
    println!("cargo:rerun-if-changed={}", folder.display());
    let bytes = fs::read(folder.join("PawnIO_setup.exe")).unwrap_or_else(|_| {
        println!("cargo:warning=no PawnIO setup: this setup cannot drive the motherboard's fans (scripts/pawnio.ps1)");
        Vec::new()
    });
    fs::write(
        PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("PawnIO_setup.exe"),
        bytes,
    )
    .unwrap();
}

fn from_profile(file: &str, missing: &str, package: &str) {
    // <target>/<profile>/build/<crate>/out, or build/<crate>/<hash>/out with newer Cargos.
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let build = out.ancestors().find(|folder| folder.ends_with("build"));
    let profile = build.and_then(Path::parent).expect("Cargo's build folder");
    let library = profile.join(file);
    println!("cargo:rerun-if-changed={}", library.display());
    let bytes = fs::read(&library).unwrap_or_else(|_| {
        println!("cargo:warning=no {file}: this setup {missing} (cargo build -p {package}, with the same options, then again)");
        Vec::new()
    });
    fs::write(out.join(file), bytes).unwrap();
}

fn main() {
    vb_cable();
    camera_module();
    fans();
    resources::embed("rigsapp-setup", "Rigsapp Setup");
    resources::system_libraries_only();
}
