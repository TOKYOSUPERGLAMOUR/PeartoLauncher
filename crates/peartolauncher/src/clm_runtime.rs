//! Rust supervisor for the two upstream CLM processes. No proprietary Python adapter.
use std::{fs, io, net::TcpListener, os::windows::io::AsRawHandle, path::{Component, Path, PathBuf}, process::{Child, Command}, thread, time::{Duration, Instant}};
use windows_sys::Win32::{Foundation::{CloseHandle, HANDLE}, System::JobObjects::AssignProcessToJobObject};
use serde_json::{Value, json};
use crate::storage::Result;

pub const MODEL_RELATIVE: &str = "CLM/Qwen3-8B-BF16.gguf";
pub const MODEL_SHA: &str = "38e40ea3a4b944a34f15ce902ba2daae353efeeea54096e9912c47b7e2523732";
pub const MODEL_URL: &str = "https://huggingface.co/ggml-org/Qwen3-8B-GGUF/resolve/727d9924d050e83806b3471cf92c1cb11876a72a/Qwen3-8B-BF16.gguf";
pub const REVISION: &str = "d5f9ef0-python3.12.12-rust1";

struct Job(HANDLE);
impl Drop for Job { fn drop(&mut self) { unsafe { CloseHandle(self.0); } } }
impl Job {
    fn spawn(&self, cmd: &mut Command) -> io::Result<Child> {
        let mut child = cmd.spawn()?;
        if unsafe { AssignProcessToJobObject(self.0, child.as_raw_handle()) } == 0 {
            let e = io::Error::last_os_error();
            let _ = child.kill(); let _ = child.wait(); return Err(e);
        }
        Ok(child)
    }
}

