#[path = "../../scripts/windows_resources.rs"]
mod resources;

fn main() {
    resources::embed_with_manifest("rigsapp-service", "Rigsapp");
}
