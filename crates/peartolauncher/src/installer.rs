use crate::storage::{self, Download, Event, Result};
use crate::workspace;
use peartolauncher::{Entry, Profile, Resource};
use std::{
    fs::{self, OpenOptions},
    io::Write,
    os::windows::{fs::MetadataExt, process::CommandExt},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::{SystemTime, UNIX_EPOCH},
};
use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;

#[path = "recipes.rs"]
mod recipes;

pub(crate) const BOLT_ARGS: &str = r#"node_modules\vite\bin\vite.js preview --host 127.0.0.1 --port 5173 --strictPort"#;
pub(crate) const BOLT_LIVE_MCP_MARKER: &str = "build/client/nexus-suite-live-mcp-v1";
pub(crate) const BOLT_AGENT_FIX_MARKER: &str = "build/client/nexus-suite-agent-model-v1";

fn patch_bolt_agent_model(path: &Path) -> Result<()> {
    let source = fs::read_to_string(path)?.replace("\r\n", "\n");
    let wrapper = "  return {\n    ...normalized,\n    doStream:";
    if source.matches(wrapper).count() != 2 {
        return Err("Wrapper del modello Agent Bolt inatteso".into());
    }
    // AI SDK exposes these fields as prototype getters. Object spread drops
    // them, and streamText needs the provider before it can issue a request.
    let explicit_model = "  return {\n    specificationVersion: normalized.specificationVersion,\n    provider: normalized.provider,\n    modelId: normalized.modelId,\n    get supportedUrls() { return normalized.supportedUrls; },\n    doGenerate: normalized.doGenerate.bind(normalized),\n    doStream:";
    fs::write(path, source.replace(wrapper, explicit_model))?;
    Ok(())
}

fn bolt_build_directory(path: &Path) -> std::io::Result<PathBuf> {
    // Vite and React Router must agree on the spelling of manifest paths.
    // Resolve Windows short names before starting the two-stage build.
    let path = fs::canonicalize(path)?;
    if let Some(absolute) = path.to_str().and_then(|path| path.strip_prefix(r"\\?\")) {
        if let Some(network) = absolute.strip_prefix(r"UNC\") {
            return Ok(PathBuf::from(format!(r"\\{network}")));
        }
        if absolute.as_bytes().get(1) == Some(&b':') {
            return Ok(PathBuf::from(absolute));
        }
    }
    Ok(path)
}

fn patch_bolt_mcp_availability(path: &Path) -> Result<()> {
    let source = fs::read_to_string(path)?.replace("\r\n", "\n");
    let start = source.find("  async checkServersAvailabilities() {\n")
        .ok_or("Controllo aggiornamento MCP Bolt non riconosciuto")?;
    let end = start + source[start..].find("  private async _closeClients()")
        .ok_or("Fine controllo MCP Bolt non riconosciuta")?;
    let section = &source[start..end];
    let connect = "          client = await this._createMCPClient(serverName, this._config?.mcpServers[serverName]);";
    if section.matches(connect).count() != 1
        || section.matches("          this._registerTools(serverName, tools);").count() != 1
        || section.matches("catch (error) {").count() != 2
        || section.matches("Object.entries(this._mcpToolsPerServer)").count() != 1
    {
        return Err("Versione del servizio MCP Bolt inattesa".into());
    }
    // Availability requests can finish after updateConfig closes and replaces
    // the client map. A completed check must write to its own generation only.
    let section = section
        .replacen("    const checkPromises", "    const checkedServers = this._mcpToolsPerServer;\n    const obsolete = () => checkedServers !== this._mcpToolsPerServer;\n    const checkPromises", 1)
        .replace("Object.entries(this._mcpToolsPerServer)", "Object.entries(checkedServers)")
        .replace(connect, &format!("{connect}\n          if (obsolete()) {{ await client.close(); return; }}"))
        .replace("          this._registerTools(serverName, tools);", "          if (obsolete()) return;\n          this._registerTools(serverName, tools);")
        .replace("catch (error) {\n", "catch (error) {\n        if (obsolete()) return;\n");
    fs::write(path, format!("{}{section}{}", &source[..start], &source[end..]))?;
    Ok(())
}

const NODE_VERSION: &str = "24.22.3";
const PINOKIO_NODE_VERSION: &str = "22.23.5";

// Pinokiod 8.3.7 uses node-pty 0.12.0-beta.5, which has a Windows
// x64 prebuild for Node ABI 127 (Node 22), not ABI 137 (Node 24).
fn node_release(id: &str) -> (&'static str, &'static str) {
    if id == "pinokio" {
        (PINOKIO_NODE_VERSION, "4a191082e9706866830379d577d2cc8a50c776fcd9436a8d061b063ed0d9a0e3")
    } else {
        (NODE_VERSION, "e612af99f626ab415ea225af6bce5c971feb448cb5cae250bb1c3fa50c5f7d9f")
    }
}
const CUDA_RUNTIME: &str = "cudart-llama-bin-win-cuda-12.4-x64.zip";
const BLENDER_MCP_REVISION: &str = "2cea8d566dde07fbac28a61d698909d69724e853";

pub(crate) fn blender_mcp_source() -> Resource {
    Resource {
        name: "blender-mcp-lab-v1.0.3.zip".into(),
        url: format!("https://projects.blender.org/api/v1/repos/lab/blender_mcp/archive/{BLENDER_MCP_REVISION}.zip"),
        sha256: "e08a16ba01a02b80469ef9ca2dc04cee8711d0b4a32ad27c66891935cc5abebe".into(),
        bytes: 5_831_763,
    }
}

fn browser_use_wheel() -> Resource {
    Resource {
        name: "browser_use-1.0.8-py3-none-any.whl".into(),
        url: "https://files.pythonhosted.org/packages/64/92/679a90e5fec12250cfa70e6e14fc0f5410d59b67e4819cd39cc3a8c1f062/browser_use-1.0.8-py3-none-any.whl".into(),
        sha256: "87d70b39cd57f8115743d3fc81cf36e190848e753ef40de88ceb16256569dadb".into(),
        bytes: 0,
    }
}

fn uv_archive() -> Resource {
    const ASSET: &str = "uv-x86_64-pc-windows-msvc.zip";
    Resource {
        name: ASSET.into(),
        url: format!("https://github.com/astral-sh/uv/releases/download/0.10.4/{ASSET}"),
        sha256: "0f0e22d7507633bfb38d9b42fb6a0341f1f74b8e80b070a31231c354812432a3".into(),
        bytes: 0,
    }
}

pub fn legacy_completed_downloads(root: &Path, blender: Option<&peartolauncher::ExternalMcp>) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    let blender_installed = blender.is_some_and(|spec| {
        Path::new(&spec.command).starts_with(root.join("Apps/blender-mcp/Versions"))
            && crate::external_mcp::validate("blender", spec).is_ok()
    });
    for (id, installed) in [("blender-mcp", blender_installed), ("browser-use", browser_cli(root).is_some())] {
        if !installed { continue; }
        let resource = if id == "blender-mcp" { blender_mcp_source() } else { browser_use_wheel() };
        for resource in [resource, uv_archive()] {
            let path = root.join("Downloads").join(id).join(resource.name);
            if path.is_file() && storage::hash_file(&path).is_ok_and(|hash| hash.eq_ignore_ascii_case(&resource.sha256)) {
                paths.push(path);
            }
        }
    }
    paths
}

pub fn supported(id: &str) -> bool {
    revision(id).is_some()
}

pub fn revision(id: &str) -> Option<&'static str> {
    Some(match id {
        "atomic-agent" => "0.8.0",
        "llm-wiki" => "0.6.13-node24.22.3",
        "browser-use" => "1.0.8-python3.12.12",
        "llama-cpp-cuda-dflash2" => "b12675-cu124",
        "n8n" => "2.48.7-node24.22.3",
        "deepseek-harness" => "0.2.2-rc.1-node24.22.3",
        "qwen3-tts" => "0.1.1-python3.12.12",
        "minicpm-ocr" => "1.0-b12675-cu124",
        "transcribr" => "e8e4513-python3.12.12",
        "bolt-diy" => "1.0.3-node24.22.3-nexus5",
        "comfyui-portable" => "0.42.1-nvidia",
        _ => return recipes::revision(id),
    })
}

pub fn start(root: PathBuf, entry: Entry, cancel: Arc<AtomicBool>, ocr: (crate::ocr::Variant, bool)) -> mpsc::Receiver<Event> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let result = install(&root, &entry, &cancel, &tx, ocr)
            .map(Some)
            .map_err(|error| error.to_string());
        let _ = tx.send(Event::Done(result));
    });
    rx
}

pub(crate) fn append_install_log(root: &Path, id: &str, message: &str) -> std::io::Result<()> {
    let mut file = OpenOptions::new().create(true).append(true)
        .open(root.join("Logs").join(format!("{id}-install.log")))?;
    writeln!(file, "{message}")
}

fn install_phase(root: &Path, id: &str, tx: &mpsc::Sender<Event>, phase: &'static str) {
    let _ = append_install_log(root, id, &format!("[Launcher] {phase}"));
    let _ = tx.send(Event::Phase(phase));
}

fn install(
    root: &Path,
    entry: &Entry,
    cancel: &Arc<AtomicBool>,
    tx: &mpsc::Sender<Event>,
    ocr: (crate::ocr::Variant, bool),
) -> Result<Profile> {
    storage::managed_dir(root, &root.join("Logs"))?;
    let log = root.join("Logs").join(format!("{}-install.log", entry.id));
    // One log per attempt; archive the previous attempt before starting a new one.
    if log.is_file() {
        let stamp = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
        fs::rename(&log, root.join("Logs").join(format!("{}-install-{stamp}.log", entry.id)))?;
    }
    append_install_log(root, &entry.id, &format!("[Launcher] Installazione: {}", entry.name))?;
    let result = install_inner(root, entry, cancel, tx, ocr).and_then(|profile| {
        install_bundled_mcp(root, entry, cancel, tx)?;
        Ok(profile)
    });
    let summary = match &result {
        Ok(_) => "[Launcher] Preparazione completata; profilo pronto per la registrazione".to_owned(),
        Err(error) => format!("[Launcher] ERRORE: {error}"),
    };
    let _ = append_install_log(root, &entry.id, &summary);
    result
}

