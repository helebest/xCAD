use std::path::Path;
use xcad_dwg_sandbox::build_xcad_simplex_shx;

fn main() {
    let out = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("assets")
        .join("fonts-open")
        .join("xcad-simplex.shx");
    if let Some(parent) = out.parent() {
        std::fs::create_dir_all(parent).expect("create assets/fonts-open");
    }
    let bytes = build_xcad_simplex_shx();
    std::fs::write(&out, &bytes).expect("write xcad-simplex.shx");
    println!("Wrote {} ({} bytes)", out.display(), bytes.len());
}
