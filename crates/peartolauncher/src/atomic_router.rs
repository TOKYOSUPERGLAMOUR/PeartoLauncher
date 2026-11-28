//! Managed local multimodel router for Atomic Agent. The launcher owns both
//! the upstream process and the narrowly scoped, authenticated HTTP bridge.
use peartolauncher::Config;
use serde_json::{Value, json};
use std::{fs, io::{self, Read, Write}, net::TcpListener, os::windows::{io::AsRawHandle, process::CommandExt}, path::{Path, PathBuf}, process::{Child, Command, Stdio}, sync::{Arc, atomic::{AtomicBool, AtomicUsize, Ordering}}, time::{Duration, Instant}};
use windows_sys::Win32::{Foundation::{CloseHandle, HANDLE}, System::{JobObjects::AssignProcessToJobObject, Threading::CREATE_NO_WINDOW}};
use tiny_http::{Header, Method, Request, Response, Server, StatusCode};

pub const ENDPOINT: &str = "http://127.0.0.1:18081";
const DEFAULT_ENDPOINT: &str = "http://127.0.0.1:9931";
const ENGINE_ID: &str = crate::job_queue::LLAMA_RUNTIME;
const MAX_BODY: usize = 16 * 1024 * 1024;
#[cfg(test)]
const MODELS: &[(&str, Option<&str>)] = &[
    ("LFM2.5-24B-A2B-Q4_K_M.gguf", None),
    ("Qwen3.8-27B-GSQ-RCO-IQ3_S.gguf", Some("mmproj-Qwen3.8-27B-Q8_0.gguf")),
    ("Qwen3.8-27B-Uncensored-noMTP-Q4_K_M.gguf", Some("mmproj-Qwen3.8-27B-Q8_0.gguf")),
    ("Inkling-2-Mini-IQ4_NL.gguf", Some("mmproj-Inkling-2-Mini-Q8_0.gguf")),
];

pub fn apply_config(value: &mut Value, enabled: bool) -> Result<(), String> {
    let root = value.as_object_mut().ok_or("Invalid Atomic configuration")?;
    if !enabled && !root.contains_key("localModels") { return Ok(()); }
    let local = root.entry("localModels").or_insert_with(|| json!({})).as_object_mut().ok_or("Invalid localModels")?;
    let managed = local.get("url").and_then(Value::as_str) == Some(ENDPOINT);
    if enabled {
        let mode = local.get("mode");
        let endpoint = local.get("url");
        if !matches!(mode, None | Some(Value::Null)) && mode.and_then(Value::as_str) != Some("external") {
            return Err("Atomic already uses a custom runtime. Keep it or switch to a managed runtime to use the router.".into());
        }
        if !matches!(endpoint, None | Some(Value::Null)) && !managed && endpoint.and_then(Value::as_str) != Some(DEFAULT_ENDPOINT) {
            return Err("Atomic already uses a custom endpoint. Keep it or switch to a managed endpoint to use the router.".into());
        }
        local.insert("url".into(), json!(ENDPOINT));
        local.insert("mode".into(), json!("external"));
    } else if managed && local.get("mode").and_then(Value::as_str) == Some("external") {
        local.insert("url".into(), json!(DEFAULT_ENDPOINT));
    }
    Ok(())
}