fn install_bundled_mcp(root: &Path, entry: &Entry, cancel: &Arc<AtomicBool>, tx: &mpsc::Sender<Event>) -> Result<()> {
    if matches!(entry.id.as_str(), crate::catalog_view::COMFY_RUNTIME | "comfyui-portable")
        && !crate::additional_mcp::comfy_installed(root)
    {
        install_phase(root, &entry.id, tx, "Installazione del connettore MCP di ComfyUI");
        let downloads = install_comfy_mcp(root, cancel)
            .map_err(|error| std::io::Error::other(format!("ComfyUI MCP: {error}. Consulta comfy-mcp-install.log.")))?;
        for path in downloads { let _ = tx.send(Event::InstallerDownload(path)); }
    }
    Ok(())
}

fn install_inner(
    root: &Path,
    entry: &Entry,
    cancel: &Arc<AtomicBool>,
    tx: &mpsc::Sender<Event>,
    ocr: (crate::ocr::Variant, bool),
) -> Result<Profile> {
    if cancel.load(Ordering::Relaxed) {
        return Err("Operazione annullata".into());
    }
    let versions = root.join("Apps").join(&entry.id).join("Versions");
    storage::managed_dir(root, &versions)?;
    let revision = revision(&entry.id).ok_or("Installazione automatica non disponibile")?;
    let dest = versions.join(revision);
    if dest.is_dir() {
        storage::managed_dir(root, &dest)?;
        let mut profile = installed_profile(&dest)?;
        if entry.id == crate::catalog_view::COMFY_RUNTIME {
            migrate_comfy_runtime(root, &mut profile)?;
        }
        if let Some(version) = crate::node_runtime::version_for(&entry.id) {
            let current = root.join(&profile.program);
            if current.file_name().is_some_and(|name| name.eq_ignore_ascii_case("node.exe"))
                && !crate::node_runtime::executable(root, version).is_file() {
                let source = current.parent().ok_or("Cartella Node mancante")?;
                crate::node_runtime::ensure_from(root, version, source)?;
            }
            if current.file_name().is_some_and(|name| name.eq_ignore_ascii_case("node.exe")) {
                profile.program = crate::node_runtime::executable(root, version)
                    .strip_prefix(root)?.to_string_lossy().into_owned();
                fs::write(dest.join("launcher-profile.json"), serde_json::to_vec_pretty(&profile)?)?;
            }
        }
        validate_install(root, &dest, &profile)?;
        install_phase(root, &entry.id, tx, "Riutilizzo della versione già installata");
        if entry.id == "minicpm-ocr" { install_ocr_pack(root, entry, cancel, tx, ocr)?; }
        if audio_model_id(&entry.id).is_some() { install_audio_model(root, entry, cancel, tx)?; }
        return Ok(profile);
    }
    let stamp = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
    // All recipe subprocesses start from a compact staging directory on the
    // same volume as the version that will be published.
    static NEXT_STAGE: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let sequence = NEXT_STAGE.fetch_add(1, Ordering::Relaxed);
    let stage = root.join(format!(".i-{:x}-{stamp:x}-{sequence:x}", std::process::id()));
    fs::create_dir(&stage)?;
    let result = (|| {
        let mut profile = Profile {
            name: entry.name.clone(),
            managed: true,
            ..Default::default()
        };
        let (executable, cwd) = if recipes::revision(&entry.id).is_some() {
            recipes::install(root, &stage, entry, &mut profile, cancel, tx)?
        } else if matches!(entry.id.as_str(), "n8n" | "deepseek-harness") {
            let (package, version, bin) = if entry.id == "n8n" {
                ("n8n", "2.48.7", "n8n")
            } else {
                ("@deepseek-ai/dsh", "0.2.2-rc.1", "dsh")
            };
            let (node, script) =
                install_npm(root, &stage, entry, (package, version, bin), cancel, tx)?;
            let script = script.strip_prefix(&stage)?.display();
            if entry.id == "n8n" {
                profile.args = format!("\"{script}\" start");
                profile.endpoint = "http://127.0.0.1:5678".into();
                profile.health = "/healthz/readiness".into();
            } else {
                profile.args = format!("\"{script}\"");
                crate::dsh_web::configure(&mut profile).map_err(std::io::Error::other)?;
            }
            (node, stage.clone())
        } else if entry.id == "bolt-diy" {
            let asset = entry
                .files
                .iter()
                .find(|file| file.name == "bolt.diy-v1.0.3.zip")
                .ok_or("Archivio bolt.diy mancante")?;
            let archive = fetch(root, entry, asset, cancel, tx)?;
            storage::unpack_zip(&archive, &stage, cancel)?;
            let cwd = stage.join("bolt.diy-1.0.3");
            if !cwd.join("pnpm-lock.yaml").is_file() {
                return Err("Il codice di bolt.diy non contiene il lockfile pnpm".into());
            }
            let store_path = cwd.join("app/lib/stores/mcp.ts");
            let mut store = OpenOptions::new().append(true).open(store_path)?;
            writeln!(store, "\n{}", include_str!("bolt_mcp_store.ts"))?;
            drop(store);
            let chat_path = cwd.join("app/components/chat/Chat.client.tsx");
            let chat = fs::read_to_string(&chat_path)?.replace("\r\n", "\n");
            let listener = "      window.addEventListener(API_KEYS_UPDATED_EVENT, handleApiKeysUpdated);\n\n      return () => window.removeEventListener(API_KEYS_UPDATED_EVENT, handleApiKeysUpdated);";
            if chat.matches(listener).count() != 1 {
                return Err("Versione del componente chat Bolt inattesa".into());
            }
            let chat = chat.replacen(listener, include_str!("bolt_chat_models.ts").trim_end(), 1);
            fs::write(chat_path, format!("import {{ providersStore as nexusProvidersStore }} from '~/lib/stores/settings';\n{chat}"))?;
            patch_bolt_mcp_availability(&cwd.join("app/lib/services/mcpService.ts"))?;
            patch_bolt_agent_model(&cwd.join("app/lib/.server/llm/agent-stream.ts"))?;
            let (node, pnpm) =
                install_npm(root, &stage, entry, ("pnpm", "9.15.9", "pnpm"), cancel, tx)?;
            install_phase(root, &entry.id, tx, "Preparazione di bolt.diy");
            let log = OpenOptions::new()
                .append(true)
                .open(root.join("Logs/bolt-diy-install.log"))?;
            let build_cwd = bolt_build_directory(&cwd)?;
            let build = || -> Result<Command> {
                let mut cmd = Command::new(&node);
                cmd.current_dir(&build_cwd)
                    .arg(&pnpm)
                    .envs(workspace::app_environment(root, &entry.id)?)
                    .env(
                        "PATH",
                        workspace::private_path([node.parent().unwrap().to_owned()])?,
                    )
                    .env("HUSKY", "0")
                    .env_remove("NODE_PATH")
                    .env_remove("NODE_OPTIONS")
                    .stdin(Stdio::null())
                    .stdout(log.try_clone()?)
                    .stderr(log.try_clone()?)
                    .creation_flags(CREATE_NO_WINDOW);
                Ok(cmd)
            };
            workspace::run_setup(
                build()?
                    .args([
                        "install",
                        "--frozen-lockfile",
                        "--config.node-linker=hoisted",
                        "--store-dir",
                    ])
                    .arg(root.join("Cache/bolt-diy/pnpm")),
                cancel,
            )?;
            workspace::run_setup(build()?.args(["run", "build"]), cancel)?;
            fs::write(cwd.join(BOLT_LIVE_MCP_MARKER), b"v1\n")?;
            fs::write(cwd.join(BOLT_AGENT_FIX_MARKER), b"v1\n")?;
            if !cwd.join("node_modules/vite/bin/vite.js").is_file() {
                return Err("Vite assente dopo la preparazione di bolt.diy".into());
            }
            profile.args = BOLT_ARGS.into();
            profile.health = "/api/configured-providers".into();
            profile.endpoint = "http://127.0.0.1:5173".into();
            (node, cwd)
        } else if entry.id == "browser-use" {
            let wheel = fetch(root, entry, &browser_use_wheel(), cancel, tx)?;
            let python = install_python(root, &stage, entry, (&wheel, false), cancel, tx)?;
            // Use the installed distribution's real console entry point, not a guessed module.
            let script = "from importlib.metadata import entry_points; import sys; sys.exit(next(iter(entry_points(group='console_scripts', name='browser-use'))).load()())";
            let mut probe = Command::new(&python);
            probe.current_dir(&stage).envs(workspace::app_environment(root, &entry.id)?)
                .env("BROWSER_USE_AUTO_LOGIN", "false").env("PYTHONNOUSERSITE", "1")
                .args(["-c", script, "--version"]);
            setup_output(root, &entry.id, &mut probe)?;
            workspace::run_setup(&mut probe, cancel)?;
            let mut mcp = Command::new(&python);
            mcp.current_dir(&stage).envs(workspace::app_environment(root, &entry.id)?)
                .args(["-I", "-c", "import browser_use.mcp.cli_mcp"]);
            setup_output(root, &entry.id, &mut mcp)?;
            workspace::run_setup(&mut mcp, cancel)?;
            let relative = python.strip_prefix(&stage)?.to_str().ok_or("Percorso Python non valido")?;
            // Native shim resolves private Python relative to the installed version.
            fs::write(stage.join("browser-use-python.txt"), relative)?;
            fs::write(stage.join("browser-use.exe"), include_bytes!(concat!(env!("OUT_DIR"), "/browser-use.exe")))?;
            let mut shim = Command::new(stage.join("browser-use.exe"));
            shim.current_dir(&stage).envs(workspace::app_environment(root, &entry.id)?).arg("--version");
            setup_output(root, &entry.id, &mut shim)?;
            workspace::run_setup(&mut shim, cancel)?;
            profile.args = "--help".into();
            profile.terminal = true;
            (stage.join("browser-use.exe"), stage.clone())
        } else if entry.id == "qwen3-tts" {
            let wheel = fetch(
                root,
                entry,
                entry.files.first().ok_or("Wheel mancante")?,
                cancel,
                tx,
            )?;
            let python = install_python(root, &stage, entry, (&wheel, false), cancel, tx)?;
            let site = python
                .parent()
                .ok_or("Cartella Python mancante")?
                .join("Lib/site-packages");
            if !site.join("qwen_tts/cli/demo.py").is_file() {
                return Err("Comando Qwen3-TTS assente dopo l'installazione".into());
            }
            install_audio_model(root, entry, cancel, tx)?;
            profile.args = concat!(
                "-m qwen_tts.cli.demo ",
                r#""..\..\..\..\Models\qwen3-tts-customvoice-0-6b\model" "#,
                "--device cpu --dtype float32 --no-flash-attn --ip 127.0.0.1 --port 8000",
            )
            .into();
            profile.endpoint = "http://127.0.0.1:8000".into();
            (python, stage.clone())
        } else if entry.id == "transcribr" {
            let source = entry.files.first().ok_or("Archivio Transcribr mancante")?;
            let archive = fetch(root, entry, source, cancel, tx)?;
            install_phase(root, &entry.id, tx, "Estrazione di Transcribr");
            storage::unpack_zip(&archive, &stage, cancel)?;
            let cwd = stage.join(format!("Transcribr-Pinokio-{}", source.name));
            let script = cwd.join("app/app.py");
            let requirements = cwd.join("app/requirements.txt");
            if !script.is_file() || !requirements.is_file() {
                return Err("Distribuzione di Transcribr incompleta".into());
            }
            let python = install_python(root, &stage, entry, (&requirements, true), cancel, tx)?;
            install_audio_model(root, entry, cancel, tx)?;
            profile.args = r#"app\app.py --host 127.0.0.1 --port 7861"#.into();
            profile.endpoint = "http://127.0.0.1:7861".into();
            (python, cwd)
        } else if entry.id == "minicpm-ocr" {
            let engine = peartolauncher::catalog()
                .into_iter()
                .find(|e| e.id == "llama-cpp-cuda-dflash2")
                .ok_or("Manifest llama.cpp mancante")?;
            let archive = fetch(
                root,
                &engine,
                engine.files.first().ok_or("Pacchetto llama.cpp mancante")?,
                cancel,
                tx,
            )?;
            install_phase(root, &entry.id, tx, "Estrazione del runtime privato per OCR");
            storage::unpack_zip(&archive, &stage, cancel)?;
            let executable = crate::find_executable(&stage, |name| name == "llama-server.exe")
                .ok_or("llama-server.exe assente dal pacchetto")?;
            let cwd = executable
                .parent()
                .ok_or("Cartella OCR mancante")?
                .to_owned();
            install_cuda(root, &engine, &cwd, cancel, tx)?;
            install_ocr_pack(root, entry, cancel, tx, ocr)?;
            profile.args = crate::ocr::SERVER_ARGS.into();
            profile.endpoint = crate::ocr::ENDPOINT.into();
            profile.health = "/health".into();
            (executable, cwd)
        } else if entry.id == "comfyui-portable" {
            let archive = fetch(
                root,
                entry,
                entry.files.first().ok_or("Pacchetto mancante")?,
                cancel,
                tx,
            )?;
            install_phase(root, &entry.id, tx, "Estrazione di Python, PyTorch e ComfyUI");
            let log = OpenOptions::new().create(true).append(true).open(root.join("Logs/comfyui-portable-install.log"))?;
            let system = PathBuf::from(std::env::var_os("SystemRoot").ok_or("SystemRoot assente")?);
            let mut command = Command::new(system.join("System32/tar.exe"));
            command
                .args(["-xf"])
                .arg(archive)
                .arg("-C")
                .arg(&stage)
                .envs(workspace::app_environment(root, &entry.id)?)
                .stdin(Stdio::null())
                .stdout(log.try_clone()?)
                .stderr(log)
                .creation_flags(CREATE_NO_WINDOW);
            workspace::run_setup(&mut command, cancel)?;
            let cwd = stage.join("ComfyUI_windows_portable");
            let python = cwd.join("python_embeded/python.exe");
            if !python.is_file() || !cwd.join("ComfyUI/main.py").is_file() {
                return Err("Distribuzione portable di ComfyUI incompleta".into());
            }
            profile.args =
                r#"-s ComfyUI\main.py --windows-standalone-build --disable-auto-launch --listen 127.0.0.1 --port 8188"#
                    .into();
            profile.endpoint = "http://127.0.0.1:8188".into();
            profile.health = "/system_stats".into();
            (python, cwd)
        } else {
            let asset = entry.files.first().ok_or("Pacchetto mancante")?;
            let archive = fetch(root, entry, asset, cancel, tx)?;
            install_phase(root, &entry.id, tx, "Estrazione del pacchetto");
            storage::unpack_zip(&archive, &stage, cancel)?;
            let executable = crate::find_executable(&stage, |name| match entry.id.as_str() {
                "atomic-agent" => matches!(name, "atomic-agent.exe" | "atomic.exe"),
                "llama-cpp-cuda-dflash2" => name == "llama-server.exe",
                "llm-wiki" => name.starts_with("llm") && name.ends_with(".exe"),
                _ => false,
            })
            .ok_or("Eseguibile atteso assente dal pacchetto")?;
            match entry.id.as_str() {
                "atomic-agent" => {
                    // Default to the full native TUI; web panel is optional at launch.
                    profile.args = "tui".into();
                    profile.terminal = true;
                    profile.conpty = true;
                }
                "llama-cpp-cuda-dflash2" => {
                    install_cuda(root, entry, executable.parent().unwrap(), cancel, tx)?;
                    profile.args = "--host 127.0.0.1 --port 8081 --gpu-layers 99".into();
                    profile.endpoint = "http://127.0.0.1:8081".into();
                    profile.health = "/health".into();
                }
                _ => {}
            }
            let cwd = executable.parent().unwrap().to_owned();
            if entry.id == "llm-wiki" {
                install_node(root, &stage, entry, cancel, tx)?;
                let script = cwd.join("mcp-server/dist/src/index.js");
                let sdk = cwd.join("mcp-server/node_modules/@modelcontextprotocol/sdk/package.json");
                if !script.is_file() || !sdk.is_file() {
                    install_phase(root, &entry.id, tx, "LLM Wiki disponibile; file MCP non presenti nel pacchetto");
                }
            }
            (executable, cwd)
        };
        let relative = |path: &Path| -> Result<String> {
            if crate::node_runtime::is_managed_path(root, path) {
                return Ok(path.strip_prefix(root)?.to_string_lossy().into_owned());
            }
            let target = dest.join(path.strip_prefix(&stage)?);
            Ok(target
                .strip_prefix(root)?
                .to_str()
                .ok_or("Percorso non valido")?
                .into())
        };
        profile.program = relative(&executable)?;
        profile.cwd = relative(&cwd)?;
        fs::write(
            stage.join("launcher-profile.json"),
            serde_json::to_vec_pretty(&profile)?,
        )?;
        if cancel.load(Ordering::Relaxed) {
            return Err("Operazione annullata".into());
        }
        if entry.id == "browser-use" {
            remove_browser_python_alias(root, &stage)?;
        }
        if matches!(entry.id.as_str(), "browser-use" | "n8n") {
            retry_directory_operation(false, || fs::rename(&stage, &dest))?;
        } else {
            fs::rename(&stage, &dest)?;
        }
        Ok(profile)
    })();
    if result.is_err() {
        // npm may briefly leave open handles after the job has stopped.
        if let Err(error) = clean_detached(&stage) {
            let _ = append_install_log(root, &entry.id, &format!("[Launcher] Staging non rimosso: {error}"));
        }
    }
    result
}

