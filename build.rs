use std::path::PathBuf;
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=assets/app.rc");
    println!("cargo:rerun-if-changed=assets/pullpilot.ico");
    println!("cargo:rerun-if-changed=assets/pullpilot.manifest");

    let target = std::env::var("TARGET").unwrap_or_default();
    if !target.contains("windows") {
        return;
    }

    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let obj = out.join("pullpilot-res.o");

    // On the GNU toolchain the resource compiler is windres. On MSVC it would be rc.exe,
    // which is not installed on this machine (no Windows SDK bin directory).
    let candidates = ["windres", r"C:\msys64\ucrt64\bin\windres.exe", r"C:\msys64\mingw64\bin\windres.exe"];
    for rc in candidates {
        let status = Command::new(rc)
            .args(["-I", "assets", "-O", "coff", "assets/app.rc", "-o"])
            .arg(&obj)
            .status();
        if let Ok(s) = status {
            if s.success() {
                println!("cargo:rustc-link-arg-bins={}", obj.display());
                return;
            }
        }
    }
    println!("cargo:warning=windres not found - building without the embedded exe icon (tray icon still works)");
}
