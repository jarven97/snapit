use std::{fs, path::Path};

fn main() {
    let locales_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("locales");
    println!("cargo:rerun-if-changed={}", locales_dir.display());
    if let Ok(entries) = fs::read_dir(&locales_dir) {
        for entry in entries.flatten() {
            println!("cargo:rerun-if-changed={}", entry.path().display());
        }
    }
}