fn install_cuda(
    root: &Path,
    engine: &Entry,
    target: &Path,
    cancel: &Arc<AtomicBool>,
    tx: &mpsc::Sender<Event>,
) -> Result<()> {
    let runtime = fetch(
        root,
        engine,
        &Resource {
            name: CUDA_RUNTIME.into(),
            url: format!(
                "{}/{}",
                engine.source.replace("/tag/", "/download/"),
                CUDA_RUNTIME
            ),
            sha256: "8c79a9b226de4b3cacfd1f83d24f962d0773be79f1e7b75c6af4ded7e32ae1d6".into(),
            bytes: 0,
        },
        cancel,
        tx,
    )?;
    storage::unpack_zip(&runtime, target, cancel)
}

fn disable_comfy_browser(args: &mut String) {
    if !args.split_whitespace().any(|arg| arg == "--disable-auto-launch") {
        args.push_str(" --disable-auto-launch");
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ComfyMode { Normal, Kitchen, Sage }

impl ComfyMode {
    pub fn label(self) -> &'static str {
        match self { Self::Normal => "Normale", Self::Kitchen => "Kitchen Attention", Self::Sage => "Sage Attention" }
    }
}

pub fn comfy_sage_available(root: &Path, profile: &Profile) -> bool {
    workspace::resolve(root, &profile.cwd)
        .join("python_embeded/Lib/site-packages/sageattention/__init__.py").is_file()
}

fn apply_comfy_attention(args: &mut String, mode: ComfyMode) -> Result<()> {
    // Managed profiles are generated without attention flags. Refuse conflicting
    // custom flags instead of silently rewriting user arguments or quoted paths.
    if args.split_whitespace().any(|arg| matches!(arg,
        "--use-ck-attention" | "--use-sage-attention" | "--use-pytorch-cross-attention" |
        "--use-split-cross-attention" | "--use-quad-cross-attention" | "--use-flash-attention")) {
        return Err("Rimuovi i flag attention personalizzati dal profilo prima di scegliere una modalità.".into());
    }
    match mode {
        ComfyMode::Normal => (),
        ComfyMode::Kitchen => args.push_str(" --use-ck-attention"),
        ComfyMode::Sage => args.push_str(" --use-sage-attention"),
    }
    Ok(())
}

pub fn configure_comfy_mode(root: &Path, profile: &mut Profile, mode: ComfyMode) -> Result<()> {
    if mode == ComfyMode::Sage && !comfy_sage_available(root, profile) {
        return Err("Sage Attention non installata. Installa SageAttention nell'ambiente di ComfyUI Easy Install.".into());
    }
    apply_comfy_attention(&mut profile.args, mode)
}

pub fn configure_comfy(root: &Path, id: &str, profile: &mut Profile) -> Result<()> {
    // Also fixes profiles installed with RC9, without reinstalling ComfyUI.
    disable_comfy_browser(&mut profile.args);
    let app = root.join("Apps").join(id).join("State");
    let user = app.join("User");
    let input = app.join("Input");
    let output = crate::storage::app_output_dir(root,id);
    let workflows = user.join("default/workflows");
    for path in [&workflows, &input, &output] {
        storage::managed_dir(root, path)?;
    }
    for (_, name) in storage::WORKFLOWS {
        let source = root.join("Config/Workflows").join(name);
        let target = workflows.join(name);
        if source.is_file() && !target.exists() {
            fs::copy(source, target)?;
        }
    }
    let model_config = app.join("models.yaml");
    let model_paths = concat!(
        "launcher:\n  base_path: ../../../Models/ComfyUI\n",
        "  diffusion_models: diffusion_models\n  clip_vision: clip_vision\n  vae: vae\n",
        "  text_encoders: text_encoders\n  loras: loras\n  model_patches: model_patches\n",
        "  latent_upscale_models: latent_upscale_models\n  clip: clip\n  unet: unet\n",
        "  geometry_estimation: geometry_estimation\n  background_removal: background_removal\n",
    );
    fs::write(&model_config, model_paths)?;
    profile.args.push_str(&format!(
        " --user-directory \"{}\" --input-directory \"{}\" --output-directory \"{}\" --extra-model-paths-config \"{}\"",
        user.display(), input.display(), output.display(), model_config.display(),
    ));
    Ok(())
}

pub fn has_current_version(root: &Path, id: &str, profile: &Profile) -> bool {
    let Some(rev) = revision(id) else { return false; };
    let version = root.join("Apps").join(id).join("Versions").join(rev);
    validate_install(root, &version, profile).is_ok()
}

pub fn browser_cli(root: &Path) -> Option<PathBuf> {
    let version = root.join("Apps/browser-use/Versions").join(revision("browser-use")?);
    let profile = installed_profile(&version).ok()?;
    validate_install(root, &version, &profile).ok()?;
    let wrapper = version.join("browser-use.exe");
    if !wrapper.is_file() || !version.join("browser-use-python.txt").is_file()
        || !fs::canonicalize(&wrapper).ok()?.starts_with(fs::canonicalize(&version).ok()?) { return None; }
    Some(wrapper)
}

pub fn installed_profile(folder: &Path) -> Result<Profile> {
    Ok(serde_json::from_slice(&fs::read(
        folder.join("launcher-profile.json"),
    )?)?)
}

pub(crate) const COMFY_COMPACT_DIR: &str = "c";
const COMFY_LEGACY_DIR: &str = "ComfyUI-Easy-Install";
const COMFY_PYTHON: &str = "python_embeded/python.exe";

pub fn migrate_comfy_runtime(root: &Path, profile: &mut Profile) -> Result<bool> {
    if !profile.managed || Path::new(&profile.cwd).is_absolute()
        || Path::new(&profile.program).is_absolute()
    {
        return Ok(false);
    }
    let cwd = root.join(&profile.cwd);
    if cwd.file_name().and_then(|name| name.to_str()) != Some(COMFY_LEGACY_DIR)
        || root.join(&profile.program) != cwd.join(COMFY_PYTHON)
    {
        return Ok(false);
    }
    let versions = root.join("Apps").join(crate::catalog_view::COMFY_RUNTIME).join("Versions");
    let version = cwd.parent().ok_or("Versione di ComfyUI non valida")?;
    if !version.strip_prefix(&versions).is_ok_and(|path| {
        matches!(path.components().next(), Some(std::path::Component::Normal(_)))
            && path.components().count() == 1
    }) {
        return Ok(false);
    }

    let checked = |path: &Path| crate::skills::checked(root, path).map_err(std::io::Error::other);
    let manifest = version.join("launcher-profile.json");
    if !checked(&manifest)? || !manifest.is_file() { return Ok(false); }
    let mut installed = installed_profile(version)?;
    let compact = version.join(COMFY_COMPACT_DIR);
    let installed_cwd = root.join(&installed.cwd);
    if !installed.managed || (installed_cwd != cwd && installed_cwd != compact)
        || root.join(&installed.program) != installed_cwd.join(COMFY_PYTHON)
    {
        return Ok(false);
    }
    let complete = |folder: &Path| -> Result<bool> {
        let python = folder.join(COMFY_PYTHON);
        let main = folder.join("ComfyUI/main.py");
        Ok(checked(&python)? && python.is_file() && checked(&main)? && main.is_file())
    };
    if checked(&cwd)? {
        if checked(&compact)? { return Err("Esistono due cartelle del runtime ComfyUI".into()); }
        if !complete(&cwd)? { return Err("Installazione ComfyUI incompleta".into()); }
        if crate::workspace::port_occupied(&profile.endpoint) {
            return Err("Chiudi ComfyUI prima di aggiornare il percorso del runtime".into());
        }
        fs::rename(&cwd, &compact)?;
    }
    if !complete(&compact)? { return Err("Runtime ComfyUI non trovato".into()); }

    let new_cwd = compact.strip_prefix(root)?.to_string_lossy().into_owned();
    let new_program = compact.join(COMFY_PYTHON).strip_prefix(root)?.to_string_lossy().into_owned();
    if installed_cwd != compact {
        installed.cwd = new_cwd.clone();
        installed.program = new_program.clone();
        checked(&manifest.with_extension("tmp"))?;
        storage::write_json(&manifest, &installed)?;
    }
    profile.cwd = new_cwd;
    profile.program = new_program;
    Ok(true)
}

#[cfg(test)]
#[test]
fn compact_runtime_preserves_state_and_recovers_legacy_profile() {
    let stamp = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
    let root = std::env::temp_dir().join(format!("pearto-short-path-{stamp}"));
    let base = root.join("Apps/comfyui-easy-install");
    let version = base.join("Versions/3.30.2");
    let old = version.join(COMFY_LEGACY_DIR);
    let new = version.join(COMFY_COMPACT_DIR);
    let executable = old.join(COMFY_PYTHON);
    let data = base.join("State/User");
    for (path, bytes) in [
        (executable.clone(), b"executable".as_slice()),
        (old.join("ComfyUI/main.py"), b"entry".as_slice()),
        (data.join("workflow.json"), b"original workflow".as_slice()),
    ] {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, bytes).unwrap();
    }
    let manifest = version.join("launcher-profile.json");
    let legacy = Profile {
        managed: true,
        args: "custom arguments".into(),
        cwd: old.strip_prefix(&root).unwrap().to_string_lossy().into_owned(),
        program: executable.strip_prefix(&root).unwrap().to_string_lossy().into_owned(),
        ..Default::default()
    };
    storage::write_json(&manifest, &legacy).unwrap();
    let mut profile = legacy.clone();
    assert!(migrate_comfy_runtime(&root, &mut profile).unwrap());
    assert!(!old.exists());
    assert_eq!(fs::read(new.join(COMFY_PYTHON)).unwrap(), b"executable");
    assert_eq!(fs::read(data.join("workflow.json")).unwrap(), b"original workflow");
    assert_eq!(profile.args, legacy.args);
    assert_eq!(installed_profile(&version).unwrap().program, profile.program);
    assert!(!migrate_comfy_runtime(&root, &mut profile).unwrap());

    let mut stale = legacy;
    assert!(migrate_comfy_runtime(&root, &mut stale).unwrap());
    assert_eq!(stale.program, profile.program);
    fs::remove_dir_all(root).unwrap();
}

