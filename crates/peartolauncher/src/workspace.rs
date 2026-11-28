use peartolauncher::{Profile, web_url};
use std::{
    cell::RefCell,
    fs::{self, OpenOptions},
    io,
    os::windows::{ffi::OsStrExt, io::AsRawHandle, process::CommandExt},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    rc::Rc,
    sync::mpsc::{self, Receiver, SyncSender},
    time::Duration,
};

pub(crate) fn run_setup(
    command: &mut Command,
    cancel: &std::sync::atomic::AtomicBool,
) -> io::Result<()> {
    use std::sync::atomic::Ordering;
    let job = new_job()?;
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(error) => {
            unsafe { CloseHandle(job) };
            return Err(error);
        }
    };
    if unsafe { AssignProcessToJobObject(job, child.as_raw_handle()) } == 0 {
        let error = io::Error::last_os_error();
        let _ = child.kill();
        let _ = child.wait();
        unsafe { CloseHandle(job) };
        return Err(error);
    }
    let result = loop {
        if cancel.load(Ordering::Relaxed) {
            break Err(io::Error::other("Installation canceled"));
        }
        match child.try_wait() {
            Ok(None) => std::thread::sleep(Duration::from_millis(100)),
            Ok(Some(status)) if status.success() => break Ok(()),
            Ok(Some(status)) => {
                break Err(io::Error::other(format!(
                    "Dependency installation exited with {status}. Check the logs."
                )));
            }
            Err(error) => break Err(error),
        }
    };
    unsafe { CloseHandle(job) };
    let _ = child.wait();
    result
}