pub(crate) fn engine(root: &Path, config: &Config) -> Result<PathBuf, String> {
    let profile = config.profiles.get(ENGINE_ID).ok_or("Install llama.cpp CUDA from the Catalog")?;
    let executable = crate::workspace::resolve(root, &profile.program);
    if !executable.file_name().is_some_and(|s| s.eq_ignore_ascii_case("llama-server.exe")) { return Err("Invalid llama.cpp executable".into()); }
    let base = root.join("Apps").join(ENGINE_ID).join("Versions");
    let rel = executable.strip_prefix(&base).map_err(|_| "llama.cpp is outside the managed versions directory")?;
    let revision = rel.components().next().ok_or("Missing llama.cpp version")?;
    // The old b12528 engine cannot load inkling2_loop. Require the current
    // managed build before exposing the catalog models to either agent.
    let expected = crate::installer::revision(ENGINE_ID).ok_or("llama.cpp version is undefined")?;
    if revision.as_os_str() != std::ffi::OsStr::new(expected) {
        return Err(format!("Update llama.cpp to {expected} from the Catalog for Inkling 2 Mini support."));
    }
    let version = base.join(revision.as_os_str());
    let manifest = version.join("launcher-profile.json");
    if !crate::skills::checked(root, &manifest)? || !crate::skills::checked(root, &executable)? { return Err("Incomplete llama.cpp installation".into()); }
    let installed = crate::installer::installed_profile(&version).map_err(|e| e.to_string())?;
    crate::installer::validate_install(root, &version, &installed).map_err(|e| e.to_string())?;
    if !profile.managed || crate::workspace::resolve(root, &installed.program) != executable { return Err("Select a managed llama.cpp version".into()); }
    Ok(executable)
}

pub(crate) fn valid_gguf(root: &Path, path: &Path) -> bool {
    let mut magic = [0u8; 4];
    crate::skills::checked(root, path).unwrap_or(false) && path.is_file()
        && fs::File::open(path).and_then(|mut f| f.read_exact(&mut magic)).is_ok() && &magic == b"GGUF"
}
fn ini_path(path: &Path) -> Result<String, String> {
    let path = path.to_str().ok_or("Model path must use Unicode")?.replace('\\', "/");
    if path.chars().any(|c| c.is_control() || matches!(c, '#' | ';' | '"' | '[' | ']')) { return Err("The INI preset does not support the model path".into()); }
    Ok(path)
}
// Old 4K/8K settings automatically fall back to the agent-safe default.
pub(crate) fn context(config: &Config, pack: usize) -> u32 {
    config.llm_contexts.get(pack).copied().filter(|v| crate::catalog_view::LLM_CONTEXTS.contains(v))
        .unwrap_or(crate::catalog_view::LLM_DEFAULT_CONTEXT)
}
fn model_filename(id: &str) -> Option<String> {
    peartolauncher::catalog().into_iter().find(|e| e.id == id)?.files.first().map(|f| f.name.clone())
}
pub(crate) fn variant_alias(preset: crate::catalog_view::LlmVariant) -> Option<String> {
    let file = model_filename(preset.model)?;
    let base = file.strip_suffix(".gguf")?;
    Some(format!("{base}{}", if preset.vision.is_some() { "-Vision" } else if preset.draft.is_some() { "-DFlash2" } else { "" }))
}
pub(crate) fn alias_context(config: &Config, alias: &str) -> u32 {
    (0..3).find(|&p| crate::catalog_view::llm_variants(p).iter().any(|v| variant_alias(*v).as_deref() == Some(alias)))
        .map(|p| context(config,p)).unwrap_or(crate::catalog_view::LLM_DEFAULT_CONTEXT)
}
pub(crate) fn preset(root: &Path, config: &Config) -> Result<(String, Vec<String>), String> {
    let models = root.join("Models");
    let mut output = String::new();
    let mut aliases = Vec::new();
    let inventory = crate::models::scan(root).map_err(|e| e.to_string())?;
    let locate = |id: &str| {
        let name = model_filename(id)?;
        let flat = models.join(&name);
        if valid_gguf(root, &flat) { return Some(flat); }
        inventory.iter().filter(|f| f.path.starts_with(&models))
            .find(|f| f.path.file_name().is_some_and(|s| s.eq_ignore_ascii_case(&name)) && valid_gguf(root, &f.path))
            .map(|f| f.path.clone())
    };
    for pack in 0..3 {
        for &variant in crate::catalog_view::llm_variants(pack) {
            let Some(path) = locate(variant.model) else { continue; };
            let vision = variant.vision.and_then(locate);
            let draft = variant.draft.and_then(locate);
            if (variant.vision.is_some() && vision.is_none()) || (variant.draft.is_some() && draft.is_none()) { continue; }
            let Some(alias) = variant_alias(variant) else { continue; };
            output.push_str(&format!("[{alias}]\nmodel = {}\nctx-size = {}\nparallel = 1\n", ini_path(&path)?, context(config,pack)));
            if let Some(proj) = vision { output.push_str(&format!("mmproj = {}\n", ini_path(&proj)?)); }
            else { output.push_str("no-mmproj = true\n"); }
            if let Some(draft) = draft {
                output.push_str(&format!("spec-draft-model = {}\nspec-type = draft-dflash\nspec-draft-n-max = 7\nflash-attn = on\n", ini_path(&draft)?));
            } else if variant.model == crate::catalog_view::QWEN_TURBO {
                // The Turbo text and Vision presets use the built-in head.
                output.push_str("spec-type = draft-mtp\nspec-draft-n-max = 3\nflash-attn = on\n");
            }
            output.push('\n'); aliases.push(alias);
        }
    }
    if aliases.is_empty() { return Err("Download at least one compatible LLM from the Catalog".into()); }
    if let Some(i) = aliases.iter().position(|a| a == &config.llm_default) { aliases.swap(0,i); }
    Ok((output, aliases))
}
pub fn prerequisites(root: &Path, config: &Config) -> Result<(), String> { engine(root, config)?; preset(root,config)?; Ok(()) }

