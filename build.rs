//! Links libghostty-vt from `third_party/ghostty/lib`. The installed binary loads the copy that
//! `install.sh` puts in `lib/` beside `bin/`; the second path lets `target/` builds run in place.
use std::{env, path::Path};

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if env::var_os("CARGO_FEATURE_GUI").is_none() {
        return;
    }
    let lib = Path::new(&env::var("CARGO_MANIFEST_DIR").unwrap()).join("third_party/ghostty/lib");
    println!("cargo:rerun-if-changed={}", lib.display());
    assert!(lib.join("libghostty-vt.so").exists(), "missing {}/libghostty-vt.so, see README.md", lib.display());
    println!("cargo:rustc-link-search=native={}", lib.display());
    println!("cargo:rustc-link-arg-bin=wyss-console=-Wl,-rpath,$ORIGIN/../lib");
    println!("cargo:rustc-link-arg-bin=wyss-console=-Wl,-rpath,{}", lib.display());
}
