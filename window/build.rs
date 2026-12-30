//! Gives the Windows program its icon. Done with whichever resource compiler is there; without one it just has no icon.
use std::{env, fs, path::PathBuf, process::Command};

fn main() {
    println!("cargo:rerun-if-changed=icon.ico");
    println!("cargo:rerun-if-changed=build.rs");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") || env::var("CARGO_CFG_TARGET_ENV").as_deref() != Ok("gnu") { return }
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let icon = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").unwrap()).join("icon.ico");
    fs::write(out.join("icon.rc"), format!("1 ICON \"{}\"\n", icon.display().to_string().replace('\\', "/"))).unwrap();
    for tool in ["x86_64-w64-mingw32-windres", "windres"] {
        if Command::new(tool).current_dir(&out).args(["icon.rc", "-O", "coff", "-o", "icon.o"]).status().is_ok_and(|s| s.success()) {
            println!("cargo:rustc-link-arg-bins={}", out.join("icon.o").display());
            return;
        }
    }
}
