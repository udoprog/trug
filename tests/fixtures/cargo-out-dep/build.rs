// Writes a stylesheet the app links with data-cargo-package and data-cargo-out.
fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    let out = std::path::PathBuf::from(std::env::var("OUT_DIR").unwrap());
    std::fs::create_dir_all(out.join("sheets")).unwrap();
    std::fs::write(out.join("sheets/dep.css"), ".dep { color: blue }\n").unwrap();
}