pub(crate) fn new_job() -> io::Result<HANDLE> {
    unsafe {
        let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
        if job.is_null() {
            return Err(io::Error::last_os_error());
        }
        let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        if SetInformationJobObject(
            job,
            JobObjectExtendedLimitInformation,
            (&limits as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
            std::mem::size_of_val(&limits) as u32,
        ) == 0
        {
            let error = io::Error::last_os_error();
            CloseHandle(job);
            return Err(error);
        }
        Ok(job)
    }
}
use webview2_com::{
    CreateCoreWebView2ControllerCompletedHandler, CreateCoreWebView2EnvironmentCompletedHandler,
    Microsoft::Web::WebView2::Win32::*,
};
use windows::core::PCWSTR;
use windows_sys::Win32::{
    Foundation::{CloseHandle, HANDLE, HWND, RECT},
    System::{JobObjects::*, Threading::CREATE_NO_WINDOW},
    UI::Shell::CommandLineToArgvW,
};

pub fn wide(value: impl AsRef<std::ffi::OsStr>) -> Vec<u16> {
    value.as_ref().encode_wide().chain([0]).collect()
}

pub struct Process {
    child: Running,
    job: HANDLE,
    _router: Option<Rc<crate::atomic_router::Router>>,
    dsh_ready: Option<Receiver<String>>,
    _short_root: Option<std::sync::Arc<crate::short_paths::ShortRoot>>,
}

enum Running {
    Child(Child, Option<SyncSender<String>>),
    Terminal(crate::terminal::Terminal),
}

impl Process {
    pub fn terminal_url(&self) -> Option<&str> {
        if let Running::Terminal(t) = &self.child { t.web_url() } else { None }
    }
    pub fn owns_router(&self) -> bool { self._router.is_some() }
    pub fn router(&self) -> Option<Rc<crate::atomic_router::Router>> { self._router.clone() }
    pub fn dsh_ready_url(&self) -> Option<String> { self.dsh_ready.as_ref()?.try_recv().ok() }
    pub fn pid(&self) -> u32 {
        unsafe { windows_sys::Win32::System::Threading::GetProcessId(self.handle()) }
    }

    pub fn exit_code(&self) -> Option<u32> {
        let mut code = 0u32;
        (unsafe { windows_sys::Win32::System::Threading::GetExitCodeProcess(self.handle(), &mut code) } != 0).then_some(code)
    }

    pub fn stop(&self) -> io::Result<()> {
        if unsafe { TerminateJobObject(self.job, 0) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    pub fn handle(&self) -> HANDLE {
        match &self.child {
            Running::Child(child, _) => child.as_raw_handle(),
            Running::Terminal(terminal) => terminal.handle(),
        }
    }

    pub fn running(&mut self) -> bool {
        match &mut self.child {
            Running::Child(child, _) => matches!(child.try_wait(), Ok(None)),
            Running::Terminal(terminal) => terminal.running(),
        }
    }
    pub fn input(&self, line: String) -> bool {
        match &self.child {
            Running::Terminal(terminal) => terminal.input(line),
            Running::Child(_, sender) => sender
                .as_ref()
                .is_some_and(|sender| sender.try_send(line).is_ok()),
        }
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        unsafe {
            CloseHandle(self.job);
        }
        match &mut self.child {
            Running::Child(child, _) => { let _ = child.kill(); let _ = child.wait(); }
            Running::Terminal(_) => {}
        }
    }
}

pub fn resolve(root: &Path, value: &str) -> PathBuf {
    let p = Path::new(value);
    if p.is_absolute() {
        p.to_owned()
    } else {
        root.join(p)
    }
}

pub(crate) fn app_environment(
    root: &Path,
    id: &str,
) -> io::Result<Vec<(&'static str, std::ffi::OsString)>> {
    let home = root.join("Apps").join(id).join("State");
    let cache = root.join("Cache").join(id);
    let temp = root.join("Temp").join(id);
    let output = crate::storage::app_output_dir(root,id);
    let (appdata,local) = if id == "llm-wiki" {
        // Tauri's known-folder resolver verifies these Windows-standard paths.
        (home.join("AppData/Roaming"),home.join("AppData/Local"))
    } else { (home.join("AppData"),home.join("LocalAppData")) };
    for path in [&home, &cache, &temp, &output, &appdata, &local] {
        crate::storage::managed_dir(root, path)?;
    }
    let mut values = [
        ("HOME", home.clone()),
        ("USERPROFILE", home.clone()),
        ("N8N_USER_FOLDER", home.clone()),
        ("PINOKIO_HOME", home.clone()),
        ("XDG_CONFIG_HOME", home.join("Config")),
        ("XDG_DATA_HOME", home.join("Data")),
        ("XDG_CACHE_HOME", cache.clone()),
        ("APPDATA", appdata),
        ("LOCALAPPDATA", local),
        ("TEMP", temp.clone()),
        ("TMP", temp),
        ("HF_HOME", cache.join("HF_HOME")),
        ("TORCH_HOME", cache.join("torch")),
        ("GRADIO_TEMP_DIR", cache.join("gradio")),
        ("PIP_CACHE_DIR", cache.join("pip")),
        ("UV_CACHE_DIR", cache.join("uv")),
        ("npm_config_cache", cache.join("npm")),
        ("AI_LAUNCHER_OUTPUT", output),
    ]
    .into_iter()
    .map(|(key, path)| (key, path.into_os_string()))
    .collect::<Vec<_>>();
    if id == "kimodo" {
        values.push(("SERVER_NAME", "127.0.0.1".into()));
        // Preserve the former Kimodo adapter's CPU text encoder default.
        if std::env::var_os("TEXT_ENCODER_DEVICE").is_none() {
            values.push(("TEXT_ENCODER_DEVICE", "cpu".into()));
        }
    }
    if id == "deepseek-harness" {
        values.push(("DSH_HOME", home.clone().into_os_string()));
        if std::env::var_os("AI_LAUNCHER_LOCAL_KEY").is_none() {
            values.push(("AI_LAUNCHER_LOCAL_KEY", "local".into()));
        }
    }
    if id == "atomic-agent" {
        values.push(("ATOMIC_AGENT_STATE_DIR", home.clone().into_os_string()));
    }
    if id == "llm-wiki" {
        values.push(("LLM_WIKI_BIND_HOST", "127.0.0.1".into()));
        // Tauri manages its own native WebView2 directory. Do not override it;
        // an existing cache in the former portable directory is left intact.
    }
    Ok(values)
}

pub(crate) fn private_path(
    paths: impl IntoIterator<Item = PathBuf>,
) -> io::Result<std::ffi::OsString> {
    let system = PathBuf::from(
        std::env::var_os("SystemRoot")
            .ok_or("SystemRoot is missing")
            .map_err(io::Error::other)?,
    );
    std::env::join_paths(paths.into_iter().chain([system.join("System32"), system]))
        .map_err(io::Error::other)
}

// Only adapt the documented listening call in the pinned upstream package.
// No launcher code is executed in JS; these are patches to third-party sources.
fn loopback_source(text: &str, old: &str, new: &str) -> io::Result<Option<String>> {
    match (text.matches(old).count(), text.matches(new).count()) {
        (0, 1) => Ok(None),
        (1, 0) => Ok(Some(text.replacen(old, new, 1))),
        _ => Err(io::Error::other("Unexpected server source. Startup blocked to prevent listening on the network.")),
    }
}
fn patch_loopback(root: &Path, path: &Path, old: &str, new: &str) -> io::Result<()> {
    use std::os::windows::fs::MetadataExt;
    let parent = path.parent().ok_or_else(|| io::Error::other("Missing server directory"))?;
    crate::storage::managed_dir(root, parent)?;
    let meta = fs::symlink_metadata(path)?;
    if !meta.is_file() || meta.file_attributes() & 0x400 != 0 {
        return Err(io::Error::other("Invalid server source"));
    }
    if let Some(updated) = loopback_source(&fs::read_to_string(path)?, old, new)? {
        use std::io::Write;
        let temp = path.with_extension("launcher-loopback.tmp");
        let mut file = OpenOptions::new().write(true).create_new(true).open(&temp)?;
        let result = (|| { file.write_all(updated.as_bytes())?; file.sync_all()?; drop(file); fs::rename(&temp, path) })();
        if result.is_err() { let _ = fs::remove_file(temp); }
        result?;
    }
    Ok(())
}
pub(crate) fn restrict_ostris(root: &Path, cwd: &Path) -> io::Result<()> {
    patch_loopback(root, &cwd.join("ui/cron/fileServer.ts"),
        "server.listen(publicPort);", "server.listen(publicPort, '127.0.0.1');")
}

pub(crate) fn restrict_remotion(root: &Path, cwd: &Path) -> io::Result<()> {
    patch_loopback(root, &cwd.join("node_modules/@remotion/renderer/dist/port-config.js"),
        "const response = { host, hostsToTry };",
        "const response = { host: '127.0.0.1', hostsToTry: ['127.0.0.1'] };")
}
pub(crate) fn restrict_pinokio(root: &Path, cwd: &Path) -> io::Result<()> {
    patch_loopback(root, &cwd.join("node_modules/pinokiod/server/index.js"),
        "this.server.listen(this.port, () => {", "this.server.listen(this.port, '127.0.0.1', () => {")
}

const BOLT_CLOUDFLARE_DEFAULT: &str = "cloudflare({ viteEnvironment: { name: 'ssr' } })";
const BOLT_CLOUDFLARE_STATE: &str = "cloudflare({ viteEnvironment: { name: 'ssr' }, persistState: process.env.PEARTO_BOLT_STATE ? { path: process.env.PEARTO_BOLT_STATE } : true })";

fn prepare_bolt_state(root: &Path, cwd: &Path) -> io::Result<PathBuf> {
    let config = cwd.join("vite.config.ts");
    patch_loopback(root, &config, BOLT_CLOUDFLARE_DEFAULT, BOLT_CLOUDFLARE_STATE)
        .map_err(|error| io::Error::other(format!("Configuring Bolt state: {error}")))?;
    // workerd opens SQLite files far below this directory. Keep the base short
    // and preserve the existing databases when upgrading an installed copy.
    let state = root.join("Apps/bolt-diy/State");
    crate::storage::managed_dir(root, &state)?;
    let target = state.join("cf");
    let legacy = cwd.join(".wrangler/state");
    if !crate::skills::checked(root, &target).map_err(io::Error::other)?
        && crate::skills::checked(root, &legacy).map_err(io::Error::other)?
    {
        if !legacy.is_dir() {
            return Err(io::Error::other("Invalid previous Bolt state directory"));
        }
        fs::rename(&legacy, &target)?;
    }
    crate::storage::managed_dir(root, &target)?;
    Ok(target)
}

#[cfg(test)]
#[test]
#[ignore = "requires the locally installed Bolt and portable Node"]
fn bolt_preview_serves_http_with_short_state() {
    use std::io::Write;
    use std::sync::atomic::{AtomicBool, Ordering};

    let root = PathBuf::from(std::env::var_os("PEARTO_BOLT_PROBE_DATA").unwrap());
    let settings: peartolauncher::Config =
        serde_json::from_slice(&fs::read(root.join("Config/settings.json")).unwrap()).unwrap();
    let profile = &settings.profiles["bolt-diy"];
    let cwd = resolve(&root, &profile.cwd);
    let exe = resolve(&root, &profile.program);
    let stamp = std::process::id();
    let config = cwd.join(format!("vite.probe-{stamp}.config.ts"));
    let source = fs::read_to_string(cwd.join("vite.config.ts")).unwrap();
    let patched = loopback_source(&source, BOLT_CLOUDFLARE_DEFAULT, BOLT_CLOUDFLARE_STATE)
        .unwrap().unwrap_or(source);
    OpenOptions::new().write(true).create_new(true).open(&config).unwrap()
        .write_all(patched.as_bytes()).unwrap();

    let state = root.join(format!("Temp/b{stamp}"));
    let log = root.join(format!("Temp/bolt-probe-{stamp}.log"));
    let stdout = OpenOptions::new().write(true).create_new(true).open(&log).unwrap();
    let stderr = stdout.try_clone().unwrap();
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let mut command = Command::new(exe);
    command.current_dir(cwd).creation_flags(CREATE_NO_WINDOW)
        .env("CLOUDFLARE_CF_FETCH_ENABLED", "false")
        .env("PEARTO_BOLT_STATE", &state)
        .env("TMP", root.join("Temp")).env("TEMP", root.join("Temp"))
        .args(["node_modules/vite/bin/vite.js", "preview", "--config"]).arg(&config)
        .args(["--host", "127.0.0.1", "--port", &port.to_string(), "--strictPort"])
        .stdout(stdout).stderr(stderr);
    let cancel = AtomicBool::new(false);
    let status = std::thread::scope(|scope| {
        let worker = scope.spawn(|| run_setup(&mut command, &cancel));
        let client = reqwest::blocking::Client::builder().no_proxy()
            .timeout(Duration::from_secs(3)).build().unwrap();
        let mut status = None;
        for _ in 0..30 {
            if let Ok(reply) = client.get(format!("http://127.0.0.1:{port}/")).send() {
                status = Some(reply.status());
                break;
            }
            if worker.is_finished() { break; }
            std::thread::sleep(Duration::from_millis(500));
        }
        cancel.store(true, Ordering::Release);
        let _ = worker.join();
        status
    });
    let _ = fs::remove_file(config);
    assert_eq!(status, Some(reqwest::StatusCode::OK), "Vedi {}", log.display());
}

fn relocate_toolkit_venv(root: &Path, cwd: &Path, python: &Path) -> io::Result<()> {
    use std::os::windows::fs::MetadataExt;

    let home = python.parent().ok_or_else(|| io::Error::other("Invalid Python runtime"))?;
    // Older profiles used the toolkit's own managed interpreter.
    if home.file_name().and_then(|name| name.to_str()) != Some("p") {
        return Ok(());
    }
    let venv = cwd.join(".venv");
    crate::storage::managed_dir(root, &venv)?;
    let cfg = venv.join("pyvenv.cfg");
    let meta = fs::symlink_metadata(&cfg)?;
    if !meta.is_file() || meta.file_attributes() & 0x400 != 0 {
        return Err(io::Error::other("Invalid AI Toolkit Python configuration"));
    }
    let original = fs::read_to_string(&cfg)?;
    let mut updated = String::new();
    for line in original.lines() {
        let key = line.split_once('=').map(|(key, _)| key.trim());
        match key {
            Some("home") => updated.push_str(&format!("home = {}", home.display())),
            Some(key @ ("executable" | "base-executable")) => {
                updated.push_str(&format!("{key} = {}", python.display()));
            }
            _ => updated.push_str(line),
        }
        updated.push('\n');
    }
    if updated != original {
        fs::write(cfg, updated)?;
    }
    Ok(())
}

pub fn spawn(root: &Path, id: &str, profile: &Profile) -> io::Result<Process> {
    spawn_managed(root, id, profile, None, None, None)
}
pub fn spawn_managed(root: &Path, id: &str, profile: &Profile, router: Option<Rc<crate::atomic_router::Router>>, cloud: Option<&crate::chatgpt::Connection>, bridge: Option<&crate::bolt_bridge::Bridge>) -> io::Result<Process> {
    if peartolauncher::safe_relative(id).is_none() || id.contains('/') {
        return Err(io::Error::other("Invalid application ID"));
    }
    let mut executable = resolve(root, &profile.program);
    if profile.managed && crate::node_runtime::version_for(id).is_some()
        && executable.file_name().is_some_and(|name| name.eq_ignore_ascii_case("node.exe"))
    {
        let version = crate::node_runtime::version_for(id).unwrap();
        if !crate::node_runtime::executable(root, version).is_file() {
            if let Some(source) = executable.parent() {
                crate::node_runtime::ensure_from(root, version, source)?;
            }
        }
        let shared = crate::node_runtime::executable(root, version);
        if shared.is_file() { executable = shared; }
    }
    if !executable
        .extension()
        .is_some_and(|x| x.eq_ignore_ascii_case("exe"))
    {
        return Err(io::Error::other(
            "Select an .exe file. For scripts, select the interpreter and pass the script as an argument.",
        ));
    }
    let home = root.join("Apps").join(id);
    let mut env = app_environment(root, id)?;
    if profile.managed && crate::skills::is_shared_client(id) {
        // Keep the user proxy exclusions and always bypass proxy for local MCP.
        let inherited=std::env::var("NO_PROXY").or_else(|_|std::env::var("no_proxy")).unwrap_or_default();
        env.retain(|(key,_)|*key!="NO_PROXY");
        env.push(("NO_PROXY",format!("127.0.0.1,localhost,::1{}",if inherited.is_empty(){String::new()}else{format!(",{inherited}")}).into()));
    }
    if let Some(cloud)=cloud {
        if profile.managed && crate::skills::is_agent(id){
            env.retain(|(k,_)|*k!="AI_LAUNCHER_CHATGPT_KEY");
            env.push(("AI_LAUNCHER_CHATGPT_KEY",cloud.key.clone().into()));
            if id=="atomic-agent" && router.is_none(){env.push(("ATOMIC_AGENT_TUI_SKIP_LLAMA_SETUP","1".into()));}
        }
    }
    if let Some(router) = &router {
        let key_name = match id { "deepseek-harness" => Some("AI_LAUNCHER_LOCAL_KEY"), "atomic-agent" => Some("ATOMIC_AGENT_LLAMA_API_KEY"), _ => None };
        if let Some(key_name) = key_name {
            env.retain(|(key, _)| *key != key_name);
            env.push((key_name, router.key().into()));
        }
        if !env.iter().any(|(key,_)|*key=="NO_PROXY") { env.push(("NO_PROXY", "127.0.0.1,localhost,::1".into())); }
        if id == "atomic-agent" && profile.managed {
            // The launcher already configured a local model/provider; skip the upstream download wizard.
            env.push(("ATOMIC_AGENT_TUI_SKIP_LLAMA_SETUP", "1".into()));
        }
    }
    let log = OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .open(root.join("Logs").join(format!("{id}.log")))?;
    let mut cwd = if profile.cwd.is_empty() {
        executable.parent().unwrap_or(&home).to_owned()
    } else {
        resolve(root, &profile.cwd)
    };
    if profile.managed {
        let versions = home.join("Versions");
        crate::storage::managed_dir(root, &versions)?;
        let versions = fs::canonicalize(versions)?;
        if !(fs::canonicalize(&executable)?.starts_with(&versions)
            || (crate::node_runtime::version_for(id).is_some()
                && crate::node_runtime::is_managed_path(root, &executable)))
            || !fs::canonicalize(&cwd)?.starts_with(&versions)
        {
            return Err(io::Error::other(
                "Program or directory is outside the managed installation",
            ));
        }
        let mut paths = vec![executable.parent().unwrap().to_owned()];
        if matches!(id, "comfyui-portable" | crate::catalog_view::COMFY_RUNTIME) {
            let config = crate::storage::read_config(&root.join("Config/settings.json")).ok();
            if config.is_some_and(|config| config.link_higgsfield) {
                crate::higgsfield::prepare_comfy_nodes(root, &cwd).map_err(io::Error::other)?;
            }
            env.push(("PEARTO_HIGGSFIELD_LAUNCHER", std::env::current_exe()?.into_os_string()));
            env.push(("PEARTO_HIGGSFIELD_DATA", root.as_os_str().to_owned()));
        }
        if id == crate::catalog_view::COMFY_RUNTIME
            && let Some(version) = cwd.parent()
        {
            let git = version.join("Runtime/Git/cmd/git.exe");
            if crate::skills::checked(root, &git).map_err(io::Error::other)? && git.is_file() {
                paths.push(git.parent().unwrap().to_owned());
                env.push(("GIT_PYTHON_GIT_EXECUTABLE", git.into_os_string()));
            }
        }
        if crate::node_runtime::version_for(id).is_some() {
            let shared_node = executable.file_name().is_some_and(|name| name.eq_ignore_ascii_case("node.exe"));
            if !shared_node {
                if let Some(version) = crate::node_runtime::version_for(id) {
                    let runtime = crate::node_runtime::runtime(root, version);
                    if runtime.join("node.exe").is_file() { paths.insert(0, runtime); }
                }
            }
        }
        if id == "flashvsr-v0-6" && profile.args == "-u webui.py --port 7862" {
            let bin = fs::canonicalize(cwd.join("bin"))?;
            let ffmpeg = fs::canonicalize(bin.join("ffmpeg.exe"))?;
            if !bin.starts_with(&versions) || !ffmpeg.starts_with(&bin) || !ffmpeg.is_file() {
                return Err(io::Error::other("FFmpeg is outside the managed FlashVSR installation"));
            }
            paths.insert(0, bin);
        }
        if id == "llm-wiki" {
            if let Some(node)=crate::mcp::wiki_bridge_node(root,profile).map_err(io::Error::other)? {
                paths.insert(0,node.parent().ok_or_else(||io::Error::other("Missing LLM Wiki Node.js directory"))?.to_owned());
            }
        }
        if crate::skills::is_skill_target(id) {
            if let Some(skill) = crate::skills::find("browser-use") {
                if crate::skills::status(root, id, skill) == crate::skills::Status::Enabled {
                    if let Some(cli) = crate::installer::browser_cli(root) {
                        paths.push(cli.parent().unwrap().to_owned());
                        env.push(("BROWSER_USE_AUTO_LOGIN", "false".into()));
                    }
                }
            }
        }
        env.push(("PATH", private_path(paths)?));
        env.extend([
            ("PYTHONNOUSERSITE", "1".into()),
            ("PYTHONPATH", "".into()),
            ("PYTHONHOME", "".into()),
            ("NODE_PATH", "".into()),
            ("NODE_OPTIONS", "".into()),
        ]);
    }
    let mut args = arguments(&profile.args);
    // Validate the installed executable and original working directory above,
    // then run agents in user data, not inside their versioned installation.
    if profile.managed && crate::skills::is_agent(id) {
        if id == "deepseek-harness" {
            crate::dsh_web::ensure_root_include_fallback(root, &cwd)?;
            let script = cwd.join(args.first().ok_or_else(|| io::Error::other("Missing DSH script"))?);
            if !crate::skills::checked(root, &script).map_err(io::Error::other)? || !script.is_file() {
                return Err(io::Error::other("DSH script unavailable"));
            }
            args[0] = script.into_os_string();
        }
        cwd = crate::mcp::agent_workspace(root, id)?;
    }
    if profile.managed && id == "ai-toolkit-di-ostris" {
        relocate_toolkit_venv(root, &cwd, &executable)?;
        restrict_ostris(root, &cwd)?;
        if !args.iter().any(|arg| arg == "--no-browser") { args.push("--no-browser".into()); }
    }
    if profile.managed && id == "pinokio" {
        if !executable.file_name().is_some_and(|name| name.eq_ignore_ascii_case("node.exe")) {
            return Err(io::Error::other("Update Pinokio from the Catalog to use the integrated server mode"));
        }
        restrict_pinokio(root, &cwd)?;
    }
    if profile.managed && id == "remotion" {
        restrict_remotion(root, &cwd)?;
    }
    // Perform verification and writes via Data, and only shorten paths at the
    // process boundary. User state keeps the same physical paths.
    let short_root = if profile.managed { crate::short_paths::ShortRoot::acquire(root) } else { None };
    let launch_path = |path: &Path| short_root.as_ref().map_or_else(|| path.to_owned(), |short| short.path(path));
    let launch_executable = launch_path(&executable);
    let launch_cwd = launch_path(&cwd);
    if let Some(short) = &short_root {
        for (key, value) in &mut env {
            match *key {
                "PATH" => {
                    *value = std::env::join_paths(std::env::split_paths(value).map(|path| short.path(&path)))
                        .map_err(io::Error::other)?;
                }
                "TMP" | "TEMP" => *value = short.path(Path::new(value)).into_os_string(),
                _ => {}
            }
        }
    }
    let mut cmd = Command::new(&launch_executable);
    cmd.current_dir(&launch_cwd)
        .args(args)
        .envs(env.iter().map(|(key, value)| (*key, value)));
    if id == "llm-wiki" && profile.managed {
        // Keep APPDATA, LOCALAPPDATA and USERPROFILE consistent with the
        // existing Windows-standard profile folders created by app_environment.
        cmd.env("RUST_BACKTRACE", "full");
    }
    if profile.managed && id == "pinokio" {
        cmd.env("PINOKIO_NETWORK_ACTIVE", "0")
            .env("PINOKIO_HTTPS_ACTIVE", "0");
    }
    if profile.managed && id == "bolt-diy" {
        cmd.env("BROWSER", "none").env("CLOUDFLARE_CF_FETCH_ENABLED","false")
            .env("PEARTO_BOLT_STATE", prepare_bolt_state(root, &cwd)?);
    }
    if profile.managed && id == "n8n" {
        let bridge = bridge.ok_or_else(||io::Error::other("Shared n8n bridge unavailable"))?;
        let extensions = root.join("Apps/n8n/State/.n8n/custom/NexusSuite");
        crate::storage::managed_dir(root,&extensions)?;
        let node = extensions.join("NexusSuite.node.js");
        if crate::skills::checked(root,&node).map_err(io::Error::other)? && !node.is_file() { return Err(io::Error::other("Invalid n8n node path")); }
        fs::write(&node,include_bytes!("n8n/PeartoLauncher.node.js"))?;
        // The default .n8n/custom directory is scanned recursively by n8n.
        // Do not replace N8N_CUSTOM_EXTENSIONS or personal credentials.
        cmd.env("NEXUS_N8N_URL",bridge.base_url()).env("NEXUS_N8N_KEY",bridge.key());
        cmd.env("N8N_LISTEN_ADDRESS", "127.0.0.1")
            .env("N8N_HOST", "127.0.0.1")
            .env("N8N_PORT", "5678")
            .env("N8N_SECURE_COOKIE", "false")
            .env("N8N_PERSONALIZATION_ENABLED", "false");
    }
    if profile.managed && id == "transcribr" {
        let model_cache = root.join("Models/transcribr-whisper-large-v3/cache/HF_HOME");
        crate::storage::managed_dir(root, &model_cache)?;
        cmd.env("HF_HOME", model_cache).env("PYTHONUTF8", "1");
    }
    cmd.stdin(Stdio::null());
    let dsh_web = id == "deepseek-harness" && profile.managed && !profile.terminal;
    let dsh_logs = if dsh_web { Some((log.try_clone()?, log.try_clone()?)) } else { None };
    unsafe {
        let job = new_job()?;
        if profile.terminal && profile.conpty {
            return match crate::terminal::Terminal::launch(
                &launch_executable,
                &profile.args,
                &launch_cwd,
                &env,
                log,
                job,
                id == "atomic-agent" && profile.managed,
            ) {
                Ok(child) => Ok(Process {
                    child: Running::Terminal(child),
                    job,
                    _router: router,
                    dsh_ready: None,
                    _short_root: short_root,
                }),
                Err(e) => {
                    CloseHandle(job);
                    Err(e)
                }
            };
        }
        // DSH announces a process-specific authentication URL on stdout/stderr.
        // Pipe both streams so it never reaches the on-disk log unfiltered.
        if dsh_web {
            cmd.creation_flags(CREATE_NO_WINDOW).stdout(Stdio::piped()).stderr(Stdio::piped());
        } else if id == "llm-wiki" {
            // A GUI-subsystem process still receives explicit stdout/stderr handles.
            // Never add a console window or pass the native app through ConPTY.
            match log.try_clone() {
                Ok(stdout) => { cmd.stdout(stdout).stderr(log); }
                Err(err) => { CloseHandle(job); return Err(err); }
            }
        } else if !profile.endpoint.is_empty() || profile.terminal {
            match log.try_clone() {
                Ok(stdout) => {
                    cmd.creation_flags(CREATE_NO_WINDOW)
                        .stdout(stdout)
                        .stderr(log);
                }
                Err(err) => {
                    CloseHandle(job);
                    return Err(err);
                }
            }
        }
        if profile.terminal {
            cmd.stdin(Stdio::piped());
        }
        let mut child = match cmd.spawn() {
            Ok(child) => child,
            Err(error) => {
                CloseHandle(job);
                return Err(error);
            }
        };
        if AssignProcessToJobObject(job, child.as_raw_handle()) == 0 {
            let error = io::Error::last_os_error();
            let _ = child.kill();
            let _ = child.wait();
            CloseHandle(job);
            return Err(error);
        }
        let dsh_ready = if let Some((stdout_log, stderr_log)) = dsh_logs {
            let (tx, rx) = mpsc::sync_channel(1);
            if let Some(stdout) = child.stdout.take() { crate::dsh_web::pump(stdout, stdout_log, tx.clone()); }
            if let Some(stderr) = child.stderr.take() { crate::dsh_web::pump(stderr, stderr_log, tx); }
            Some(rx)
        } else { None };
        let sender = child.stdin.take().map(|mut input| {
            use io::Write;
            let (sender, receiver) = mpsc::sync_channel::<String>(8);
            std::thread::spawn(move || {
                while let Ok(line) = receiver.recv() {
                    let line = line
                        .strip_suffix('\r')
                        .map(|s| format!("{s}\r\n"))
                        .unwrap_or(line);
                    if input
                        .write_all(line.as_bytes())
                        .and_then(|()| input.flush())
                        .is_err()
                    {
                        break;
                    }
                }
            });
            sender
        });
        Ok(Process {
            child: Running::Child(child, sender),
            job,
            _router: router,
            dsh_ready,
            _short_root: short_root,
        })
    }
}

pub(crate) fn arguments(args: &str) -> Vec<std::ffi::OsString> {
    use std::os::windows::ffi::OsStringExt;
    let line = wide(format!("programme {args}"));
    unsafe {
        let mut count = 0;
        let argv = CommandLineToArgvW(line.as_ptr(), &mut count);
        if argv.is_null() {
            return Vec::new();
        }
        let result = (1..count as usize)
            .map(|i| {
                let arg = *argv.add(i);
                let len = (0..).take_while(|&j| *arg.add(j) != 0).count();
                std::ffi::OsString::from_wide(std::slice::from_raw_parts(arg, len))
            })
            .collect();
        windows_sys::Win32::Foundation::LocalFree(argv.cast());
        result
    }
}

fn probe(endpoint: &str, key: &str, n8n_start: bool) -> Result<bool, String> {
    let url = web_url(endpoint).ok_or("Enter a valid HTTP or HTTPS address")?;
    let mut builder = reqwest::blocking::Client::builder();
    if url.host_str() == Some("127.0.0.1") { builder = builder.no_proxy(); }
    let client = builder
        .timeout(Duration::from_secs(3))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|e| e.to_string())?;
    let mut request = client.get(url.clone());
    if !key.is_empty() {
        request = request.bearer_auth(key);
    }
    let response = request.send().map_err(|e| e.to_string())?;
    if response.status().is_success() {
        Ok(n8n_start
            && url.as_str() == "http://127.0.0.1:5678/healthz/readiness"
            && n8n_needs_owner(&client))
    } else {
        Err(format!(
            "The endpoint returned HTTP {}",
            response.status().as_u16()
        ))
    }
}

fn n8n_needs_owner(client: &reqwest::blocking::Client) -> bool {
    use std::io::Read;
    client.get("http://127.0.0.1:5678/rest/settings").send()
        .and_then(reqwest::blocking::Response::error_for_status)
        .ok()
        .and_then(|response| {
            serde_json::from_reader::<_, serde_json::Value>(response.take(1024 * 1024)).ok()
        })
        .and_then(|settings| settings["data"]["userManagement"]["showSetupOnFirstLoad"].as_bool())
        .unwrap_or(false)
}

pub fn check(
    endpoint: String,
    key: String,
    attempts: usize,
    n8n_start: bool,
) -> Receiver<Result<bool, String>> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        for i in 0..attempts {
            let result = probe(&endpoint, &key, n8n_start);
            if result.is_ok() || i + 1 == attempts {
                let _ = tx.send(result);
                break;
            }
            std::thread::sleep(Duration::from_millis(650));
        }
    });
    rx
}

