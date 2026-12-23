use embed_manifest::manifest::{DpiAwareness, Setting};
use embed_manifest::{embed_manifest, new_manifest};

fn main() {
    // new_manifest() asks for comctl32 v6 and runs as the invoking user, so Windows does not
    // take the program for an installer that needs administrator rights.
    embed_manifest(
        new_manifest("Tidepull.Setup")
            .dpi_awareness(DpiAwareness::PerMonitorV2)
            .long_path_aware(Setting::Enabled),
    )
    .expect("embed manifest");
    println!("cargo:rerun-if-changed=build.rs");
}
