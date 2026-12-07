use std::{env, fs};

/// Writes the checked-in v1 golden vector file from the engine's typed structs.
fn main() {
    let path = env::current_dir()
        .expect("current directory")
        .join("tests/vectors/v1/vectors.json");
    fs::create_dir_all(path.parent().unwrap()).expect("create vector directory");
    fs::write(&path, payment_engine::vectors::generate_json()).expect("write vectors");
    println!("wrote {}", path.display());
}
