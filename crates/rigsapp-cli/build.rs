#[path = "../../scripts/windows_resources.rs"]
mod resources;

fn main() {
    resources::embed("rigsapp-cli", "RigsApp diagnostics");
}