pub type Browser = Rc<RefCell<Option<std::result::Result<ICoreWebView2Controller, String>>>>;

// WebView callbacks must return before a native modal dialog is opened.
// Queue the deferral on the same STA; the launcher window drains it on WM_APP.
struct PermissionRequest {
    args: ICoreWebView2PermissionRequestedEventArgs,
    deferral: ICoreWebView2Deferral,
    browser: std::rc::Weak<RefCell<Option<Result<ICoreWebView2Controller, String>>>>,
    origin: String,
    kind: COREWEBVIEW2_PERMISSION_KIND,
}
thread_local! {
    static PERMISSIONS: RefCell<std::collections::VecDeque<PermissionRequest>> = RefCell::new(std::collections::VecDeque::new());
    static PERMISSION_DIALOG_ACTIVE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}
fn permission_origin(request: &str, target: &str) -> Option<String> {
    let request = web_url(request)?;
    let target = web_url(target)?;
    if request.origin() != target.origin() { return None; }
    Some(request.origin().ascii_serialization())
}
fn permission_name(kind: COREWEBVIEW2_PERMISSION_KIND) -> &'static str {
    match kind {
        COREWEBVIEW2_PERMISSION_KIND_MICROPHONE => "microphone",
        COREWEBVIEW2_PERMISSION_KIND_CAMERA => "camera",
        COREWEBVIEW2_PERMISSION_KIND_GEOLOCATION => "location",
        COREWEBVIEW2_PERMISSION_KIND_NOTIFICATIONS => "notifications",
        COREWEBVIEW2_PERMISSION_KIND_CLIPBOARD_READ => "clipboard access",
        COREWEBVIEW2_PERMISSION_KIND_FILE_READ_WRITE => "read and write access to files and folders",
        COREWEBVIEW2_PERMISSION_KIND_MULTIPLE_AUTOMATIC_DOWNLOADS => "multiple automatic downloads",
        COREWEBVIEW2_PERMISSION_KIND_AUTOPLAY => "autoplay",
        COREWEBVIEW2_PERMISSION_KIND_LOCAL_FONTS => "local fonts",
        COREWEBVIEW2_PERMISSION_KIND_WINDOW_MANAGEMENT => "window management",
        COREWEBVIEW2_PERMISSION_KIND_OTHER_SENSORS => "device sensors",
        COREWEBVIEW2_PERMISSION_KIND_MIDI_SYSTEM_EXCLUSIVE_MESSAGES => "MIDI devices",
        _ => "additional browser permission",
    }
}
pub fn process_permissions(parent: HWND) {
    use windows_sys::Win32::UI::WindowsAndMessaging::*;
    // MessageBox pumps messages: never open a second prompt recursively.
    if PERMISSION_DIALOG_ACTIVE.with(|v| v.replace(true)) { return; }
    loop {
        let Some(request) = PERMISSIONS.with(|q| q.borrow_mut().pop_front()) else { break; };
        let live = || request.browser.upgrade().is_some_and(|b| {
            let state=b.borrow();
            let Some(Ok(controller))=state.as_ref() else { return false; };
            unsafe {
                let Ok(view)=controller.CoreWebView2() else { return false; };
                let mut source=windows::core::PWSTR::null();
                if view.Source(&mut source).is_err() { return false; }
                permission_origin(&webview2_com::CoTaskMemPWSTR::from(source).to_string(), &request.origin).is_some()
            }
        });
        let allowed = live() && unsafe { MessageBoxW(parent,
            wide(format!("{} requests {}.\nAllow this request?",request.origin,permission_name(request.kind))).as_ptr(),
            wide("PeartoLauncher · Permission request").as_ptr(), MB_YESNO|MB_DEFBUTTON2|MB_ICONQUESTION) == IDYES };
        unsafe {
            let _ = request.args.SetState(if allowed && live() { COREWEBVIEW2_PERMISSION_STATE_ALLOW } else { COREWEBVIEW2_PERMISSION_STATE_DENY });
            let _ = request.deferral.Complete();
        }
    }
    PERMISSION_DIALOG_ACTIVE.with(|v| v.set(false));
}

