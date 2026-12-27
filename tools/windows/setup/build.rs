fn main() {
    println!("cargo:rerun-if-env-changed=WYSS_WIN_RESOURCES");
    if let Ok(resources) = std::env::var("WYSS_WIN_RESOURCES") {
        println!("cargo:rustc-link-arg-bins={resources}");
    }
}
