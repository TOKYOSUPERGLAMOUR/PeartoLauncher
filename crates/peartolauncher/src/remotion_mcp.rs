use peartolauncher::Config;
use serde_json::{Value, json};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, BufRead, Read, Write},
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{atomic::{AtomicBool, Ordering}, mpsc},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;

const ID: &str = "remotion";
const CLI: &str = "node_modules/@remotion/cli/remotion-cli.js";
const LOG: &str = "remotion-mcp.log";

struct Project {
    cwd: PathBuf,
    node: PathBuf,
    cli: PathBuf,
    entry: PathBuf,
}

fn project(root: &Path, config: &Config) -> Result<Project, String> {
    let profile = config.profiles.get(ID).filter(|p| p.managed)
        .ok_or("Installa Remotion dal Catalogo")?;
    let canonical_root = root.canonicalize().map_err(|e| e.to_string())?;
    let versions = root.join("Apps/remotion/Versions").canonicalize().map_err(|e| e.to_string())?;
    let cwd = crate::workspace::resolve(root, &profile.cwd);
    let canonical_cwd = cwd.canonicalize().map_err(|e| e.to_string())?;
    if !versions.starts_with(&canonical_root) || canonical_cwd == versions || !canonical_cwd.starts_with(&versions) {
        return Err("Progetto Remotion gestito non valido".into());
    }
    let file = |relative: &str| -> Result<PathBuf, String> {
        let path = cwd.join(relative);
        let canonical = path.canonicalize().map_err(|e| e.to_string())?;
        if canonical.starts_with(&canonical_cwd) && path.is_file() { Ok(path) }
        else { Err("File Remotion fuori dal progetto gestito".into()) }
    };
    let cli = file(CLI)?;
    let entry = file("video.jsx")?;
    let node = crate::node_runtime::executable(root, crate::node_runtime::NODE24);
    if !node.is_file() || !crate::node_runtime::is_managed_path(root, &node) {
        return Err("Node.js condiviso per Remotion non disponibile".into());
    }
    Ok(Project { cwd, node, cli, entry })
}

pub fn status(root: &Path, config: &Config) -> Result<(), String> {
    project(root, config).map(|_| ())
}

pub fn payload(root: &Path, config: &Config) -> Result<Value, String> {
    status(root, config)?;
    let executable = std::env::current_exe().map_err(|e| e.to_string())?;
    Ok(json!({"command":executable, "args":["--remotion-mcp", root.to_string_lossy().as_ref()]}))
}

fn tools() -> Value {
    json!({"tools":[
        {"name":"remotion_project","description":"Return the local Remotion entry point and output folder.",
            "inputSchema":{"type":"object","properties":{},"additionalProperties":false}},
        {"name":"remotion_list_compositions","description":"List composition IDs in the managed Remotion project.",
            "inputSchema":{"type":"object","properties":{},"additionalProperties":false}},
        {"name":"remotion_render","description":"Render a composition from the managed Remotion project as a local MP4.",
            "inputSchema":{"type":"object","properties":{"composition":{"type":"string"},"props":{"type":"object"}},
                "required":["composition"],"additionalProperties":false}}
    ]})
}

fn valid_id(value: &str) -> bool {
    !value.is_empty() && value.len() <= 100 && !value.starts_with('-')
        && value.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
}

fn call(root: &Path, params: &Value) -> Result<Value, String> {
    let config = crate::storage::read_config(&root.join("Config/settings.json")).map_err(|e| e.to_string())?;
    if !config.link_remotion { return Err("MCP Remotion spento nel Catalogo".into()); }
    let project = project(root, &config)?;
    let name = params["name"].as_str().unwrap_or_default();
    let args = &params["arguments"];
    let output = crate::storage::app_output_dir(root, ID);
    let render = match name {
        "remotion_project" => return Ok(json!({"project":project.cwd,"entry":project.entry,"output":output})),
        "remotion_list_compositions" => None,
        "remotion_render" => {
            let composition = args["composition"].as_str().filter(|id| valid_id(id))
                .ok_or("ID composizione non valido")?;
            let props = args.get("props").map(|value| {
                if !value.is_object() { return Err("props deve essere un oggetto JSON"); }
                let serialized = value.to_string();
                if serialized.len() > 48 * 1024 { return Err("props supera 48 KiB"); }
                Ok(serialized)
            }).transpose()?;
            Some((composition, props))
        }
        _ => return Err("Strumento Remotion sconosciuto".into()),
    };
    execute(root, &project, &output, render).map_err(|e| e.to_string())
}