pub fn webview_version() -> std::result::Result<String, String> {
    let mut version = windows::core::PWSTR::null();
    unsafe { GetAvailableCoreWebView2BrowserVersionString(PCWSTR::null(), &mut version) }.map_err(
        |_| {
            "Microsoft Edge WebView2 Runtime is missing. Install it to open web tabs."
                .to_owned()
        },
    )?;
    Ok(webview2_com::CoTaskMemPWSTR::from(version).to_string())
}

pub fn port_occupied(endpoint: &str) -> bool {
    let Some(url) = web_url(endpoint) else {
        return false;
    };
    let Some(port) = url.port_or_known_default() else {
        return false;
    };
    let host = match url.host() {
        Some(url::Host::Ipv4(ip)) if ip.is_loopback() => std::net::IpAddr::V4(ip),
        Some(url::Host::Ipv6(ip)) if ip.is_loopback() => std::net::IpAddr::V6(ip),
        Some(url::Host::Domain("localhost")) => std::net::Ipv4Addr::LOCALHOST.into(),
        _ => return false,
    };
    std::net::TcpListener::bind((host, port)).is_err()
}

pub fn create_browser(parent: HWND, profile_dir: &Path, downloads: &Path, url: &str) -> Browser {
    create_browser_configured(parent,profile_dir,downloads,url,None)
}

