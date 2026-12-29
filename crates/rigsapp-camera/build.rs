#[path = "../../scripts/windows_resources.rs"]
mod resources;

fn main() {
    resources::embed_library("rigsapp_camera", "Rigsapp camera effects");
}
