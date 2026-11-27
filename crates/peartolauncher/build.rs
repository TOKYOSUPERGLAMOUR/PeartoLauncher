// Build the small native Browser Use launcher using the same Windows target.
// Embed it in PeartoLauncher so the distributable still has a single main EXE.
fn main() {
    println!("cargo:rerun-if-changed=src/browser_shim.rs");
    println!("cargo:rerun-if-changed=src/comfy_cli_shim.rs");
    println!("cargo:rerun-if-changed=build.rs");
    let out = std::path::PathBuf::from(std::env::var_os("OUT_DIR").expect("OUT_DIR"));
    let target = std::env::var("TARGET").expect("TARGET");
    println!("cargo:rerun-if-changed=../../assets/PeartoLauncher.ico");
    println!("cargo:rerun-if-changed=launcher.rc");
    let arch = std::env::var("CARGO_CFG_TARGET_ARCH").expect("Architettura Rust assente");
    let sdk = find_msvc_tools::find_windows_sdk(&arch).expect("Windows SDK non disponibile");
    let rc = sdk.path().map(|path| path.join("rc.exe")).find(|path| path.is_file())
        .expect("Compilatore risorse Windows rc.exe non disponibile");
    let resource = out.join("launcher.res");
    let status = std::process::Command::new(rc)
        .arg("/nologo").arg("/fo").arg(&resource).arg("launcher.rc")
        .status().expect("rc.exe PeartoLauncher");
    assert!(status.success(), "Compilazione icona PeartoLauncher fallita");
    println!("cargo:rustc-link-arg-bin=peartolauncher={}", resource.display());
    let status = std::process::Command::new(std::env::var_os("RUSTC").expect("RUSTC"))
        .args(["--edition=2024", "--crate-name", "browser_use_shim", "--target", &target,
            "-C", "opt-level=s", "-C", "panic=abort", "-C", "strip=symbols", "src/browser_shim.rs", "-o"])
        .arg(out.join("browser-use.exe")).status().expect("rustc Browser Use shim");
    assert!(status.success(), "Compilazione shim Browser Use fallita");
    let status = std::process::Command::new(std::env::var_os("RUSTC").expect("RUSTC"))
        .args(["--edition=2024", "--crate-name", "comfy_cli_shim", "--target", &target,
            "-C", "opt-level=s", "-C", "panic=abort", "-C", "strip=symbols", "src/comfy_cli_shim.rs", "-o"])
        .arg(out.join("comfy.exe")).status().expect("rustc Comfy CLI shim");
    assert!(status.success(), "Compilazione shim Comfy CLI fallita");
}