pub fn migrate_shared_node_profiles(root: &Path, config: &mut peartolauncher::Config) -> Result<bool> {
    let mut changed = false;
    for (id, profile) in &mut config.profiles {
        let Some(node_version) = crate::node_runtime::version_for(id) else { continue; };
        if !profile.managed { continue; }
        let Some(rev) = revision(id) else { continue; };
        let version_dir = root.join("Apps").join(id).join("Versions").join(rev);
        if !version_dir.is_dir() { continue; }
        storage::managed_dir(root, &version_dir)?;
        if validate_install(root, &version_dir, profile).is_err() { continue; }
        let program = root.join(&profile.program);
        let shared = crate::node_runtime::executable(root, node_version);
        if !shared.is_file() {
            let source = if program.file_name().is_some_and(|name| name.eq_ignore_ascii_case("node.exe")) {
                program.parent().map(Path::to_path_buf)
            } else if id == "llm-wiki" {
                Some(version_dir.join(format!("Runtime/node-v{node_version}-win-x64")))
            } else { None };
            if let Some(source) = source {
                crate::node_runtime::ensure_from(root, node_version, &source)?;
            }
        }
        if program.file_name().is_some_and(|name| name.eq_ignore_ascii_case("node.exe"))
            && shared.is_file() && program != shared {
            profile.program = shared.strip_prefix(root)?.to_string_lossy().into_owned();
            fs::write(version_dir.join("launcher-profile.json"), serde_json::to_vec_pretty(profile)?)?;
            changed = true;
        }
    }
    Ok(changed)
}

pub fn validate_install(root: &Path, version: &Path, profile: &Profile) -> Result<()> {
    let version = fs::canonicalize(version)?;
    let program = root.join(&profile.program);
    let cwd = root.join(&profile.cwd);
    if !profile.managed
        || Path::new(&profile.program).is_absolute()
        || Path::new(&profile.cwd).is_absolute()
        || !program.is_file()
        || !cwd.is_dir()
        || !(fs::canonicalize(&program)?.starts_with(&version)
            || crate::node_runtime::is_managed_path(root, &program))
        || !fs::canonicalize(cwd)?.starts_with(&version)
    {
        return Err("Profilo dell'installazione incompleto o fuori dalla versione gestita".into());
    }
    Ok(())
}

pub fn detach_versions(root: &Path, id: &str) -> Result<PathBuf> {
    let id = peartolauncher::safe_relative(id)
        .filter(|path| path.components().count() == 1)
        .ok_or("ID applicazione non valido")?;
    let versions = root.join("Apps").join(&id).join("Versions");
    if !versions.is_dir() {
        return Err("Nessuna versione gestita disponibile".into());
    }
    storage::managed_dir(root, &versions)?;
    let cleanup = root.join("Temp");
    storage::managed_dir(root, &cleanup)?;
    let stamp = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
    let detached = cleanup.join(format!("disinstallazione-{}-{stamp}", id.display()));
    if id == Path::new("browser-use") {
        for version in fs::read_dir(&versions)? {
            let version = version?;
            if version.file_type()?.is_dir() {
                remove_browser_python_alias(root, &version.path())?;
            }
        }
    }
    if matches!(id.to_str(), Some("browser-use" | "n8n")) {
        retry_directory_operation(false, || fs::rename(&versions, &detached))?;
    } else {
        fs::rename(versions, &detached)?;
    }
    Ok(detached)
}