fn inside_file(base: &Path, relative: &Path) -> Result<PathBuf> {
    if !relative.components().all(|c| matches!(c, Component::Normal(_))) { return Err("CLM path must be relative".into()); }
    let base = fs::canonicalize(base)?;
    let path = fs::canonicalize(base.join(relative))?;
    if !path.starts_with(&base) || !path.is_file() { return Err("CLM file is outside the managed directory".into()); }
    Ok(path)
}
fn encoder_args(port: u16) -> Vec<String> {
    ["--host", "127.0.0.1", "--port", &port.to_string(), "--embedding", "--pooling", "last", "--embd-normalize", "2", "--alias", "qwen3-8b", "--ctx-size", "2048", "--batch-size", "2048", "--ubatch-size", "2048", "--parallel", "1", "--n-gpu-layers", "auto", "--no-webui", "--cors-origins", "localhost"].into_iter().map(str::to_owned).collect()
}
fn vector_norm(value: &Value) -> Option<f64> {
    if let Some(vector) = value.as_array() {
        if vector.len() != 4096 { return None; }
        return vector.iter().try_fold(0.0, |sum, v| {
            let n = v.as_f64().filter(|v| v.is_finite())?;
            Some(sum + n*n)
        });
    }
    // CLM requests OpenAI base64 float32 embeddings; some servers return arrays instead.
    let raw = value.as_str()?.as_bytes();
    if raw.len() != 21848 || !raw.ends_with(b"==") { return None; }
    fn digit(c: u8) -> Option<u8> { Some(match c {
        b'A'..=b'Z' => c-b'A', b'a'..=b'z' => c-b'a'+26,
        b'0'..=b'9' => c-b'0'+52, b'+' => 62, b'/' => 63, _ => return None,
    }) }
    let mut bytes = Vec::with_capacity(16384);
    for block in raw[..raw.len()-4].chunks_exact(4) {
        let (a,b,c,d) = (digit(block[0])?,digit(block[1])?,digit(block[2])?,digit(block[3])?);
        bytes.extend([(a<<2)|(b>>4),(b<<4)|(c>>2),(c<<6)|d]);
    }
    let a = digit(raw[raw.len()-4])?; let b = digit(raw[raw.len()-3])?;
    if b & 15 != 0 { return None; }
    bytes.push((a<<2)|(b>>4));
    if bytes.len() != 16384 { return None; }
    bytes.chunks_exact(4).try_fold(0.0, |sum, chunk| {
        let v = f32::from_le_bytes(chunk.try_into().ok()?) as f64;
        v.is_finite().then_some(sum+v*v)
    })
}
fn valid_probe(value: &Value) -> bool {
    let Some(data) = value.get("data").and_then(Value::as_array) else { return false; };
    if data.len() != 2 { return false; }
    let mut indices = [false; 2];
    for item in data {
        let Some(index) = item.get("index").and_then(Value::as_u64).filter(|v| *v < 2) else { return false; };
        if indices[index as usize] { return false; }
        indices[index as usize] = true;
        if !item.get("embedding").and_then(vector_norm).is_some_and(|norm| (0.95..=1.05).contains(&norm)) { return false; }
    }
    true
}
fn ensure_running(child: &mut Child, name: &str) -> Result<()> {
    if let Some(status) = child.try_wait()? { return Err(format!("{name} exited with {status}").into()); }
    Ok(())
}
fn run() -> Result<()> {
    let exe = fs::canonicalize(std::env::current_exe()?)?;
    let version = exe.parent().ok_or("Missing CLM version")?;
    let root = version.ancestors().nth(4).ok_or("Missing CLM Data directory")?;
    if version.file_name().and_then(|s| s.to_str()) != Some(REVISION) || version.parent() != Some(root.join("Apps/clm/Versions").as_path()) {
        return Err("Launch the managed version of CLM from the Catalog".into());
    }
    let python = inside_file(version, Path::new(fs::read_to_string(version.join("clm-python.txt"))?.trim()))?;
    let encoder = inside_file(version, Path::new(fs::read_to_string(version.join("clm-encoder.txt"))?.trim()))?;
    if !python.file_name().is_some_and(|v| v.eq_ignore_ascii_case("python.exe")) || !encoder.file_name().is_some_and(|v| v.eq_ignore_ascii_case("llama-server.exe")) { return Err("Invalid CLM runtime".into()); }
    let model = inside_file(&root.join("Models"), Path::new(MODEL_RELATIVE))?;
    // Check the public CLM port before starting the expensive encoder; reserve a free private port.
    let clm_port = TcpListener::bind(("127.0.0.1", 8700))?;
    let listener = TcpListener::bind(("127.0.0.1", 0))?;
    let port = listener.local_addr()?.port();
    drop(listener);
    let job = Job(crate::workspace::new_job()?);
    let mut command = Command::new(&encoder);
    command.current_dir(encoder.parent().ok_or("Missing encoder runtime")?)
        .env("PATH", crate::workspace::private_path([encoder.parent().unwrap().to_owned()])?)
        .args(encoder_args(port)).arg("--model").arg(&model);
    // Inherited llama.cpp environment must not override model, interface or expose tools.
    for (key, _) in std::env::vars_os() {
        let k = key.to_string_lossy().to_ascii_uppercase();
        if k.starts_with("LLAMA_ARG_") || k.starts_with("LLAMA_API_KEY") { command.env_remove(key); }
    }
    let mut child = job.spawn(&mut command)?;
    let base = format!("http://127.0.0.1:{port}");
    let client = reqwest::blocking::Client::builder().no_proxy().connect_timeout(Duration::from_secs(2)).timeout(Duration::from_secs(5)).redirect(reqwest::redirect::Policy::none()).build()?;
    let deadline = Instant::now() + Duration::from_secs(180);
    loop {
        ensure_running(&mut child, "CLM encoder")?;
        if client.get(format!("{base}/health")).send().is_ok_and(|r| r.status().is_success()) { break; }
        if Instant::now() >= deadline { return Err("Timed out starting the CLM encoder".into()); }
        thread::sleep(Duration::from_millis(500));
    }
    // Validate the actual embedding contract before exposing the CLM service.
    let probe = reqwest::blocking::Client::builder().no_proxy().timeout(Duration::from_secs(120)).redirect(reqwest::redirect::Policy::none()).build()?;
    let result = probe.post(format!("{base}/v1/embeddings")).header("Content-Type", "application/json")
        .body(json!({"model":"qwen3-8b","input":["hello","world"],"encoding_format":"base64","truncate_prompt_tokens":2048}).to_string()).send()?.error_for_status()?.text()?;
    if !valid_probe(&serde_json::from_str(&result)?) { return Err("CLM encoder: expected two 4096-dimensional L2 vectors".into()); }
    ensure_running(&mut child, "CLM encoder")?;
    println!("CLM encoder ready: Qwen3-8B BF16, last-token pooling.");
    drop(clm_port);
    let mut no_proxy = std::env::var("NO_PROXY").unwrap_or_default();
    if !no_proxy.is_empty() { no_proxy.push(','); }
    no_proxy.push_str("127.0.0.1,localhost");
    let mut server = job.spawn(Command::new(&python).current_dir(version).env("NO_PROXY", no_proxy)
        .args(["-u", "-m", "clm.server", "--host", "127.0.0.1", "--port", "8700", "--emb-url"])
        .arg(format!("{base}/v1/embeddings")).args(["--emb-model", "qwen3-8b", "--max-tokens", "2048", "--device", "cpu"]))?;
    loop {
        ensure_running(&mut child, "CLM encoder")?;
        ensure_running(&mut server, "CLM server")?;
        thread::sleep(Duration::from_millis(300));
    }
}
pub fn entry() -> i32 { match run() { Ok(()) => 0, Err(error) => { eprintln!("CLM: {error}"); 1 } } }

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn encoder_is_loopback_with_correct_pooling_and_alias() {
        let args = encoder_args(12345);
        for pair in [["--host", "127.0.0.1"], ["--port", "12345"], ["--pooling", "last"], ["--alias", "qwen3-8b"], ["--embd-normalize", "2"]] {
            assert!(args.windows(2).any(|w| w[0] == pair[0] && w[1] == pair[1]));
        }
        assert!(args.iter().any(|a| a == "--embedding"));
        assert!(!args.iter().any(|a| a == "--tools"));
    }
    #[test] fn embedding_probe_rejects_missing_dimensions_duplicate_index_and_zero_norm() {
        let mut v = vec![0.0; 4096]; v[0] = 1.0;
        let good = json!({"data":[{"index":0,"embedding":v},{"index":1,"embedding":v}]});
        assert!(valid_probe(&good));
        let mut duplicate = good.clone(); duplicate["data"][1]["index"] = json!(0); assert!(!valid_probe(&duplicate));
        let mut short = good.clone(); short["data"][0]["embedding"] = json!([1.0]); assert!(!valid_probe(&short));
        let mut zero = good.clone(); zero["data"][0]["embedding"][0] = json!(0.0); assert!(!valid_probe(&zero));
        let mut base64 = good;
        base64["data"][0]["embedding"] = json!(format!("AACAPwAA{}==", "A".repeat(21838)));
        assert!(valid_probe(&base64));
        base64["data"][0]["embedding"] = json!("invalid"); assert!(!valid_probe(&base64));
    }
    #[test] fn relative_paths_reject_traversal() { assert!(inside_file(Path::new("."), Path::new("../escape.exe")).is_err()); }
}
