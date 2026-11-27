use std::{io, process::Command};

fn run() -> io::Result<i32> {
    let exe = std::env::current_exe()?;
    let home = exe.parent().ok_or_else(|| io::Error::other("Runtime Comfy CLI assente"))?;
    let workspace = std::env::var_os("PEARTO_COMFY_WORKSPACE")
        .ok_or_else(|| io::Error::other("Workspace ComfyUI assente"))?;
    let status = Command::new(home.join("p/python.exe"))
        .args(["-I", "-X", "utf8", "-c", "from comfy_cli.__main__ import main; main()",
            "--workspace"]).arg(workspace)
        .args(std::env::args_os().skip(1)).status()?;
    Ok(status.code().unwrap_or(1))
}

fn main() {
    match run() {
        Ok(code) => std::process::exit(code),
        Err(error) => { eprintln!("Comfy CLI: {error}"); std::process::exit(1); }
    }
}