pub fn detach_app_and_runtime(root: &Path, id: &str, runtime: &Path) -> Result<PathBuf> {
    let id = peartolauncher::safe_relative(id)
        .filter(|path| path.components().count() == 1)
        .ok_or("ID applicazione non valido")?;
    let versions = root.join("Apps").join(&id).join("Versions");
    if !versions.is_dir() { return Err("Nessuna versione gestita disponibile".into()); }
    storage::managed_dir(root, &versions)?;
    let expected_runtime = crate::node_runtime::version_for(id.to_str().unwrap_or_default())
        .map(|version| crate::node_runtime::runtime(root, version))
        .ok_or("Applicazione senza runtime Node condiviso")?;
    if runtime != expected_runtime {
        return Err("Runtime condiviso fuori dalla cartella gestita".into());
    }
    storage::managed_dir(root, runtime)?;
    if id == Path::new("browser-use") {
        for version in fs::read_dir(&versions)? {
            let version = version?;
            if version.file_type()?.is_dir() { remove_browser_python_alias(root, &version.path())?; }
        }
    }
    let cleanup = root.join("Temp");
    storage::managed_dir(root, &cleanup)?;
    let stamp = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
    let detached = cleanup.join(format!("disinstallazione-condivisa-{}-{stamp}", id.display()));
    fs::create_dir(&detached)?;
    let version_target = detached.join("Versions");
    let result = (|| -> std::io::Result<()> {
        if matches!(id.to_str(), Some("browser-use" | "n8n")) {
            retry_directory_operation(false, || fs::rename(&versions, &version_target))?;
        } else { fs::rename(&versions, &version_target)?; }
        if let Err(error) = fs::rename(runtime, detached.join("Node")) {
            let restore = fs::rename(&version_target, &versions);
            return Err(restore.err().unwrap_or(error));
        }
        Ok(())
    })();
    if let Err(error) = result {
        let _ = fs::remove_dir(&detached);
        return Err(error.into());
    }
    Ok(detached)
}

fn remove_browser_python_alias(root: &Path, version: &Path) -> Result<()> {
    use windows_sys::Win32::Storage::FileSystem::{FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT};
    let parent = version.join("Runtime/Python");
    if !crate::skills::checked(root, &parent)? {
        return Ok(());
    }
    // uv's minor-version junction targets the absolute staging path. The
    // launcher uses the versioned interpreter and can discard this alias.
    let junction = FILE_ATTRIBUTE_DIRECTORY | FILE_ATTRIBUTE_REPARSE_POINT;
    for entry in fs::read_dir(parent)? {
        let entry = entry?;
        if entry.file_name() == "cpython-3.12-windows-x86_64-none" &&
            entry.metadata()?.file_attributes() & junction == junction {
            // Do not traverse the alias. Some old installations already
            // contain a dangling junction that Win32 reports as missing.
            retry_directory_operation(false, || match fs::remove_dir(entry.path()) {
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
                result => result,
            })?;
            break;
        }
    }
    Ok(())
}

pub fn clean_detached(path: &Path) -> std::io::Result<()> {
    retry_directory_operation(true, || match fs::remove_dir_all(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        result => result,
    })
}

fn retry_directory_operation(
    allow_not_empty: bool,
    mut operation: impl FnMut() -> std::io::Result<()>,
) -> std::io::Result<()> {
    // Windows can retain directory or descendant handles briefly after a
    // setup job exits. Recursive removal can report ERROR_DIR_NOT_EMPTY
    // while those files are still pending deletion.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(8);
    loop {
        match operation() {
            Err(error) if std::time::Instant::now() < deadline &&
                (matches!(error.raw_os_error(), Some(5 | 32 | 33)) ||
                    (allow_not_empty && error.raw_os_error() == Some(145))) => {
                std::thread::sleep(std::time::Duration::from_millis(80));
            }
            result => return result,
        }
    }
}

// Audio recipes own their model dependencies, including repairs of existing runtimes.
pub fn audio_model_id(id: &str) -> Option<&'static str> {
    match id {
        "transcribr" => Some("transcribr-whisper-large-v3"),
        "qwen3-tts" => Some("qwen3-tts-customvoice-0-6b"),
        _ => None,
    }
}
pub fn audio_model_ready(root: &Path, entries: &[Entry], id: &str) -> bool {
    audio_model_id(id).and_then(|id| entries.iter().find(|e| e.id == id)).is_some_and(|model|
        !model.files.is_empty() && model.files.iter().all(|file| storage::destination(root, model, file)
            .is_some_and(|path| path.metadata().is_ok_and(|m| m.is_file() && (file.bytes == 0 || m.len() == file.bytes)))))
}
fn install_audio_model(root: &Path, entry: &Entry, cancel: &Arc<AtomicBool>, tx: &mpsc::Sender<Event>) -> Result<()> {
    let catalog = peartolauncher::catalog();
    let id = audio_model_id(&entry.id).ok_or("Ricetta modello audio assente")?;
    let model = catalog.iter().find(|e| e.id == id).ok_or("Manifest modello audio mancante")?;
    if model.files.is_empty() { return Err("File modello audio mancanti".into()); }
    for file in &model.files {
        if cancel.load(Ordering::Relaxed) { return Err("Operazione annullata".into()); }
        let _ = append_install_log(root, &entry.id, &format!("[Launcher] Modello: {}", file.name));
        fetch(root, model, file, cancel, tx)?;
    }
    if !audio_model_ready(root, &catalog, &entry.id) { return Err("Modello audio incompleto".into()); }
    if entry.id == "transcribr" {
        // faster-whisper resolves the named model through the HF cache. Publish
        // the pinned snapshot reference only if no existing main ref is present.
        let first = storage::destination(root, model, &model.files[0]).ok_or("Cache Whisper non valida")?;
        let snapshot = first.parent().ok_or("Snapshot Whisper mancante")?;
        let commit = snapshot.file_name().and_then(|n| n.to_str()).ok_or("Revisione Whisper mancante")?;
        let repo = snapshot.parent().and_then(Path::parent).ok_or("Repository Whisper mancante")?;
        let refs = repo.join("refs");
        storage::managed_dir(root, &refs)?;
        match OpenOptions::new().write(true).create_new(true).open(refs.join("main")) {
            Ok(mut file) => file.write_all(commit.as_bytes())?,
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => (),
            Err(error) => return Err(error.into()),
        }
    }
    Ok(())
}

// Browser Use's executable is a dependency of the shared skill, not a second card.
pub(crate) fn ensure_browser_cli(root: &Path, cancel: &Arc<AtomicBool>, tx: &mpsc::Sender<Event>) -> Result<()> {
    if browser_cli(root).is_some() { return Ok(()); }
    let entry = peartolauncher::catalog().into_iter().find(|e| e.id == "browser-use").ok_or("Manifest Browser Use mancante")?;
    install_inner(root, &entry, cancel, tx, crate::ocr::DEFAULT_SELECTION)?;
    if browser_cli(root).is_none() { return Err("Runtime Browser Use non disponibile".into()); }
    Ok(())
}

// The complete OCR pack is a mandatory part of the application recipe.
fn install_ocr_pack(root: &Path, entry: &Entry, cancel: &Arc<AtomicBool>, tx: &mpsc::Sender<Event>, (variant, use_dspark): (crate::ocr::Variant, bool)) -> Result<()> {
    let catalog = peartolauncher::catalog();
    for (_, id) in variant.files(use_dspark) {
        if cancel.load(Ordering::Relaxed) { return Err("Operazione annullata".into()); }
        let model = catalog.iter().find(|e| e.id == id).ok_or("Manifest modello OCR mancante")?;
        if model.files.is_empty() { return Err("File modello OCR mancante".into()); }
        for file in &model.files {
            let _ = append_install_log(root, &entry.id, &format!("[Launcher] Pack OCR: {}", file.name));
            fetch(root, model, file, cancel, tx)?;
        }
    }
    Ok(())
}

fn fetch(
    root: &Path,
    entry: &Entry,
    resource: &Resource,
    cancel: &Arc<AtomicBool>,
    tx: &mpsc::Sender<Event>,
) -> Result<PathBuf> {
    let path = storage::destination(root, entry, resource).ok_or("Destinazione non valida")?;
    let _ = append_install_log(root, &entry.id, &format!("[Launcher] Risorsa: {}", resource.name));
    if !path.is_file()
        || (!resource.sha256.is_empty()
            && !storage::hash_file(&path)?.eq_ignore_ascii_case(&resource.sha256))
    {
        storage::transfer(
            &Download {
                label: resource.name.clone(),
                root: root.to_owned(),
                path: path.clone(),
                url: resource.url.clone(),
                sha256: resource.sha256.clone(),
                cancel: cancel.clone(),
            },
            tx,
        )?;
        let _ = append_install_log(root, &entry.id, "[Launcher] Trasferimento completato");
    } else {
        let _ = append_install_log(root, &entry.id, "[Launcher] File già disponibile nella cache");
    }
    if path.starts_with(root.join("Downloads").join(&entry.id)) {
        let _ = tx.send(Event::InstallerDownload(path.clone()));
    }
    Ok(path)
}

