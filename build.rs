//! Links libghostty-vt from `third_party/ghostty/lib`. The installed binary loads the copy that
//! `install.sh` puts in `lib/` beside `bin/`; the second path lets `target/` builds run in place.
use std::{env, path::Path};

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    if env::var_os("CARGO_FEATURE_GUI").is_none() {
        return;
    }
    // The target, not the machine that builds: Windows is built from Linux too.
    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        // `ghostty-vt.dll` sits beside the executable; its import library comes from the search
        // path of `tools/windows/env.sh`. The window is a program without a console.
        println!("cargo:rustc-link-lib=dylib=ghostty-vt");
        // Icon, version and manifest of the window, compiled by `tools/windows/package.sh`.
        println!("cargo:rerun-if-env-changed=WYSS_WIN_RESOURCES");
        if let Ok(resources) = env::var("WYSS_WIN_RESOURCES") {
            println!("cargo:rerun-if-changed={resources}");
            println!("cargo:rustc-link-arg-bin=wyss-console={resources}");
        }
        return;
    }
    let lib = Path::new(&env::var("CARGO_MANIFEST_DIR").unwrap()).join("third_party/ghostty/lib");
    println!("cargo:rerun-if-changed={}", lib.display());
    assert!(lib.join("libghostty-vt.so").exists(), "missing {}/libghostty-vt.so, see README.md", lib.display());
    println!("cargo:rustc-link-search=native={}", lib.display());
    println!("cargo:rustc-link-arg-bin=wyss-console=-Wl,-rpath,$ORIGIN/../lib");
    // Not in what tools/package-linux.sh gives to others.
    println!("cargo:rerun-if-env-changed=WYSS_PACKAGE");
    if env::var_os("WYSS_PACKAGE").is_none() {
        println!("cargo:rustc-link-arg-bin=wyss-console=-Wl,-rpath,{}", lib.display());
    }
}