pub fn create_browser_configured(parent: HWND, profile_dir: &Path, downloads: &Path, url: &str, init_script: Option<String>) -> Browser {
    create_browser_content(parent, profile_dir, downloads, url, init_script, None)
}

pub fn create_browser_html(parent: HWND, profile_dir: &Path, downloads: &Path, html: &str) -> Browser {
    create_browser_content(parent, profile_dir, downloads, "about:blank", None, Some(html))
}

fn create_browser_content(parent: HWND, profile_dir: &Path, downloads: &Path, url: &str, init_script: Option<String>, html: Option<&str>) -> Browser {
    let browser: Browser = Rc::new(RefCell::new(None));
    let state = browser.clone();
    let target = wide(url);
    let html = html.map(wide).map(Rc::new);
    let terminal = url::Url::parse(url).ok().is_some_and(|u| u.host_str()==Some("127.0.0.1") && u.path().starts_with("/atomic-terminal/"));
    let terminal_url = url.to_owned();
    let downloads = downloads.to_owned();
    let parent = windows::Win32::Foundation::HWND(parent);
    let handler = CreateCoreWebView2EnvironmentCompletedHandler::create(Box::new(
        move |status, env| {
            let Some(env) = env.filter(|_| status.is_ok()) else {
                *state.borrow_mut() = Some(Err(
                    "Microsoft Edge WebView2 Runtime unavailable.".into()
                ));
                return Ok(());
            };
            let output = state.clone();
            let terminal_url = terminal_url.clone();
            let init_script = init_script.clone();
            let html = html.clone();
            let controller = CreateCoreWebView2ControllerCompletedHandler::create(Box::new(
                move |status, controller| {
                    let result = status
                        .and_then(|_| {
                            let controller = controller.ok_or_else(windows::core::Error::empty)?;
                            let view = unsafe { controller.CoreWebView2()? };
                            unsafe {
                                controller.SetIsVisible(false)?;
                                let settings = view.Settings()?;
                                settings.SetIsWebMessageEnabled(false)?;
                                settings.SetAreHostObjectsAllowed(false)?;
                                if terminal {
                                    settings.SetAreDefaultContextMenusEnabled(false)?;
                                    // Terminal zoom is handled as font size, not browser page zoom.
                                    settings.SetIsZoomControlEnabled(false)?;
                                    controller.SetZoomFactor(1.0)?;
                                    if let Ok(modern_settings) = settings.cast::<ICoreWebView2Settings3>() {
                                        modern_settings.SetAreBrowserAcceleratorKeysEnabled(false)?;
                                    }
                                    let browser = Rc::downgrade(&output);
                                    let loaded = webview2_com::NavigationCompletedEventHandler::create(Box::new(move |_, args| {
                                        let mut success = Default::default();
                                        if let Some(args) = args { args.IsSuccess(&mut success)?; }
                                        if success.as_bool()
                                            && windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow() == parent.0
                                            && let Some(browser) = browser.upgrade()
                                            && let Some(controller) = browser.borrow().as_ref()
                                                .and_then(|result| result.as_ref().ok()).cloned()
                                        {
                                            let mut visible = Default::default();
                                            if controller.IsVisible(&mut visible).is_ok() && visible.as_bool() {
                                                let _ = controller.MoveFocus(COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC);
                                            }
                                        }
                                        Ok(())
                                    }));
                                    let mut token = 0;
                                    view.add_NavigationCompleted(&loaded, &mut token)?;
                                }
                                if terminal {
                                    let allowed = terminal_url.clone();
                                    let navigation = webview2_com::NavigationStartingEventHandler::create(Box::new(move |_,args| {
                                        if let Some(args) = args {
                                            let mut address=windows::core::PWSTR::null();
                                            args.Uri(&mut address)?;
                                            if webview2_com::CoTaskMemPWSTR::from(address).to_string()!=allowed { args.SetCancel(true)?; }
                                        }
                                        Ok(())
                                    }));
                                    let mut token=0;
                                    view.add_NavigationStarting(&navigation,&mut token)?;
                                }
                                let shortcuts = webview2_com::AcceleratorKeyPressedEventHandler::create(
                                    Box::new(move |_, args| {
                                        if let Some(args) = args {
                                            let mut kind = COREWEBVIEW2_KEY_EVENT_KIND::default();
                                            let mut key = 0;
                                            args.KeyEventKind(&mut kind)?;
                                            args.VirtualKey(&mut key)?;
                                            use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, VK_CONTROL};
                                            if key as u16 == windows_sys::Win32::UI::Input::KeyboardAndMouse::VK_F11 {
                                                // Handle keydown and keyup in WebView2, toggle only once on release.
                                                args.SetHandled(true)?;
                                                if kind == COREWEBVIEW2_KEY_EVENT_KIND_KEY_UP {
                                                    windows_sys::Win32::UI::WindowsAndMessaging::PostMessageW(
                                                        parent.0, crate::WEBVIEW_SHORTCUT, crate::FULLSCREEN_SHORTCUT, 0,
                                                    );
                                                }
                                                return Ok(());
                                            }
                                            if !terminal && kind == COREWEBVIEW2_KEY_EVENT_KIND_KEY_DOWN
                                                && GetKeyState(VK_CONTROL as i32) < 0
                                            {
                                                let page = match key as u16 {
                                                    crate::DOWNLOAD_SHORTCUT => 1,
                                                    crate::LOG_SHORTCUT => 2,
                                                    _ => return Ok(()),
                                                };
                                                args.SetHandled(true)?;
                                                windows_sys::Win32::UI::WindowsAndMessaging::PostMessageW(
                                                    parent.0, crate::WEBVIEW_SHORTCUT, page, 0,
                                                );
                                            }
                                        }
                                        Ok(())
                                    }),
                                );
                                let mut token = 0;
                                controller.add_AcceleratorKeyPressed(&shortcuts, &mut token)?;
                                let permission_target = terminal_url.clone();
                                let browser_weak = Rc::downgrade(&output);
                                let permissions = webview2_com::PermissionRequestedEventHandler::create(Box::new(move |_, args| {
                                    let Some(args) = args else { return Ok(()); };
                                    let mut uri = windows::core::PWSTR::null();
                                    args.Uri(&mut uri)?;
                                    let uri = webview2_com::CoTaskMemPWSTR::from(uri).to_string();
                                    // Don't persist newly granted capabilities in the browser profile.
                                    args.SetState(COREWEBVIEW2_PERMISSION_STATE_DENY)?;
                                    let Ok(modern) = args.cast::<ICoreWebView2PermissionRequestedEventArgs3>() else { return Ok(()); };
                                    modern.SetSavesInProfile(false)?;
                                    let Some(origin) = permission_origin(&uri, &permission_target).filter(|_| !terminal) else { return Ok(()); };
                                    let mut kind = COREWEBVIEW2_PERMISSION_KIND::default();
                                    args.PermissionKind(&mut kind)?;
                                    if permission_name(kind)=="additional browser permission" { return Ok(()); }
                                    if PERMISSIONS.with(|q| q.borrow().len() >= 8) { return Ok(()); }
                                    let deferral = args.GetDeferral()?;
                                    PERMISSIONS.with(|q| q.borrow_mut().push_back(PermissionRequest {
                                        args, deferral, browser: browser_weak.clone(), origin, kind,
                                    }));
                                    if windows_sys::Win32::UI::WindowsAndMessaging::PostMessageW(parent.0, crate::WEBVIEW_PERMISSION, 0, 0) == 0 {
                                        if let Some(p) = PERMISSIONS.with(|q| q.borrow_mut().pop_back()) { let _ = p.deferral.Complete(); }
                                    }
                                    Ok(())
                                }));
                                let mut token = 0;
                                view.add_PermissionRequested(&permissions, &mut token)?;
                                let popups = webview2_com::NewWindowRequestedEventHandler::create(
                                    Box::new(move |sender, args| {
                                        if let Some(args) = args {
                                            args.SetHandled(true)?;
                                            if terminal { return Ok(()); }
                                            let mut initiated = windows::core::BOOL::default();
                                            args.IsUserInitiated(&mut initiated)?;
                                            if initiated.as_bool() {
                                                let mut address = windows::core::PWSTR::null();
                                                args.Uri(&mut address)?;
                                                let address = webview2_com::CoTaskMemPWSTR::from(address).to_string();
                                                if let (Some(url), Some(view)) = (web_url(&address), sender) {
                                                    view.Navigate(PCWSTR(wide(url.as_str()).as_ptr()))?;
                                                }
                                            }
                                        }
                                        Ok(())
                                    }),
                                );
                                let mut token = 0;
                                view.add_NewWindowRequested(&popups, &mut token)?;
                                use windows::core::Interface;
                                if let Ok(modern) = view.cast::<ICoreWebView2_4>() {
                                    let handler =
                                        webview2_com::DownloadStartingEventHandler::create(
                                            Box::new(move |_, args| {
                                                if let Some(args) = args {
                                                    let mut value = windows::core::PWSTR::null();
                                                    args.ResultFilePath(&mut value)?;
                                                    let proposed =
                                                        webview2_com::CoTaskMemPWSTR::from(value)
                                                            .to_string();
                                                    let proposed = Path::new(&proposed)
                                                        .file_name()
                                                        .and_then(|n| n.to_str());
                                                    if let Some(name) = proposed
                                                        .and_then(peartolauncher::safe_relative)
                                                    {
                                                        let mut dest = downloads.join(&name);
                                                        if dest.exists() {
                                                            let tag = std::time::SystemTime::now()
                                                                .duration_since(
                                                                    std::time::UNIX_EPOCH,
                                                                )
                                                                .unwrap_or_default()
                                                                .as_millis();
                                                            dest = downloads.join(format!(
                                                                "{tag}-{}",
                                                                name.display()
                                                            ));
                                                        }
                                                        args.SetResultFilePath(PCWSTR(
                                                            wide(dest.as_os_str()).as_ptr(),
                                                        ))?;
                                                        args.SetHandled(true)?;
                                                    } else {
                                                        args.SetCancel(true)?;
                                                    }
                                                }
                                                Ok(())
                                            }),
                                        );
                                    let mut token = 0;
                                    modern.add_DownloadStarting(&handler, &mut token)?;
                                }
                                if let Some(html) = &html {
                                    view.NavigateToString(PCWSTR(html.as_ptr()))?;
                                } else if let Some(script) = &init_script {
                                    let navigate = view.clone();
                                    let address = target.clone();
                                    let completed = webview2_com::AddScriptToExecuteOnDocumentCreatedCompletedHandler::create(Box::new(move |status, _| {
                                        status?;
                                        navigate.Navigate(PCWSTR(address.as_ptr()))?;
                                        Ok(())
                                    }));
                                    view.AddScriptToExecuteOnDocumentCreated(PCWSTR(wide(script).as_ptr()), &completed)?;
                                } else { view.Navigate(PCWSTR(target.as_ptr()))?; }
                            }
                            Ok(controller)
                        })
                        .map_err(|error| format!("Could not open WebView2: {error}"));
                    if Rc::strong_count(&output) == 1 {
                        if let Ok(controller) = result {
                            unsafe {
                                let _ = controller.Close();
                            }
                        }
                    } else {
                        *output.borrow_mut() = Some(result);
                    }
                    Ok(())
                },
            ));
            if let Err(error) = unsafe { env.CreateCoreWebView2Controller(parent, &controller) } {
                *state.borrow_mut() = Some(Err(error.to_string()));
            }
            Ok(())
        },
    ));
    let data = wide(profile_dir.as_os_str());
    if let Err(error) = unsafe {
        CreateCoreWebView2EnvironmentWithOptions(
            PCWSTR::null(),
            PCWSTR(data.as_ptr()),
            None,
            &handler,
        )
    } {
        *browser.borrow_mut() = Some(Err(format!("WebView2 unavailable: {error}")));
    }
    browser
}

