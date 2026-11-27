//! Third-party Python console entry point, located relative to this private shim.
use std::{fs, path::{Component, Path}, process::{Command, ExitCode}};
const ENTRY: &str = "from importlib.metadata import entry_points; import sys; sys.exit(next(iter(entry_points(group='console_scripts', name='browser-use'))).load()())";
fn run() -> Result<i32, Box<dyn std::error::Error>> {
    let exe = std::env::current_exe()?;
    let version = exe.parent().ok_or("Cartella runtime assente")?;
    let relative = fs::read_to_string(version.join("browser-use-python.txt"))?;
    let path = Path::new(relative.trim());
    if !path.components().all(|part| matches!(part, Component::Normal(_))) { return Err("Percorso runtime non valido".into()); }
    let base = fs::canonicalize(version.join("Runtime/Python"))?;
    let python = fs::canonicalize(version.join(path))?;
    if !python.starts_with(&base) || !python.is_file() || !python.file_name().is_some_and(|n| n.eq_ignore_ascii_case("python.exe")) {
        return Err("Runtime Python non valido".into());
    }
    let status = Command::new(python).args(["-c", ENTRY]).args(std::env::args_os().skip(1))
        .env("BROWSER_USE_AUTO_LOGIN", "false").env("PYTHONNOUSERSITE", "1")
        .env_remove("PYTHONHOME").env_remove("PYTHONPATH").status()?;
    Ok(status.code().unwrap_or(1))
}
fn main() -> ExitCode {
    match run() { Ok(code) => std::process::exit(code), Err(error) => { eprintln!("Browser Use: {error}"); ExitCode::FAILURE } }
}
