// Writes the stylesheet index.html links with data-cargo-out.
fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    let out = std::path::PathBuf::from(std::env::var("OUT_DIR").unwrap());
    std::fs::write(out.join("generated.css"), ".generated { color: red }\n").unwrap();
}
