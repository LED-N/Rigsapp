//! Embed the existing tray artwork and file version in every distributed binary.
//! The Windows SDK resource compiler is part of the same VS installation as MSVC.
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

// This file is also compiled by rigsapp-service at the workspace MSRV.
#[clippy::msrv = "1.85"]
#[allow(dead_code)]
#[path = "../crates/rigsapp-service/src/icon.rs"]
mod icon;

fn rc() -> PathBuf {
    for name in ["RC", "WindowsSdkVerBinPath"] {
        println!("cargo:rerun-if-env-changed={name}");
    }
    if let Some(exe) = env::var_os("RC") {
        return PathBuf::from(exe);
    }
    if let Some(dir) = env::var_os("WindowsSdkVerBinPath") {
        let path = Path::new(&dir).join("x64/rc.exe");
        if path.is_file() {
            return path;
        }
    }
    if let Some(root) = env::var_os("ProgramFiles(x86)") {
        let kits = PathBuf::from(root).join("Windows Kits/10/bin");
        let mut tools: Vec<_> = fs::read_dir(kits)
            .into_iter()
            .flatten()
            .flatten()
            .map(|entry| entry.path().join("x64/rc.exe"))
            .filter(|file| file.is_file())
            .collect();
        tools.sort();
        if let Some(tool) = tools.pop() {
            return tool;
        }
    }
    "rc.exe".into()
}

/// ICO entries are DIBs with a bottom-up color plane and 32-bit aligned AND mask.
fn icon_file(out: &Path) {
    let sizes = [16_u32, 20, 24, 32, 40, 48, 64, 96, 128];
    let mut directory = vec![0, 0, 1, 0, sizes.len() as u8, 0];
    let mut data = Vec::new();
    for size in sizes {
        let image = icon::rigsapp(size, icon::Look { problem: false });
        if size == 64 {
            fs::write(out.join("brand.rgba"), &image.rgba).unwrap();
        }
        let offset = 6 + 16 * sizes.len() + data.len();
        let stride = size.div_ceil(32) * 4;
        let length = size * (size * 4 + stride);
        directory.extend([size as u8, size as u8, 0, 0, 1, 0, 32, 0]);
        directory.extend((40 + length).to_le_bytes());
        directory.extend((offset as u32).to_le_bytes());
        for v in [40, size, size * 2, 1 | (32 << 16), 0, length, 0, 0, 0, 0] {
            data.extend(v.to_le_bytes());
        }
        for row in image.bgra().chunks_exact(size as usize * 4).rev() {
            data.extend(row);
        }
        for row in image.and_mask().chunks_exact(size.div_ceil(16) as usize * 2).rev() {
            data.extend(row);
            data.resize(data.len() + stride as usize - row.len(), 0);
        }
    }
    directory.extend(data);
    fs::write(out.join("brand.ico"), directory).unwrap();
}

/// Says that the program knows Windows 8 to 11: without it Windows refuses a layered (see-through)
/// window inside another one, which the batteries in the taskbar are. Nothing else changes: the
/// rights asked are those of any program.
const MANIFEST: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
  <trustInfo xmlns="urn:schemas-microsoft-com:asm.v3">
    <security><requestedPrivileges><requestedExecutionLevel level="asInvoker" uiAccess="false"/></requestedPrivileges></security>
  </trustInfo>
  <compatibility xmlns="urn:schemas-microsoft-com:compatibility.v1">
    <application>
      <supportedOS Id="{4a2f28e3-53b9-4441-ba9c-d69d4a4a6e38}"/>
      <supportedOS Id="{1f676c76-80e1-4239-95bb-83d0f6d0da78}"/>
      <supportedOS Id="{8e0f7a12-bfb3-4fe8-b9a5-48fd50a15a9a}"/>
    </application>
  </compatibility>
</assembly>
"#;

/// The program takes Windows' libraries from Windows' own folder alone, never from beside
/// itself: for those an administrator may run from a folder the user's programs can write in.
#[allow(dead_code)]
pub fn system_libraries_only() {
    if env::var("CARGO_CFG_TARGET_ENV").is_ok_and(|kind| kind == "msvc") {
        // LOAD_LIBRARY_SEARCH_SYSTEM32
        println!("cargo:rustc-link-arg-bins=/DEPENDENTLOADFLAG:0x800");
    }
}

#[allow(dead_code)] // Shared by several build scripts.
pub fn embed(binary: &str, description: &str) {
    if let Some(resource) = embed_with(binary, "exe", description, false) {
        println!("cargo:rustc-link-arg-bin={binary}={}", resource.display());
    }
}

/// As [`embed`], for a DLL.
#[allow(dead_code)] // Shared by several build scripts.
pub fn embed_library(library: &str, description: &str) {
    if let Some(resource) = embed_with(library, "dll", description, false) {
        println!("cargo:rustc-link-arg-cdylib={}", resource.display());
    }
}

/// As [`embed`], with [`MANIFEST`].
#[allow(dead_code)] // Shared by several build scripts.
pub fn embed_with_manifest(binary: &str, description: &str) {
    if let Some(resource) = embed_with(binary, "exe", description, true) {
        println!("cargo:rustc-link-arg-bin={binary}={}", resource.display());
    }
}

/// The compiled resources; `None` when building for another system.
fn embed_with(binary: &str, extension: &str, description: &str, manifest: bool) -> Option<PathBuf> {
    println!("cargo:rerun-if-changed=../../scripts/windows_resources.rs");
    println!("cargo:rerun-if-changed=../rigsapp-service/src/icon.rs");
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    icon_file(&out);
    env::var_os("CARGO_CFG_WINDOWS")?;
    let version = env!("CARGO_PKG_VERSION");
    let parts = [
        env!("CARGO_PKG_VERSION_MAJOR"),
        env!("CARGO_PKG_VERSION_MINOR"),
        env!("CARGO_PKG_VERSION_PATCH"),
        "0",
    ]
    .join(",");
    let mut resource = format!(
        r#"
1 ICON "brand.ico"
1 VERSIONINFO
FILEVERSION {parts}
PRODUCTVERSION {parts}
FILEFLAGSMASK 0x3fL
FILEFLAGS 0
FILEOS 0x40004L
FILETYPE 1
FILESUBTYPE 0
BEGIN
    BLOCK "StringFileInfo"
    BEGIN
        BLOCK "040904B0"
        BEGIN
            VALUE "CompanyName", "Rigsapp\0"
            VALUE "FileDescription", "{description}\0"
            VALUE "FileVersion", "{version}\0"
            VALUE "InternalName", "{binary}\0"
            VALUE "OriginalFilename", "{binary}.{extension}\0"
            VALUE "ProductName", "Rigsapp\0"
            VALUE "ProductVersion", "{version}\0"
        END
    END
    BLOCK "VarFileInfo"
    BEGIN
        VALUE "Translation", 0x0409, 1200
    END
END
"#
    );
    if manifest {
        fs::write(out.join("app.manifest"), MANIFEST).unwrap();
        resource.push_str("1 24 \"app.manifest\"\n");
    }
    fs::write(out.join("app.rc"), resource).unwrap();
    let status = Command::new(rc())
        .args(["/nologo", "/foapp.res", "app.rc"])
        .current_dir(&out)
        .status()
        .expect("Windows SDK rc.exe required");
    assert!(status.success(), "could not compile Windows resources");
    Some(out.join("app.res"))
}