pub fn browser_layout(browser: &Browser, rect: RECT, visible: bool, focus_on_show: bool) {
    if let Some(Ok(controller)) = &*browser.borrow() {
        unsafe {
            let mut current = windows::Win32::Foundation::RECT::default();
            if controller.Bounds(&mut current).is_err()
                || (current.left, current.top, current.right, current.bottom)
                    != (rect.left, rect.top, rect.right, rect.bottom) {
                let _ = controller.SetBounds(windows::Win32::Foundation::RECT {
                    left: rect.left, top: rect.top, right: rect.right, bottom: rect.bottom,
                });
            }
            let mut current_visible = Default::default();
            if controller.IsVisible(&mut current_visible).is_err() || current_visible.as_bool() != visible {
                if controller.SetIsVisible(visible).is_ok() && visible && focus_on_show {
                    let _ = controller.MoveFocus(COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC);
                }
            }
        }
    }
}

pub fn focus_visible_browser(browser: &Browser) {
    let controller = browser.borrow().as_ref().and_then(|result| result.as_ref().ok()).cloned();
    if let Some(controller) = controller {
        let mut visible = Default::default();
        unsafe {
            if controller.IsVisible(&mut visible).is_ok() && visible.as_bool() {
                let _ = controller.MoveFocus(COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC);
            }
        }
    }
}

