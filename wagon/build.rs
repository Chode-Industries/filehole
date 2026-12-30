//! Links the Go part (the door and the temporary link) when HOLE_GO_ARCHIVE names its .a file.
//! Without it Pump Wagon still builds and joins rooms, and opens them only with HOLE_HELPER set.
//! On Windows it also fills in the file's properties and icon.
use std::path::{Path, PathBuf};

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-env-changed=HOLE_GO_ARCHIVE");
    println!("cargo:rustc-check-cfg=cfg(go_inside)");
    let windows = std::env::var("CARGO_CFG_WINDOWS").is_ok();
    if windows { properties() }
    let Some(file) = std::env::var_os("HOLE_GO_ARCHIVE").filter(|f| !f.is_empty()) else { return };
    let file = Path::new(&file);
    assert!(file.is_file(), "HOLE_GO_ARCHIVE doesn't name a file");
    let name = file.file_stem().and_then(|s| s.to_str()).and_then(|s| s.strip_prefix("lib")).expect("HOLE_GO_ARCHIVE should be named lib<something>.a");
    println!("cargo:rerun-if-changed={}", file.display());
    println!("cargo:rustc-cfg=go_inside");
    println!("cargo:rustc-link-search=native={}", file.parent().unwrap_or(Path::new(".")).display());
    println!("cargo:rustc-link-lib=static:-bundle={name}");
    let system: &[&str] = if windows { &["ws2_32", "winmm", "ntdll", "bcrypt", "user32", "advapi32", "shell32", "ole32"] } else { &["pthread", "resolv"] };
    for lib in system { println!("cargo:rustc-link-lib=dylib={lib}") }
}

/// What Windows shows under Properties. Skipped with a warning when there's no resource compiler.
fn properties() {
    let out = PathBuf::from(std::env::var_os("OUT_DIR").expect("set by cargo"));
    let version = std::env::var("CARGO_PKG_VERSION").expect("set by cargo");
    let icon = Path::new(&std::env::var_os("CARGO_MANIFEST_DIR").expect("set by cargo")).join("icon.ico");
    println!("cargo:rerun-if-changed={}", icon.display());
    let mut rc = String::new();
    if icon.is_file() { rc += &format!("1 ICON \"{}\"\n", icon.display().to_string().replace('\\', "/")) }
    rc += &format!("1 VERSIONINFO\nFILEVERSION {0}\nPRODUCTVERSION {0}\nFILEOS 0x40004\nFILETYPE 1\nBEGIN\nBLOCK \"StringFileInfo\"\nBEGIN\nBLOCK \"040904b0\"\nBEGIN\n", version.split('-').next().unwrap_or("0.0.0").replace('.', ",") + ",0");
    for (k, v) in [("CompanyName", "Chode Industries"), ("FileDescription", "Pump Wagon"), ("FileVersion", &version), ("InternalName", "pump-wagon"), ("OriginalFilename", "Pump Wagon.exe"), ("ProductName", "File Hole"), ("ProductVersion", &version)] { rc += &format!("VALUE \"{k}\", \"{v}\"\n") }
    rc += "END\nEND\nBLOCK \"VarFileInfo\"\nBEGIN\nVALUE \"Translation\", 0x409, 1200\nEND\nEND\n";
    let (from, to) = (out.join("properties.rc"), out.join("properties.o"));
    std::fs::write(&from, rc).expect("OUT_DIR can be written");
    let made = ["x86_64-w64-mingw32-windres", "windres"].iter().any(|w| std::process::Command::new(w).arg(&from).arg(&to).status().is_ok_and(|s| s.success()));
    if made { println!("cargo:rustc-link-arg-bins={}", to.display()) } else { println!("cargo:warning=no windres: the .exe gets no icon or properties") }
}
