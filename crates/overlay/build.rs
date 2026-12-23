//! Turns `assets/sprites/sprites.json` into the table that `src/pack.rs`
//! includes, with the PNG files embedded. Anything wrong with the pack stops
//! the build with a message that names the file and the field.

use std::path::PathBuf;

mod build_table;

fn main() {
    let root = PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").expect("cargo sets this"));
    let folder = root.join("assets").join("sprites");
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=build_table.rs");
    println!("cargo:rerun-if-changed={}", folder.display());
    let table = match build_table::table(&folder) {
        Ok(table) => table,
        Err(problem) => panic!("{}: {problem}", folder.join("sprites.json").display()),
    };
    let out = PathBuf::from(std::env::var_os("OUT_DIR").expect("cargo sets this"));
    std::fs::write(out.join("pack_table.rs"), table).expect("the table can be written");
}