fn install_npm(
    root: &Path,
    stage: &Path,
    entry: &Entry,
    (package, version, bin): (&str, &str, &str),
    cancel: &Arc<AtomicBool>,
    tx: &mpsc::Sender<Event>,
) -> Result<(PathBuf, PathBuf)> {
    let (node, npm) = install_node(root, stage, entry, cancel, tx)?;
    let runtime = node.parent().unwrap().to_owned();
    install_phase(root, &entry.id, tx, "Installazione delle dipendenze npm");
    let log = OpenOptions::new().create(true).append(true).open(root.join("Logs").join(format!("{}-install.log", entry.id)))?;
    let mut command = Command::new(&node);
    command
        .current_dir(stage)
        .arg(npm)
        .args([
            "install",
            "--save-exact",
            "--no-audit",
            "--no-fund",
            "--registry=https://registry.npmjs.org",
        ])
        .arg(format!("{package}@{version}"))
        .envs(workspace::app_environment(root, &entry.id)?)
        .env("PATH", workspace::private_path([runtime])?)
        .env_remove("NODE_OPTIONS")
        .env_remove("NODE_PATH")
        .env("npm_config_prefix", stage)
        .env("npm_config_userconfig", stage.join(".npmrc"))
        .env("npm_config_globalconfig", stage.join(".npmrc-global"))
        .stdin(Stdio::null())
        .stdout(log.try_clone()?)
        .stderr(log)
        .creation_flags(CREATE_NO_WINDOW);
    workspace::run_setup(&mut command, cancel)?;
    let script = npm_program(stage, package, version, bin)?;
    Ok((node, script))
}

fn install_node(
    root: &Path,
    stage: &Path,
    entry: &Entry,
    cancel: &Arc<AtomicBool>,
    tx: &mpsc::Sender<Event>,
) -> Result<(PathBuf, PathBuf)> {
    let (version, sha256) = node_release(&entry.id);
    if let Some(shared_version) = crate::node_runtime::version_for(&entry.id) {
        let shared = crate::node_runtime::executable(root, shared_version);
        let npm = shared.parent().unwrap().join("node_modules/npm/bin/npm-cli.js");
        if shared.is_file() && npm.is_file() {
            return Ok((shared, npm));
        }
    }
    let base = format!("https://nodejs.org/dist/v{version}");
    let name = format!("node-v{version}-win-x64.zip");
    let archive = fetch(
        root,
        entry,
        &Resource {
            url: format!("{base}/{name}"),
            name: name.clone(),
            sha256: sha256.into(),
            bytes: 0,
        },
        cancel,
        tx,
    )?;
    let runtime = stage.join("Runtime");
    fs::create_dir_all(&runtime)?;
    storage::unpack_zip(&archive, &runtime, cancel)?;
    let runtime = runtime.join(name.trim_end_matches(".zip"));
    let node = runtime.join("node.exe");
    let npm = runtime.join("node_modules/npm/bin/npm-cli.js");
    if !node.is_file() || !npm.is_file() {
        return Err("Distribuzione Node.js incompleta".into());
    }
    if let Some(shared_version) = crate::node_runtime::version_for(&entry.id) {
        let shared = crate::node_runtime::ensure_from(root, shared_version, &runtime)?;
        return Ok((shared.join("node.exe"), shared.join("node_modules/npm/bin/npm-cli.js")));
    }
    Ok((node, npm))
}

fn npm_program(stage: &Path, package: &str, version: &str, bin: &str) -> Result<PathBuf> {
    let folder = stage.join("node_modules").join(package);
    let manifest: serde_json::Value =
        serde_json::from_slice(&fs::read(folder.join("package.json"))?)?;
    if manifest["name"].as_str() != Some(package) || manifest["version"].as_str() != Some(version) {
        return Err("Nome o versione npm inattesi".into());
    }
    let declared = manifest["bin"]
        .as_str()
        .or_else(|| manifest["bin"][bin].as_str())
        .ok_or("Comando npm assente dal pacchetto")?;
    let path = folder.join(
        peartolauncher::safe_relative(declared.trim_start_matches("./"))
            .ok_or("Comando npm fuori dal pacchetto")?,
    );
    if !path.is_file() || !fs::canonicalize(&path)?.starts_with(fs::canonicalize(folder)?) {
        return Err("File del comando npm assente o fuori dal pacchetto".into());
    }
    Ok(path)
}

fn install_python(
    root: &Path,
    stage: &Path,
    entry: &Entry,
    (package, requirements): (&Path, bool),
    cancel: &Arc<AtomicBool>,
    tx: &mpsc::Sender<Event>,
) -> Result<PathBuf> {
    let (uv, python) = install_python_runtime(root, stage, entry, cancel, tx)?;
    let site = python.parent().unwrap().join("Lib/site-packages");
    install_phase(root, &entry.id, tx, "Installazione delle dipendenze Python");
    let mut install = python_setup(root, stage, entry, &uv)?;
    install
        .args(["--no-config", "pip", "install", "--python"])
        .arg(&python)
        .arg("--target")
        .arg(&site)
        .args(["--default-index", "https://pypi.org/simple"]);
    if requirements {
        install.arg("--requirements");
    }
    workspace::run_setup(install.arg(package), cancel)?;
    Ok(python)
}

pub(crate) fn install_ocr_sdk(root: &Path, stage: &Path, entry: &Entry, cancel: &Arc<AtomicBool>, tx: &mpsc::Sender<Event>) -> Result<()> {
    let (uv, python) = install_python_runtime(root, stage, entry, cancel, tx)?;
    let site = python.parent().ok_or("Runtime OCR non valido")?.join("Lib/site-packages");
    let mut command = python_setup(root, stage, entry, &uv)?;
    workspace::run_setup(
        command.args(["--no-config", "pip", "install", "--python"]).arg(&python)
            .arg("--target").arg(site)
            .args(["--default-index", "https://pypi.org/simple", "--only-binary", ":all:", "minicpm-ocr[all]==1.0.5", "paddlepaddle==3.3.0"]),
        cancel,
    )?;
    let mut check = Command::new(python);
    check.current_dir(stage)
        .envs(workspace::app_environment(root, &entry.id)?)
        .env("PADDLE_PDX_DISABLE_MODEL_SOURCE_CHECK", "True")
        .args(["-I", "-c", "import minicpmvocr.cli, paddle, paddlex"]);
    setup_output(root, &entry.id, &mut check)?;
    workspace::run_setup(&mut check, cancel)?;
    Ok(())
}

pub(crate) fn install_comfy_mcp(root: &Path, cancel: &Arc<AtomicBool>) -> Result<Vec<PathBuf>> {
    // The repair button and both ComfyUI recipes share one versioned connector.
    static INSTALL: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _guard = loop {
        if cancel.load(Ordering::Relaxed) { return Err("Operazione annullata".into()); }
        match INSTALL.try_lock() {
            Ok(guard) => break guard,
            Err(std::sync::TryLockError::WouldBlock) => std::thread::sleep(std::time::Duration::from_millis(100)),
            Err(std::sync::TryLockError::Poisoned(_)) => return Err("Installazione del connettore MCP non disponibile".into()),
        }
    };
    if crate::additional_mcp::comfy_installed(root) { return Ok(Vec::new()); }
    let runtime = crate::additional_mcp::comfy_runtime(root);
    storage::managed_dir(root, runtime.parent().unwrap())?;
    let stamp = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
    let stage = root.join(format!(".comfy-mcp-{stamp:x}"));
    fs::create_dir(&stage)?;
    let entry = Entry { id: "comfy-mcp".into(), name: "ComfyUI MCP".into(), group: "App".into(),
        desc: String::new(), source: String::new(), files: Vec::new() };
    let (tx, rx) = mpsc::channel();
    let result = (|| -> Result<()> {
        let (uv, python) = install_python_runtime(root, &stage, &entry, cancel, &tx)?;
        let site = python.parent().unwrap().join("Lib/site-packages");
        let mut command = python_setup(root, &stage, &entry, &uv)?;
        workspace::run_setup(command.args(["--no-config", "pip", "install", "--python"]).arg(&python)
            .arg("--target").arg(site)
            .args(["--default-index", "https://pypi.org/simple", "comfy-mcp==0.11.0", "comfy-cli==1.29.0"]), cancel)?;
        let mut check = Command::new(&python);
        check.current_dir(&stage).args(["-I", "-c", "import comfy_mcp.server, comfy_cli.__main__"]);
        setup_output(root, &entry.id, &mut check)?;
        workspace::run_setup(&mut check, cancel)?;
        fs::write(stage.join("comfy.exe"), include_bytes!(concat!(env!("OUT_DIR"), "/comfy.exe")))?;
        fs::rename(&stage, runtime)?;
        Ok(())
    })();
    if result.is_err() { let _ = fs::remove_dir_all(&stage); }
    result?;
    let _ = append_install_log(root, &entry.id, "[Launcher] Installazione completata");
    Ok(rx.try_iter().filter_map(|event| match event {
        Event::InstallerDownload(path) => Some(path), _ => None,
    }).collect())
}

#[cfg(test)]
#[test]
fn bundled_mcp_reuses_the_same_installed_connector() {
    let stamp = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
    let root = std::env::temp_dir().join(format!("pearto-bundled-mcp-{}-{stamp}", std::process::id()));
    let runtime = crate::additional_mcp::comfy_runtime(&root);
    for file in ["p/python.exe", "comfy.exe", "p/Lib/site-packages/comfy_mcp/server.py"] {
        let path = runtime.join(file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, b"fixture").unwrap();
    }
    let entries = peartolauncher::catalog();
    let (tx, rx) = mpsc::channel();
    let cancel = Arc::new(AtomicBool::new(false));
    for id in [crate::catalog_view::COMFY_RUNTIME, "comfyui-portable"] {
        let entry = entries.iter().find(|entry| entry.id == id).unwrap();
        install_bundled_mcp(&root, entry, &cancel, &tx).unwrap();
    }
    assert!(install_comfy_mcp(&root, &cancel).unwrap().is_empty());
    assert!(rx.try_recv().is_err());
    fs::remove_dir_all(root).unwrap();
}

fn install_python_runtime(
    root: &Path,
    stage: &Path,
    entry: &Entry,
    cancel: &Arc<AtomicBool>,
    tx: &mpsc::Sender<Event>,
) -> Result<(PathBuf, PathBuf)> {
    const PYTHON: &str = "3.12.12";
    let uv = fetch(root, entry, &uv_archive(), cancel, tx)?;
    let runtime = stage.join("Runtime");
    let bootstrap = runtime.join("uv");
    storage::managed_dir(root, &bootstrap)?;
    storage::unpack_zip(&uv, &bootstrap, cancel)?;
    let uv = crate::find_executable(&bootstrap, |name| name == "uv.exe")
        .ok_or("uv.exe assente dall'archivio")?;
    let python_dir = runtime.join("Python");
    install_phase(root, &entry.id, tx, "Preparazione del runtime Python privato");
    workspace::run_setup(
        python_setup(root, stage, entry, &uv)?.args(["--no-config", "python", "install", PYTHON]),
        cancel,
    )?;
    let python = crate::find_executable(&python_dir, |name| name == "python.exe")
        .ok_or("Il runtime non contiene python.exe")?;
    if matches!(entry.id.as_str(), "kimodo" | "ai-toolkit-di-ostris" | "minicpm-ocr" | "comfy-mcp") {
        // CPython and PyTorch still use APIs with the classic Win32 path limit.
        let compact = stage.join("p");
        fs::rename(python.parent().ok_or("Runtime Python non valido")?, &compact)?;
        return Ok((uv, compact.join("python.exe")));
    }
    Ok((uv, python))
}