struct Job(HANDLE);
impl Drop for Job { fn drop(&mut self) { unsafe { CloseHandle(self.0); } } }
struct RunFiles { folder: PathBuf }
impl Drop for RunFiles {
    fn drop(&mut self) {
        // Remove only our two generated files. Do not recursively delete user data.
        let _ = fs::remove_file(self.folder.join("llama.key"));
        let _ = fs::remove_file(self.folder.join("models.ini"));
        let _ = fs::remove_dir(&self.folder);
    }
}
pub struct Router {
    child: Child,
    _job: Job,
    _files: RunFiles,
    stop: Arc<AtomicBool>,
    key: String,
    aliases: Vec<String>,
    _short_root: Option<Arc<crate::short_paths::ShortRoot>>,
}
impl Router {
    pub fn key(&self) -> &str { &self.key }
    pub fn aliases(&self) -> &[String] { &self.aliases }
    pub fn start(root: &Path, config: &Config) -> Result<Self, String> {
        let exe = engine(root, config)?;
        let (preset, aliases) = preset(root, config)?;
        let bridge = Server::http("127.0.0.1:18081").map_err(|_| "Atomic port 18081 is in use or unavailable")?;
        let listener = TcpListener::bind(("127.0.0.1", 0)).map_err(|e| e.to_string())?;
        let port = listener.local_addr().map_err(|e| e.to_string())?.port();
        let mut random = [0u8; 32];
        getrandom::fill(&mut random).map_err(|_| "Failed to generate the router key")?;
        let key = random.iter().map(|b| format!("{b:02x}")).collect::<Vec<_>>().join("");
        let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_err(|e| e.to_string())?.as_nanos();
        let folder = root.join("Temp").join(format!("atomic-router-{}-{stamp}", std::process::id()));
        crate::storage::managed_dir(root, &root.join("Temp")).map_err(|e| e.to_string())?;
        fs::create_dir(&folder).map_err(|e| e.to_string())?;
        let files = RunFiles { folder };
        let key_file = format!("{key}\n");
        for (name, bytes) in [("llama.key", key_file.as_bytes()), ("models.ini", preset.as_bytes())] {
            let mut f = fs::OpenOptions::new().create_new(true).write(true).open(files.folder.join(name)).map_err(|e| e.to_string())?;
            f.write_all(bytes).and_then(|_| f.sync_all()).map_err(|e| e.to_string())?;
        }
        let cache = root.join("Cache/atomic-agent/router");
        crate::storage::managed_dir(root, &cache).map_err(|e| e.to_string())?;
        let log = fs::OpenOptions::new().create(true).write(true).truncate(true).open(root.join("Logs/atomic-router.log")).map_err(|e| e.to_string())?;
        let short_root = crate::short_paths::ShortRoot::acquire(root);
        let launch = short_root.as_ref().map_or_else(|| exe.clone(), |paths| paths.path(&exe));
        let runtime = launch.parent().ok_or("Missing llama.cpp runtime")?;
        let mut cmd = Command::new(&launch);
        cmd.current_dir(runtime)
            .envs(crate::workspace::app_environment(root, "atomic-agent").map_err(|e| e.to_string())?)
            .env("PATH", crate::workspace::private_path([runtime.to_owned()]).map_err(|e| e.to_string())?)
            .env("LLAMA_CACHE", cache)
            .args(["--host", "127.0.0.1", "--port", &port.to_string(), "--offline", "--models-max", "1", "--gpu-layers", "99", "--no-webui", "--api-key-file"])
            .arg(files.folder.join("llama.key")).arg("--models-preset").arg(files.folder.join("models.ini"))
            .stdin(Stdio::null()).stdout(log.try_clone().map_err(|e| e.to_string())?).stderr(log).creation_flags(CREATE_NO_WINDOW);
        for (name, _) in std::env::vars_os() {
            let upper = name.to_string_lossy().to_ascii_uppercase();
            if upper.starts_with("LLAMA_ARG_") || upper.starts_with("LLAMA_API_KEY") { cmd.env_remove(name); }
        }
        let job = Job(crate::workspace::new_job().map_err(|e| e.to_string())?);
        let client = reqwest::blocking::Client::builder().no_proxy().redirect(reqwest::redirect::Policy::none()).connect_timeout(Duration::from_secs(3)).timeout(Duration::from_secs(360)).build().map_err(|e| e.to_string())?;
        drop(listener);
        let mut child = cmd.spawn().map_err(|e| e.to_string())?;
        if unsafe { AssignProcessToJobObject(job.0, child.as_raw_handle()) } == 0 {
            let error = io::Error::last_os_error(); let _ = child.kill(); let _ = child.wait(); return Err(error.to_string());
        }
        let stop = Arc::new(AtomicBool::new(false));
        let ctx = Arc::new(Context { stop: stop.clone(), key: key.clone(), port, pid: child.id(), aliases: aliases.clone(), client });
        let router = Self { child, _job: job, _files: files, stop, key, aliases, _short_root: short_root };
        std::thread::Builder::new().name("atomic-router".into()).spawn(move || {
            let active = Arc::new(AtomicUsize::new(0));
            while !ctx.stop.load(Ordering::Acquire) {
                let request = match bridge.recv_timeout(Duration::from_millis(150)) { Ok(Some(r)) => r, Ok(None) => continue, Err(_) => break };
                if ctx.stop.load(Ordering::Acquire) { break; }
                if active.fetch_add(1, Ordering::AcqRel) >= 4 { active.fetch_sub(1, Ordering::AcqRel); error(request, 503, "Router is busy"); continue; }
                let context = ctx.clone(); let count = active.clone();
                let guard = Active(count);
                let _ = std::thread::Builder::new().name("atomic-router-request".into()).spawn(move || { let _guard = guard; forward(request, &context); });
            }
        }).map_err(|e| e.to_string())?;
        Ok(router)
    }
}
impl Drop for Router {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        let _ = self.child.kill(); let _ = self.child.wait();
        // Job and temporary files are released automatically.
    }
}
struct Active(Arc<AtomicUsize>);
impl Drop for Active { fn drop(&mut self) { self.0.fetch_sub(1, Ordering::AcqRel); } }
struct Context { stop: Arc<AtomicBool>, key: String, port: u16, pid: u32, aliases: Vec<String>, client: reqwest::blocking::Client }