// The launcher remains native Rust. This narrowly scoped call invokes the
// existing ComfyUI web editor's own file-open API, not a launcher web frontend.
pub fn open_comfy_workflow(browser: &Browser, endpoint: &str, path: &Path)
    -> Result<Option<Receiver<Result<bool,String>>>,String> {
    let Some(expected) = web_url(endpoint) else { return Err("Invalid ComfyUI endpoint".into()); };
    if !matches!(expected.host_str(), Some("127.0.0.1" | "localhost" | "[::1]")) {
        return Err("Workflows can only be opened in a local ComfyUI instance".into());
    }
    let state = browser.borrow();
    let Some(Ok(controller)) = state.as_ref() else { return Ok(None); };
    let view = unsafe { controller.CoreWebView2() }.map_err(|e|e.to_string())?;
    let mut source = windows::core::PWSTR::null();
    unsafe { view.Source(&mut source) }.map_err(|e|e.to_string())?;
    let source = webview2_com::CoTaskMemPWSTR::from(source).to_string();
    if !web_url(&source).is_some_and(|url|url.origin()==expected.origin()) { return Ok(None); }
    crate::workflow::requirements(path)?;
    let content = fs::read_to_string(path).map_err(|e|e.to_string())?;
    let filename = path.file_name().and_then(|s|s.to_str()).ok_or("Invalid workflow name")?;
    let payload = serde_json::json!({"filename":filename,"content":content,"origin":expected.origin().ascii_serialization()});
    let script = format!(r#"(() => {{
        const payload = {};
        if (location.origin !== payload.origin) return false;
        const editor = window.app ?? window.comfyAPI?.app?.app;
        const manager = editor?.extensionManager;
        const flows = manager?.workflow;
        const restored = flows?.tabsRestored ?? (Boolean(flows?.activeWorkflow) && !manager?.spinner);
        if (!restored || !editor?.canvas || typeof editor.handleFile !== 'function') return false;
        Promise.resolve(editor.handleFile(new File([payload.content], payload.filename, {{type:'application/json'}})))
            .catch(error => window.alert('Could not open the workflow: '+error.message));
        return true;
    }})()"#,payload);
    let (tx,rx) = mpsc::channel();
    let handler = webview2_com::ExecuteScriptCompletedHandler::create(Box::new(move |status, value| {
        let result = status.map(|_| value.trim() == "true").map_err(|error|error.to_string());
        let _ = tx.send(result);
        Ok(())
    }));
    let encoded = wide(script);
    unsafe { view.ExecuteScript(PCWSTR(encoded.as_ptr()), &handler) }.map_err(|e|e.to_string())?;
    Ok(Some(rx))
}