fn python_setup(root: &Path, stage: &Path, entry: &Entry, uv: &Path) -> Result<Command> {
    let mut command = Command::new(uv);
    command
        .current_dir(stage)
        .envs(workspace::app_environment(root, &entry.id)?)
        .env("PATH", workspace::private_path([])?)
        .env("UV_PYTHON_INSTALL_DIR", stage.join("Runtime/Python"))
        .env("UV_PYTHON_INSTALL_BIN", "0")
        .env("UV_PYTHON_INSTALL_REGISTRY", "0")
        .env("UV_LINK_MODE", "copy")
        .env_remove("VIRTUAL_ENV")
        .env_remove("PYTHONPATH")
        .env_remove("PYTHONHOME");
    setup_output(root, &entry.id, &mut command)?;
    Ok(command)
}

fn setup_output(root: &Path, id: &str, command: &mut Command) -> Result<()> {
    let log = OpenOptions::new()
        .create(true)
        .append(true)
        .open(root.join("Logs").join(format!("{id}-install.log")))?;
    // Do not log arguments or environment variables, which may contain credentials.
    let program = Path::new(command.get_program()).file_name().unwrap_or(command.get_program()).to_string_lossy();
    append_install_log(root, id, &format!("[Launcher] Avvio processo: {program}"))?;
    command
        .env("PYTHONUNBUFFERED", "1")
        .stdin(Stdio::null())
        .stdout(log.try_clone()?)
        .stderr(log)
        .creation_flags(CREATE_NO_WINDOW);
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn pinokio_uses_private_compatible_node_release() {
        assert_eq!(node_release("pinokio").0, "22.23.5");
        assert_eq!(node_release("pinokio").1.len(), 64);
        assert_eq!(revision("pinokio"), Some("8.3.7-node22.23.5-web2"));
        for id in ["n8n", "remotion", "bolt-diy", "llm-wiki", "rea", "deepseek-harness"] {
            assert_eq!(node_release(id).0, "24.22.3");
            assert_ne!(node_release(id).1, node_release("pinokio").1);
        }
    }

    #[test]
    fn detaches_final_shared_node_with_the_uninstalled_app() {
        let stamp = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let root = std::env::temp_dir().join(format!("pearto-shared-uninstall-{stamp}"));
        let versions = root.join("Apps/n8n/Versions/current");
        let node = root.join("Runtime/Node/24.22.3");
        fs::create_dir_all(&versions).unwrap();
        fs::create_dir_all(&node).unwrap();
        fs::write(versions.join("profile.json"), b"app").unwrap();
        fs::write(node.join("node.exe"), b"node").unwrap();
        let detached = detach_app_and_runtime(&root, "n8n", &root.join("Runtime/Node/24.22.3")).unwrap();
        assert!(!root.join("Apps/n8n/Versions").exists());
        assert!(!node.exists());
        assert_eq!(fs::read(detached.join("Versions/current/profile.json")).unwrap(), b"app");
        assert_eq!(fs::read(detached.join("Node/node.exe")).unwrap(), b"node");
        clean_detached(&detached).unwrap();
        fs::remove_dir_all(root).unwrap();
    }

    use super::*;
    use std::{fs::File, io::Write};

    #[test]
    fn audio_model_readiness_requires_every_manifest_file_at_expected_size() {
        let stamp = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let root = std::env::temp_dir().join(format!("nexus-audio-{}-{stamp}", std::process::id()));
        let mut entries = peartolauncher::catalog();
        for id in ["transcribr", "qwen3-tts"] {
            let model_id = audio_model_id(id).unwrap();
            let model = entries.iter_mut().find(|e| e.id == model_id).unwrap();
            assert!(!model.files.is_empty());
            for file in &mut model.files { file.bytes = 3; }
            assert!(!audio_model_ready(&root, &entries, id));
            let model = entries.iter().find(|e| e.id == model_id).unwrap();
            for file in &model.files {
                let path = storage::destination(&root, model, file).unwrap();
                fs::create_dir_all(path.parent().unwrap()).unwrap();
                fs::write(path, b"abc").unwrap();
            }
            assert!(audio_model_ready(&root, &entries, id));
            fs::write(storage::destination(&root, model, &model.files[0]).unwrap(), b"a").unwrap();
            assert!(!audio_model_ready(&root, &entries, id));
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn comfy_launch_modes_are_exclusive() {
        let base = r#"-s ComfyUI\main.py --port 8189 --user-directory "C:\My Data""#;
        for (mode, flag) in [(ComfyMode::Normal, ""), (ComfyMode::Kitchen, " --use-ck-attention"), (ComfyMode::Sage, " --use-sage-attention")] {
            let mut args = base.to_owned();
            apply_comfy_attention(&mut args, mode).unwrap();
            assert_eq!(args, format!("{base}{flag}"));
        }
        let mut args = format!("{base} --use-sage-attention");
        assert!(apply_comfy_attention(&mut args, ComfyMode::Kitchen).is_err());
    }

    #[test]
    fn comfy_browser_flag_is_idempotent() {
        let mut args = "-s ComfyUI/main.py --port 8189".to_owned();
        disable_comfy_browser(&mut args);
        disable_comfy_browser(&mut args);
        assert_eq!(args.matches("--disable-auto-launch").count(), 1);
    }

    #[test]
    fn catalog_apps_have_a_managed_recipe() {
        let missing: Vec<_> = peartolauncher::catalog()
            .into_iter()
            .filter(|entry| entry.group == "App" && !(entry.files.is_empty() && matches!(entry.id.as_str(), "blender-mcp" | "unreal-mcp" | "artcraft-suite")) && !supported(&entry.id))
            .map(|entry| entry.id)
            .collect();
        assert!(missing.is_empty(), "Ricette assenti: {missing:?}");
    }

    #[test]
    fn catalog_install_publishes_a_relocatable_profile_and_reuses_the_version() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join(format!("Installazione prova è {}", std::process::id()));
        // Cargo usa il target del workspace, non quello del crate.
        // Il fixture deve esistere anche quando questo test gira per primo.
        fs::create_dir_all(&root).unwrap();
        storage::setup(&root).unwrap();
        let mut entry = peartolauncher::catalog()
            .into_iter()
            .find(|entry| entry.id == "atomic-agent")
            .unwrap();
        let archive = storage::destination(&root, &entry, &entry.files[0]).unwrap();
        storage::managed_dir(&root, archive.parent().unwrap()).unwrap();
        let mut zip = zip::ZipWriter::new(File::create(&archive).unwrap());
        zip.start_file(
            "app/atomic-agent.exe",
            zip::write::SimpleFileOptions::default(),
        )
        .unwrap();
        zip.write_all(b"offline fixture").unwrap();
        zip.finish().unwrap();
        entry.files[0].sha256 = storage::hash_file(&archive).unwrap();
        let cancel = Arc::new(AtomicBool::new(false));
        let (tx, _) = mpsc::channel();
        let profile = install(&root, &entry, &cancel, &tx, crate::ocr::DEFAULT_SELECTION).unwrap();
        assert!(profile.managed && profile.terminal && profile.conpty);
        assert_eq!(profile.args,"tui");
        let log = fs::read_to_string(root.join("Logs/atomic-agent-install.log")).unwrap();
        assert!(log.contains("Estrazione del pacchetto") && log.contains("Preparazione completata"));
        assert!(!Path::new(&profile.program).is_absolute());
        assert_eq!(
            fs::read(root.join(&profile.program)).unwrap(),
            b"offline fixture"
        );
        let moved = root.with_file_name(format!("Workspace spostato à {}", std::process::id()));
        fs::rename(&root, &moved).unwrap();
        let reopened = install(&moved, &entry, &cancel, &tx, crate::ocr::DEFAULT_SELECTION).unwrap();
        assert_eq!(reopened.program, profile.program);
        assert!(moved.join(&reopened.program).is_file());
        cancel.store(true, Ordering::Relaxed);
        assert!(install(&moved, &entry, &cancel, &tx, crate::ocr::DEFAULT_SELECTION).is_err());
        assert!(moved.join(&reopened.program).is_file());
    }

    #[test]
    fn managed_terminal_runs_after_relocation_and_uninstall_preserves_state() {
        let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("target");
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = base.join(format!("Portable ciclo {stamp}")).join("Data");
        fs::create_dir_all(&root).unwrap();
        storage::setup(&root).unwrap();
        let mut entry = peartolauncher::catalog()
            .into_iter()
            .find(|e| e.id == "atomic-agent")
            .unwrap();
        let archive = storage::destination(&root, &entry, &entry.files[0]).unwrap();
        storage::managed_dir(&root, archive.parent().unwrap()).unwrap();
        let system = PathBuf::from(std::env::var_os("SystemRoot").unwrap());
        let mut zip = zip::ZipWriter::new(File::create(&archive).unwrap());
        zip.start_file("atomic-agent.exe", zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(&fs::read(system.join("System32/cmd.exe")).unwrap())
            .unwrap();
        zip.finish().unwrap();
        entry.files[0].sha256 = storage::hash_file(&archive).unwrap();
        let cancel = Arc::new(AtomicBool::new(false));
        let (tx, _) = mpsc::channel();
        let mut profile = install(&root, &entry, &cancel, &tx, crate::ocr::DEFAULT_SELECTION).unwrap();
        // This fixture uses cmd.exe, not the actual Atomic CLI.
        profile.args.clear();
        profile.terminal = true;
        profile.conpty = true;
        let portable = base.join(format!("Portable spostato è {stamp}"));
        fs::rename(root.parent().unwrap(), &portable).unwrap();
        let root = portable.join("Data");
        let mut process = workspace::spawn(&root, &entry.id, &profile).unwrap();
        assert!(process.running(), "Il terminale gestito si e' chiuso subito");
        // Non confrontare l'intero percorso Unicode con i byte del log ConPTY:
        // il terminale ha una larghezza fissa (110 colonne) e puo' andare a capo
        // durante la stampa di un percorso lungo. Verifichiamo invece che cmd
        // scriva realmente nella USERPROFILE portabile e che l'output sia letto.
        let state = root.join("Apps").join("atomic-agent").join("State");
        let probe = state.join("portable-home-check.txt");
        let marker = "AI_LAUNCHER_PORTABLE_HOME_OK";
        assert!(process.input(format!(
            "cd /d \"%USERPROFILE%\" && echo {marker}>portable-home-check.txt && echo {marker}\r"
        )));
        let log_path = root.join("Logs/atomic-agent.log");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(8);
        loop {
            let correct_home = fs::read_to_string(&probe)
                .is_ok_and(|content| content.trim() == marker);
            let log_bytes = fs::read(&log_path).unwrap_or_default();
            let terminal_logged_output = log_bytes
                .windows(marker.len())
                .any(|window| window == marker.as_bytes());
            if correct_home && terminal_logged_output {
                break;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "ConPTY probe fallito: home={correct_home}, log={terminal_logged_output}; output: {}",
                String::from_utf8_lossy(&log_bytes)
            );
            std::thread::sleep(std::time::Duration::from_millis(30));
        }
        process.stop().unwrap();
        drop(process);
        let detached = detach_versions(&root, &entry.id).unwrap();
        clean_detached(&detached).unwrap();
        assert!(!root.join(&profile.program).exists());
        assert!(state.is_dir());
        assert!(root.join("Logs/atomic-agent.log").is_file());
    }
    #[test]
    fn browser_use_shim_is_a_windows_executable() {
        let bytes = include_bytes!(concat!(env!("OUT_DIR"), "/browser-use.exe"));
        assert!(bytes.len() > 4096);
        assert_eq!(&bytes[..2], b"MZ");
        assert!(supported("browser-use"));
    }
}

/// Install the official Blender Lab extension and MCP server against the selected
/// existing Blender installation. The Python runtime is private to PeartoLauncher.
/// Blender preferences are updated only after the user has explicitly consented.
pub fn setup_blender(root:&Path, entry:&Entry, blender:&Path)->Result<(peartolauncher::ExternalMcp, Vec<PathBuf>)>{
    storage::managed_dir(root,&root.join("Logs"))?;
    append_install_log(root,&entry.id,"[Launcher] Configurazione automatica Blender MCP")?;
    let tasklist=PathBuf::from(std::env::var_os("SystemRoot").ok_or("SystemRoot assente")?).join("System32/tasklist.exe");
    let ensure_closed=||->Result<()> {
        let out=Command::new(&tasklist).args(["/FI","IMAGENAME eq blender.exe","/FO","CSV","/NH"]).creation_flags(CREATE_NO_WINDOW).output()?;
        if !out.status.success(){return Err("Impossibile controllare i processi Blender".into());}
        if String::from_utf8_lossy(&out.stdout).to_ascii_lowercase().contains("\"blender.exe\""){return Err("Chiudi tutte le istanze di Blender prima di installare l'estensione".into());}
        Ok(())
    };
    ensure_closed()?;
    let version=Command::new(blender).arg("--version").creation_flags(CREATE_NO_WINDOW).output()?;
    let text=String::from_utf8_lossy(&version.stdout);
    let compatible=text.lines().find_map(|line|line.strip_prefix("Blender ")).and_then(|s|{
        let mut v=s.split('.');Some((v.next()?.parse::<u32>().ok()?,v.next()?.parse::<u32>().ok()?))
    }).is_some_and(|v|v >= (5,1));
    if !version.status.success() || !compatible{return Err("Il server ufficiale richiede Blender 5.1 o successivo".into());}
    // Use a distinct setup directory on every attempt; never overwrite a live MCP runtime.
    let stamp=SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
    let stage=root.join("Apps/blender-mcp/Versions").join(format!("lab-{stamp}"));
    storage::managed_dir(root,&stage)?;
    let cancel=Arc::new(AtomicBool::new(false));
    let (watch_tx,watch_rx)=mpsc::channel::<()>();
    let deadline=cancel.clone();
    std::thread::spawn(move||{if matches!(watch_rx.recv_timeout(std::time::Duration::from_secs(1200)),Err(mpsc::RecvTimeoutError::Timeout)){deadline.store(true,Ordering::Release);}});
    let _watch_guard=watch_tx;
    let (tx,rx)=mpsc::channel();
    let result=(||->Result<peartolauncher::ExternalMcp>{
        // The Blender Lab v1.0.3 source is verified before building the extension.
        let archive=fetch(root,entry,&blender_mcp_source(),&cancel,&tx)?;
        let sources=stage.join("Source");storage::managed_dir(root,&sources)?;
        storage::unpack_zip(&archive,&sources,&cancel)?;
        let repo=if sources.join("mcp/pyproject.toml").is_file(){sources.clone()}else{
            fs::read_dir(&sources)?.filter_map(|e|e.ok()).map(|e|e.path()).find(|p|p.join("mcp/pyproject.toml").is_file()).ok_or("Archivio Blender Lab non riconosciuto (mcp/pyproject.toml assente)")?
        };
        let addon=[repo.join("addon/blender_mcp_addon"),repo.join("mcp/blender_mcp_addon")].into_iter().find(|p|p.join("blender_manifest.toml").is_file()).ok_or("Estensione Blender Lab non trovata nell'archivio")?;
        let (uv,python)=install_python_runtime(root,&stage,entry,&cancel,&tx)?;
        let venv=stage.join("Server");
        install_phase(root,&entry.id,&tx,"Creazione ambiente MCP Blender");
        workspace::run_setup(python_setup(root,&stage,entry,&uv)?.args(["--no-config","venv","--python"]).arg(&python).arg(&venv),&cancel)?;
        let server_python=venv.join("Scripts/python.exe");
        workspace::run_setup(python_setup(root,&stage,entry,&uv)?.args(["--no-config","pip","install","--python"]).arg(&server_python).arg("mcp[cli]>=1.2.0,<2").arg(repo.join("mcp")),&cancel)?;
        let server=venv.join("Scripts/blender-mcp.exe");
        if !server.is_file(){return Err("Il runtime non contiene blender-mcp.exe".into());}
        let mut check=Command::new(&server);check.arg("--help");setup_output(root,&entry.id,&mut check)?;workspace::run_setup(&mut check,&cancel)?;
        // Don't modify preferences while Blender has an open instance; it could overwrite them on exit.
        ensure_closed()?;
        let run_blender=|args:&[&std::ffi::OsStr]|->Result<()> {
            let mut cmd=Command::new(blender);cmd.args(args);setup_output(root,&entry.id,&mut cmd)?;workspace::run_setup(&mut cmd,&cancel)?;Ok(())
        };
        // Refuse a duplicate installation in a second repository. Existing MCP in
        // another repository can still be registered using the manual fallback.
        let preflight="import bpy, addon_utils; assert not any(m.__name__.startswith('bl_ext.') and m.__name__.endswith('.mcp') and m.__name__ != 'bl_ext.user_default.mcp' for m in addon_utils.modules()), 'MCP gia presente in un altro repository: evita duplicati'";
        run_blender(&["--background".as_ref(),"--python-exit-code".as_ref(),"1".as_ref(),"--python-expr".as_ref(),preflight.as_ref()])?;
        let packages=stage.join("Extension");storage::managed_dir(root,&packages)?;
        install_phase(root,&entry.id,&tx,"Installazione estensione ufficiale in Blender");
        run_blender(&["--command".as_ref(),"extension".as_ref(),"build".as_ref(),"--source-dir".as_ref(),addon.as_os_str(),"--output-dir".as_ref(),packages.as_os_str()])?;
        let zips:Vec<_>=fs::read_dir(&packages)?.filter_map(|e|e.ok()).map(|e|e.path()).filter(|p|p.extension().is_some_and(|e|e.eq_ignore_ascii_case("zip"))&&p.is_file()).collect();
        if zips.len()!=1{return Err("Build estensione MCP: atteso un unico ZIP".into());}
        ensure_closed()?;
        // Online access is a Blender-wide preference; the installation dialog explicitly authorizes it.
        let online="import bpy; bpy.context.preferences.system.use_online_access=True; bpy.ops.wm.save_userpref()";
        run_blender(&["--background".as_ref(),"--python-exit-code".as_ref(),"1".as_ref(),"--python-expr".as_ref(),online.as_ref()])?;
        run_blender(&["--command".as_ref(),"extension".as_ref(),"install-file".as_ref(),"--repo=user_default".as_ref(),"--enable".as_ref(),zips[0].as_os_str()])?;
        // Verify the enabled add-on survives a fresh Blender process before registering it.
        let verify="import bpy; a=bpy.context.preferences.addons.get('bl_ext.user_default.mcp'); assert a is not None, 'MCP non abilitato'; p=a.preferences; setattr(p, 'auto_start', True) if hasattr(p, 'auto_start') else None; bpy.ops.wm.save_userpref()";
        run_blender(&["--background".as_ref(),"--python-exit-code".as_ref(),"1".as_ref(),"--python-expr".as_ref(),verify.as_ref()])?;
        let spec=peartolauncher::ExternalMcp{command:server.to_string_lossy().into_owned(),blender_exe:blender.to_string_lossy().into_owned(),..Default::default()};
        crate::external_mcp::validate("blender",&spec).map_err(std::io::Error::other)?;
        Ok(spec)
    })();
    match &result {Ok(_)=>{let _=append_install_log(root,&entry.id,"[Launcher] Estensione e server MCP pronti per la registrazione");},Err(e)=>{let _=append_install_log(root,&entry.id,&format!("[Launcher] Errore: {e}"));}}
    result.map(|spec| {
        let downloads = rx.try_iter().filter_map(|event| match event {
            Event::InstallerDownload(path) => Some(path),
            _ => None,
        }).collect();
        (spec, downloads)
    })
}
