use std::{env, fs, path::Path};

fn main() {
    println!("cargo:rerun-if-changed=../assets/icons");
    let mut names: Vec<String> = fs::read_dir("../assets/icons")
        .expect("assets/icons missing")
        .filter_map(|e| e.ok())
        .filter_map(|e| {
            let p = e.path();
            if p.extension().and_then(|x| x.to_str()) == Some("png") {
                p.file_stem().and_then(|s| s.to_str()).map(str::to_owned)
            } else {
                None
            }
        })
        .collect();
    names.sort();
    let body: Vec<String> = names.iter().map(|n| format!("{n:?}")).collect();
    let src = format!("pub const ICON_NAMES: &[&str] = &[{}];\n", body.join(", "));
    let out = Path::new(&env::var("OUT_DIR").unwrap()).join("icon_names.rs");
    fs::write(out, src).unwrap();
}
