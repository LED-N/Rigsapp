//! Embeds every `devices/*.toml` file of the workspace into the library, so that supporting
//! a new device means adding a file, not editing code.

use std::fmt::Write as _;
use std::path::PathBuf;
use std::{env, fs};

fn main() {
    let manifest_dir = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").expect("set by cargo"));
    let devices_dir = manifest_dir
        .ancestors()
        .nth(2)
        .expect("the crate lives in <workspace>/crates/<name>")
        .join("devices");
    // Re-run when a file is added, removed or edited in `devices/`.
    println!("cargo::rerun-if-changed={}", devices_dir.display());

    let mut files: Vec<PathBuf> = fs::read_dir(&devices_dir)
        .unwrap_or_else(|error| panic!("cannot read {}: {error}", devices_dir.display()))
        .map(|entry| entry.expect("readable directory entry").path())
        .filter(|path| path.extension().is_some_and(|extension| extension == "toml"))
        .collect();
    files.sort();

    let mut generated = String::from("/// `(file name, TOML text)` of every built-in device description.\n");
    generated.push_str("pub(crate) static BUILTIN_DEVICE_FILES: &[(&str, &str)] = &[\n");
    for path in &files {
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .expect("UTF-8 file name");
        let full_path = path.to_str().expect("UTF-8 path");
        writeln!(generated, "    ({name:?}, include_str!({full_path:?})),").expect("writing to a String cannot fail");
    }
    generated.push_str("];\n");

    let out_file = PathBuf::from(env::var_os("OUT_DIR").expect("set by cargo")).join("builtin_devices.rs");
    fs::write(&out_file, generated).unwrap_or_else(|error| panic!("cannot write {}: {error}", out_file.display()));
}
