//! Compiles the window's `.slint` files into Rust (included by `slint::include_modules!()`),
//! with the translations of `lang/` bundled in the executable: Slint picks the one matching
//! Windows' language when the program starts (English otherwise, the texts as written).

#[path = "build_drawings.rs"]
mod drawings;
#[path = "../../scripts/windows_resources.rs"]
mod resources;

fn main() {
    resources::embed("Rigsapp", "Rigsapp");
    // It is started again as administrator to install a driver.
    resources::system_libraries_only();
    drawings::build();
    pictures();
    scenes();
    let config = slint_build::CompilerConfiguration::new()
        // The language's behaviour of Slint 1.19 (a new project has nothing older to keep).
        .with_edition((1, 19))
        // The few standard widgets used (scroll bar, the profile picker) in their dark look.
        .with_style("fluent-dark".into())
        .with_bundled_translations("lang")
        // A text is translated the same wherever it appears: no context per component.
        .with_default_translation_context(slint_build::DefaultTranslationContext::None);
    if let Err(error) = slint_build::compile_with_config("ui/app.slint", config) {
        // The diagnostics themselves were already printed by the compiler.
        panic!("the .slint files do not compile: {error}");
    }
}

/// The tables `src/pictures.rs` includes: every emoji of `emoji/` and every icon of `icons/` by
/// its name, in order.
fn pictures() {
    let table = |name: &str, folder: &str, end: &str| {
        println!("cargo::rerun-if-changed={folder}");
        let mut files: Vec<_> = std::fs::read_dir(std::path::absolute(folder).unwrap())
            .unwrap_or_else(|error| panic!("{folder}/: {error}"))
            .map(|file| file.unwrap().path())
            .filter(|file| file.extension().is_some_and(|own| own == end))
            .map(|file| (file.file_stem().unwrap().to_str().unwrap().to_owned(), file))
            .collect();
        files.sort();
        let rows: String = files
            .iter()
            .map(|(name, file)| format!("    ({name:?}, include_bytes!({file:?})),\n"))
            .collect();
        format!("static {name}: [(&str, &[u8]); {}] = [\n{rows}];\n", files.len())
    };
    let tables = table("EMOJIS", "emoji", "png") + &table("ICONS", "icons", "svg");
    let out = std::env::var("OUT_DIR").unwrap();
    std::fs::write(std::path::Path::new(&out).join("pictures.rs"), tables).unwrap();
}

/// The table `src/scene_art.rs` includes: the picture of each ready-made look, packed, in order.
fn scenes() {
    println!("cargo::rerun-if-changed=scenes");
    let mut files: Vec<_> = std::fs::read_dir("scenes")
        .expect("scenes/")
        .map(|file| file.unwrap().path())
        .filter(|file| file.extension().is_some_and(|own| own == "svg"))
        .collect();
    files.sort();
    let out = std::path::PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let rows: String = files
        .iter()
        .map(|file| {
            let name = file.file_stem().unwrap().to_str().unwrap();
            let packed = out.join(format!("scene-{name}"));
            std::fs::write(&packed, drawings::packed(&std::fs::read(file).unwrap())).unwrap();
            format!("    ({name:?}, include_bytes!({packed:?})),\n")
        })
        .collect();
    let table = format!("static PICTURES: [(&str, &[u8]); {}] = [\n{rows}];\n", files.len());
    std::fs::write(out.join("scenes.rs"), table).unwrap();
}