pub fn close_browser(browser: &Browser) {
    if let Some(Ok(controller)) = browser.borrow_mut().take() {
        unsafe {
            let _ = controller.Close();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::{
        System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize},
        UI::WindowsAndMessaging::*,
    };

    #[test]
    fn upstream_loopback_patch_is_exact_and_idempotent() {
        for (old, new) in [
            ("server.listen(publicPort);", "server.listen(publicPort, '127.0.0.1');"),
            ("this.server.listen(this.port, () => {", "this.server.listen(this.port, '127.0.0.1', () => {")
        ] {
            let original = format!("prefix\n{old}\nsuffix");
            let patched = loopback_source(&original, old, new).unwrap().unwrap();
            assert_eq!(patched, format!("prefix\n{new}\nsuffix"));
            assert!(loopback_source(&patched, old, new).unwrap().is_none());
            assert!(loopback_source("changed upstream", old, new).is_err());
            assert!(loopback_source(&format!("{old}\n{old}"), old, new).is_err());
        }
    }

    #[test]
    fn portable_agent_environment_points_to_skill_state() {
        let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let root = std::env::temp_dir().join(format!("agent-env-{}-{stamp}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        for (id, variable) in [("deepseek-harness", "DSH_HOME"), ("atomic-agent", "ATOMIC_AGENT_STATE_DIR")] {
            let env = app_environment(&root, id).unwrap();
            let actual = env.iter().find(|(key, _)| *key == variable).unwrap();
            assert_eq!(PathBuf::from(actual.1.clone()), crate::skills::state_dir(&root, id));
        }
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn wiki_uses_existing_windows_known_folder_layout() {
        let stamp=std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let root=std::env::temp_dir().join(format!("wiki-env-{}-{stamp}",std::process::id()));
        std::fs::create_dir(&root).unwrap();
        let env=app_environment(&root,"llm-wiki").unwrap();
        let state=crate::skills::state_dir(&root,"llm-wiki");
        for (key,path) in [("APPDATA",state.join("AppData/Roaming")),("LOCALAPPDATA",state.join("AppData/Local"))] {
            assert!(path.is_dir());
            assert_eq!(PathBuf::from(env.iter().find(|(k,_)|*k==key).unwrap().1.clone()),path);
        }
        let _=std::fs::remove_dir_all(root);
    }
    #[test]
    fn occupied_loopback_port_is_detected() {
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let endpoint = format!("http://{}", listener.local_addr().unwrap());
        assert!(port_occupied(&endpoint));
    }

    #[test]
    #[ignore = "requires the WebView2 Runtime and a desktop that can run its browser processes"]
    fn webview_tabs_can_coexist_and_keep_their_controllers() {
        unsafe {
            assert!(CoInitializeEx(std::ptr::null(), COINIT_APARTMENTTHREADED as u32) >= 0);
            let parent = CreateWindowExW(
                0,
                wide("STATIC").as_ptr(),
                wide("Launcher test").as_ptr(),
                WS_OVERLAPPEDWINDOW,
                50,
                50,
                640,
                480,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null(),
            );
            assert!(!parent.is_null());
            let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("target/webview-test");
            std::fs::create_dir_all(&root).unwrap();
            let first = create_browser(parent, &root.join("one"), &root, "about:blank");
            let second = create_browser(parent, &root.join("two"), &root, "about:blank");
            let until = std::time::Instant::now() + Duration::from_secs(12);
            while first.borrow().is_none() || second.borrow().is_none() {
                assert!(
                    std::time::Instant::now() < until,
                    "WebView2 startup timed out"
                );
                let mut msg = MSG::default();
                while PeekMessageW(&mut msg, std::ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
                    TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            let rect = crate::draw::rect(0, 59, 620, 360);
            browser_layout(&first, rect, true, false);
            browser_layout(&second, rect, false, false);
            browser_layout(&first, rect, false, false);
            browser_layout(&second, rect, true, false);
            for browser in [first, second] {
                {
                    let ready = browser.borrow();
                    let controller = ready
                        .as_ref()
                        .unwrap()
                        .as_ref()
                        .expect("WebView2 controller");
                    assert!(controller.CoreWebView2().is_ok());
                }
                close_browser(&browser);
            }
            DestroyWindow(parent);
            CoUninitialize();
        }
    }
}

#[cfg(test)]
mod permission_tests {
    use super::*;
    #[test]
    fn permissions_are_bound_to_exact_origin() {
        let app="http://127.0.0.1:5173/";
        assert_eq!(permission_origin("http://127.0.0.1:5173/project",app).as_deref(),Some("http://127.0.0.1:5173"));
        for other in ["https://127.0.0.1:5173/","http://127.0.0.1:5678/","http://localhost:5173/","https://example.com/","file:///C:/test","javascript:alert(1)"] {
            assert!(permission_origin(other,app).is_none(),"{other}");
        }
    }
}
