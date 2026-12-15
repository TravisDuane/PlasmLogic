fn main() {
    // Linked by rust-lld in MinGW mode (see .cargo/config.toml): no C
    // runtime, our own entry point, plain export names (FT_Read, not
    // FT_Read@16) because the program imports them that way.
    println!("cargo:rustc-cdylib-link-arg=--kill-at");
    println!("cargo:rustc-cdylib-link-arg=--entry=_DllMainCRTStartup@12");
    // The target always asks for the MinGW C libraries. The DLL uses none
    // of them (it finds kernel32 at run time), so empty archives do.
    let out = std::path::PathBuf::from(std::env::var("OUT_DIR").unwrap());
    for l in ["gcc_eh", "pthread", "msvcrt", "mingwex", "mingw32", "gcc", "user32", "kernel32"] {
        std::fs::write(out.join(format!("lib{l}.a")), b"!<arch>\n").unwrap();
    }
    println!("cargo:rustc-link-search=native={}", out.display());
}