fn execute(root: &Path, project: &Project, output: &Path, render: Option<(&str, Option<String>)>) -> io::Result<Value> {
    crate::workspace::restrict_remotion(root, &project.cwd)?;
    let parent = root.join("Temp/remotion-mcp");
    crate::storage::managed_dir(root, &parent)?;
    let stamp = SystemTime::now().duration_since(UNIX_EPOCH).map_err(io::Error::other)?.as_nanos();
    let work = parent.join(format!("{}-{stamp:x}", std::process::id()));
    fs::create_dir(&work)?;
    let result = (|| {
        let stdout = work.join("stdout.txt");
        let log = OpenOptions::new().create(true).append(true).open(root.join("Logs").join(LOG))?;
        let mut command = Command::new(&project.node);
        command.current_dir(&project.cwd)
            .env_clear().env("CI", "1").env("NO_COLOR", "1")
            .env("SystemRoot", std::env::var_os("SystemRoot").ok_or_else(|| io::Error::other("SystemRoot assente"))?)
            .env("PATH", crate::workspace::private_path(project.node.parent().map(Path::to_owned))?)
            .envs(crate::workspace::app_environment(root, ID)?)
            .stdin(Stdio::null()).stdout(File::create(&stdout)?).stderr(log)
            .creation_flags(CREATE_NO_WINDOW)
            .arg(&project.cli);
        let temporary_video = work.join("render.mp4");
        if let Some((id, props)) = &render {
            command.arg("render").arg("video.jsx").arg(id).arg(&temporary_video)
                .args(["--codec=h264", "--log=error"]);
            if let Some(props) = props {
                let path = work.join("props.json");
                fs::write(&path, props)?;
                let mut flag = std::ffi::OsString::from("--props=");
                flag.push(path);
                command.arg(flag);
            }
        } else {
            command.args(["compositions", "video.jsx", "--quiet"]);
        }
        let cancel = AtomicBool::new(false);
        let (finished, wait) = mpsc::channel::<()>();
        let result = std::thread::scope(|scope| {
            let deadline = &cancel;
            scope.spawn(move || {
                if matches!(wait.recv_timeout(Duration::from_secs(70)), Err(mpsc::RecvTimeoutError::Timeout)) {
                    deadline.store(true, Ordering::Relaxed);
                }
            });
            let result = crate::workspace::run_setup(&mut command, &cancel);
            let _ = finished.send(());
            result
        });
        if result.is_err() {
            if let Ok(mut log) = OpenOptions::new().append(true).open(root.join("Logs").join(LOG))
                && let Ok(file) = File::open(&stdout) { let _ = io::copy(&mut file.take(8192), &mut log); }
            let message = if cancel.load(Ordering::Relaxed) { "Tempo massimo Remotion superato." }
                else { "Comando Remotion non riuscito." };
            return Err(io::Error::other(format!("{message} Consulta {LOG}.")));
        }
        if let Some((id, _)) = render {
            crate::storage::managed_dir(root, output)?;
            if !temporary_video.metadata().is_ok_and(|m| m.len() > 0) {
                return Err(io::Error::other("Remotion non ha prodotto il video"));
            }
            let video = output.join(format!("{id}-{stamp:x}.mp4"));
            fs::rename(temporary_video, &video)?;
            return Ok(json!({"video":video}));
        }
        let mut contents = String::new();
        File::open(stdout)?.take(16 * 1024).read_to_string(&mut contents)?;
        let compositions: Vec<_> = contents.lines().rev().find_map(|line| {
            let ids: Vec<_> = line.split_whitespace().collect();
            (!ids.is_empty() && ids.iter().all(|id| valid_id(id))).then_some(ids)
        }).unwrap_or_default();
        Ok(json!({"compositions":compositions}))
    })();
    let _ = fs::remove_dir_all(work);
    result
}

pub fn run(root: &Path) -> io::Result<()> {
    let mut input = io::stdin().lock();
    let mut output = io::stdout().lock();
    loop {
        let mut line = String::new();
        if (&mut input).take(128 * 1024).read_line(&mut line)? == 0 { return Ok(()); }
        if !line.ends_with('\n') { return Err(io::Error::other("Richiesta MCP non valida o troppo grande")); }
        let Ok(message) = serde_json::from_str::<Value>(&line) else { continue; };
        let Some(id) = message.get("id") else { continue; };
        let result = match message["method"].as_str() {
            Some("initialize") => json!({"result":{"protocolVersion":"2024-11-05","capabilities":{"tools":{}},
                "serverInfo":{"name":"PeartoLauncher Remotion","version":"1.0.0"}}}),
            Some("ping") => json!({"result":{}}),
            Some("tools/list") => json!({"result":tools()}),
            Some("tools/call") => match call(root, &message["params"]) {
                Ok(value) => json!({"result":{"content":[{"type":"text","text":value.to_string()}]}}),
                Err(error) => json!({"result":{"isError":true,"content":[{"type":"text","text":error}]}}),
            },
            _ => json!({"error":{"code":-32601,"message":"Method not found"}}),
        };
        let mut reply = json!({"jsonrpc":"2.0","id":id});
        reply.as_object_mut().unwrap().extend(result.as_object().unwrap().clone());
        writeln!(output, "{reply}")?;
        output.flush()?;
    }
}