fn allowed(method: &Method, path: &str) -> bool {
    match method {
        Method::Get => matches!(path, "/health" | "/props" | "/v1/models" | "/models" | "/slots"),
        Method::Post => matches!(path, "/apply-template" | "/completion" | "/tokenize" | "/detokenize" | "/v1/chat/completions" | "/v1/completions" | "/v1/embeddings" | "/embedding"),
        _ => false,
    }
}
fn equal(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() { return false; }
    a.iter().zip(b).fold(0u8, |acc, (&a, &b)| acc | (a ^ b)) == 0
}
fn apply_model(body: &mut Value, aliases: &[String]) -> bool {
    let Some(obj) = body.as_object_mut() else { return false; };
    if let Some(model) = obj.get("model") { return model.as_str().is_some_and(|m| aliases.iter().any(|a| a == m)); }
    let Some(default) = aliases.first() else { return false; };
    obj.insert("model".into(), json!(default)); true
}
fn error(request: Request, status: u16, message: &str) {
    let mut response = Response::from_data(json!({"error":{"message":message}}).to_string().into_bytes()).with_status_code(StatusCode(status));
    if let Ok(header) = Header::from_bytes(&b"Content-Type"[..], &b"application/json"[..]) { response.add_header(header); }
    let _ = request.respond(response);
}
fn owns_listener(port: u16, pid: u32) -> bool {
    let Some(system) = std::env::var_os("SystemRoot") else { return false; };
    let Ok(output) = Command::new(PathBuf::from(system).join("System32/netstat.exe")).args(["-ano", "-p", "tcp"]).creation_flags(CREATE_NO_WINDOW).output() else { return false; };
    let endpoint = format!("127.0.0.1:{port}");
    output.status.success() && String::from_utf8_lossy(&output.stdout).lines().any(|line| {
        let c: Vec<_> = line.split_whitespace().collect();
        c.len() == 5 && c[0].eq_ignore_ascii_case("TCP") && c[1] == endpoint && c[2] == "0.0.0.0:0" && c[4].parse::<u32>().ok() == Some(pid)
    })
}
fn forward(mut request: Request, ctx: &Context) {
    let raw = request.url();
    if !raw.starts_with('/') || raw.starts_with("//") || raw.contains(['\\', '#']) { error(request, 404, "Route unavailable"); return; }
    let (path, query) = raw.split_once('?').unwrap_or((raw, ""));
    if !allowed(request.method(), path) { error(request, 404, "Route unavailable"); return; }
    let bearer = format!("Bearer {}", ctx.key);
    let auth = request.headers().iter().find(|h| h.field.equiv("Authorization")).map(|h| h.value.as_str()).unwrap_or("");
    if path != "/health" && !equal(auth.as_bytes(), bearer.as_bytes()) { error(request, 401, "Authentication required"); return; }
    let mut url = match url::Url::parse(&format!("http://127.0.0.1:{}{path}", ctx.port)) { Ok(u) => u, Err(_) => { error(request, 400, "Invalid URL"); return; } };
    let mut pairs = url::form_urlencoded::parse(query.as_bytes()).into_owned().collect::<Vec<_>>();
    let selected: Vec<_> = pairs.iter().filter(|(k, _)| k == "model").collect();
    if selected.len() > 1 || selected.iter().any(|(_, m)| !ctx.aliases.contains(m)) { error(request, 400, "Model unavailable"); return; }
    if matches!(path, "/props" | "/slots") && selected.is_empty() { pairs.push(("model".into(), ctx.aliases[0].clone())); }
    if !pairs.is_empty() { url.query_pairs_mut().extend_pairs(pairs); }
    let post = request.method() == &Method::Post;
    let mut upstream = (if post { ctx.client.post(url) } else { ctx.client.get(url) }).bearer_auth(&ctx.key);
    if post {
        let Some(size) = request.body_length().filter(|n| *n > 0 && *n <= MAX_BODY) else { error(request, 400, "Invalid request size"); return; };
        let mut bytes = Vec::new();
        if request.as_reader().take(size as u64).read_to_end(&mut bytes).is_err() || bytes.len() != size { error(request, 400, "Incomplete request"); return; }
        let Ok(mut body) = serde_json::from_slice::<Value>(&bytes) else { error(request, 400, "Invalid JSON"); return; };
        if !apply_model(&mut body, &ctx.aliases) { error(request, 400, "Model unavailable"); return; }
        upstream = upstream.header("Content-Type", "application/json").body(body.to_string());
    }
    // Avoid forwarding credentials to an unrelated listener, even on loopback.
    let deadline = Instant::now() + Duration::from_secs(12);
    while !ctx.stop.load(Ordering::Acquire) && !owns_listener(ctx.port, ctx.pid) {
        if Instant::now() >= deadline { error(request, 503, "llama.cpp is still starting. See atomic-router.log."); return; }
        std::thread::sleep(Duration::from_millis(250));
    }
    if ctx.stop.load(Ordering::Acquire) { error(request, 503, "Router stopped"); return; }
    match upstream.send() {
        Ok(response) => {
            let status = StatusCode(response.status().as_u16());
            let content_type = response.headers().get("content-type").and_then(|h| h.to_str().ok()).unwrap_or("application/json");
            let headers = Header::from_bytes(&b"Content-Type"[..], content_type.as_bytes()).into_iter().collect();
            let len = response.content_length().and_then(|n| usize::try_from(n).ok());
            let _ = request.respond(Response::new(status, headers, response, len, None));
        }
        Err(_) => error(request, 502, "Could not reach the llama.cpp backend"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn config_respects_user_endpoint() {
        let mut config = json!({"localModels":{"url":"http://127.0.0.1:8080","mode":"external"},"other":1});
        let original = config.clone(); assert!(apply_config(&mut config,true).is_err()); assert_eq!(config,original);
        let mut config = json!({"localModels":{"mode":"external","extra":123},"llm":{"providers":[{"id":"custom"}]}});
        apply_config(&mut config,true).unwrap(); assert_eq!(config["localModels"]["url"],ENDPOINT);
        apply_config(&mut config,false).unwrap(); assert_eq!(config["localModels"]["url"],DEFAULT_ENDPOINT); assert_eq!(config["localModels"]["extra"],123);
        assert_eq!(config["llm"]["providers"][0]["id"],"custom");
    }
    #[test] fn bridge_routes_and_auth() {
        assert!(allowed(&Method::Get,"/health")); assert!(allowed(&Method::Post,"/v1/chat/completions"));
        assert!(!allowed(&Method::Post,"/models/load")); assert!(!allowed(&Method::Get,"/../../health"));
        assert!(equal(b"Bearer key",b"Bearer key")); assert!(!equal(b"Bearer Key",b"Bearer key"));
    }
    #[test] fn default_and_explicit_model() {
        let aliases = vec!["one".into(),"two".into()]; let mut v = json!({"prompt":"test"});
        assert!(apply_model(&mut v,&aliases)); assert_eq!(v["model"],"one");
        v["model"] = json!("two"); assert!(apply_model(&mut v,&aliases)); assert_eq!(v["model"],"two");
        v["model"] = json!("external"); assert!(!apply_model(&mut v,&aliases)); assert!(!apply_model(&mut json!([]),&aliases));
    }
    #[test] fn agent_context_defaults_and_legacy_values() {
        let mut config = Config::default();
        for pack in 0..3 { assert_eq!(context(&config, pack), 32768); }
        config.llm_contexts = [4096, 8192, 0];
        for pack in 0..3 { assert_eq!(context(&config, pack), 32768); }
        for size in [16384, 32768, 65536, 131072, 262144] {
            config.llm_contexts = [size; 3];
            for pack in 0..3 {
                assert_eq!(context(&config, pack), size);
                for variant in crate::catalog_view::llm_variants(pack) {
                    let alias = variant_alias(*variant).unwrap();
                    assert_eq!(alias_context(&config, &alias), size);
                }
            }
        }
    }
    #[test] fn davidau_mtp_preset_uses_only_its_own_projector() {
        let root = std::env::temp_dir().join(format!("peartolauncher-mtp-test-{}",std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("Models")).unwrap();
        let variants = crate::catalog_view::llm_variants(1);
        let text_variant = *variants.iter().find(|v| v.model == crate::catalog_view::QWEN_TURBO && v.vision.is_none() && v.draft.is_none()).unwrap();
        let vision_variant = *variants.iter().find(|v| v.model == crate::catalog_view::QWEN_TURBO && v.vision.is_some()).unwrap();
        let draft_variant = *variants.iter().find(|v| v.model == crate::catalog_view::QWEN_TURBO && v.draft.is_some()).unwrap();
        let filename = model_filename(text_variant.model).unwrap();
        let projector = model_filename(vision_variant.vision.unwrap()).unwrap();
        fs::write(root.join("Models").join(&filename),b"GGUFtest").unwrap();
        fs::write(root.join("Models").join(MODELS[1].1.unwrap()),b"GGUFtest").unwrap();
        let mut config = Config::default();
        let (ini, aliases) = preset(&root,&config).unwrap();
        assert_eq!(aliases, vec![variant_alias(text_variant).unwrap()]);
        assert!(ini.contains("spec-type = draft-mtp"));
        assert!(!ini.contains("spec-draft-model ="));
        assert!(ini.contains("no-mmproj = true"));
        fs::write(root.join("Models").join(&projector),b"GGUFtest").unwrap();
        config.llm_default = variant_alias(vision_variant).unwrap();
        let (ini, aliases) = preset(&root,&config).unwrap();
        assert_eq!(aliases.len(),2);
        assert_eq!(aliases[0],config.llm_default);
        assert_eq!(ini.matches("spec-type = draft-mtp").count(),2);
        assert!(ini.contains(&projector));
        assert!(!ini.contains(MODELS[1].1.unwrap()));
        let draft = model_filename(draft_variant.draft.unwrap()).unwrap();
        fs::write(root.join("Models").join(&draft), b"GGUFtest").unwrap();
        config.llm_default = variant_alias(draft_variant).unwrap();
        let (ini, aliases) = preset(&root, &config).unwrap();
        assert_eq!(aliases.len(), 3);
        assert_eq!(aliases[0], config.llm_default);
        let section = ini.split("\n\n")
            .find(|section| section.starts_with(&format!("[{}]\n", config.llm_default))).unwrap();
        assert!(section.contains("spec-type = draft-dflash\n"));
        assert!(section.contains(&draft));
        assert!(section.contains("no-mmproj = true"));
        assert!(!section.contains("draft-mtp"));
        assert_eq!(ini.matches("spec-type = draft-mtp").count(), 2);
        fs::remove_dir_all(root).unwrap();
    }
    #[test] fn preset_excludes_drafts_and_matches_projector() {
        let root = std::env::temp_dir().join(format!("peartolauncher-router-test-{}",std::process::id()));
        let _ = fs::remove_dir_all(&root); fs::create_dir_all(root.join("Models")).unwrap();
        for name in [MODELS[1].0,MODELS[1].1.unwrap(),"dspark-MiniCPM-OCR-1_0-Q8_0.gguf"] { fs::write(root.join("Models").join(name),b"GGUFtest").unwrap(); }
        let mut config=Config::default(); config.llm_contexts[1]=16384;
        config.llm_default=format!("{}-Vision",MODELS[1].0.trim_end_matches(".gguf"));
        let (text, aliases) = preset(&root, &config).unwrap();
        assert_eq!(aliases.len(),2); assert_eq!(aliases[0],config.llm_default);
        assert_eq!(text.matches("ctx-size = 16384").count(),2);
        assert!(text.contains("mmproj = ")); assert!(text.contains("no-mmproj = true")); assert!(!text.contains("dspark"));
        config.llm_contexts[1] = 8192;
        let (text, _) = preset(&root, &config).unwrap();
        assert_eq!(text.matches("ctx-size = 32768").count(), 2);
        for size in [131072, 262144] {
            config.llm_contexts[1] = size;
            let (text, _) = preset(&root, &config).unwrap();
            assert_eq!(text.matches(&format!("ctx-size = {size}")).count(), 2);
        }
        fs::remove_dir_all(root).unwrap();
    }
}
