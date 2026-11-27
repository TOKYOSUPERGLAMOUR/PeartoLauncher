use super::*;

pub(super) fn revision(id: &str) -> Option<&'static str> {
    Some(match id {
        "comfyui-easy-install" => "3.30.2",
        "ai-toolkit-di-ostris" => "d6a18ad-python3.12.12-rust2",
        "clm" => crate::clm_runtime::REVISION,
        "flashvsr-v0-6" => "0.6-cu128-rust1",
        "kimodo" => "e1c219c-python3.12.12-rust3",
        "minimax-h3-synctile" => "0b3db74-comfy0.42.1",
        "pinokio" => "8.3.7-node22.23.5-web2",
        "remotion" => "4.0.545-node24.22.3",
        "rea" => "6.10.1-node24.22.3",
        _ => return None,
    })
}

pub(super) fn install(
    root: &Path,
    stage: &Path,
    entry: &Entry,
    profile: &mut Profile,
    cancel: &Arc<AtomicBool>,
    tx: &mpsc::Sender<Event>,
) -> Result<(PathBuf, PathBuf)> {
    let recipe = Recipe {
        root,
        stage,
        entry,
        cancel,
        tx,
    };
    match entry.id.as_str() {
        "comfyui-easy-install" => recipe.easy_comfy(profile),
        "ai-toolkit-di-ostris" => recipe.toolkit(profile),
        "clm" => recipe.clm(profile),
        "flashvsr-v0-6" => recipe.flashvsr(profile),
        "kimodo" => recipe.kimodo(profile),
        "minimax-h3-synctile" => recipe.minimax(profile),
        "pinokio" => recipe.pinokio(profile),
        "remotion" => recipe.remotion(profile),
        "rea" => recipe.rea(profile),
        _ => Err("Ricetta sconosciuta".into()),
    }
}

struct Recipe<'a> {
    root: &'a Path,
    stage: &'a Path,
    entry: &'a Entry,
    cancel: &'a Arc<AtomicBool>,
    tx: &'a mpsc::Sender<Event>,
}

impl Recipe<'_> {
    fn log(&self) -> PathBuf {
        self.root
            .join("Logs")
            .join(format!("{}-install.log", self.entry.id))
    }

    fn phase(&self, phase: &'static str) {
        install_phase(self.root, &self.entry.id, self.tx, phase);
    }

    fn asset(&self) -> Result<PathBuf> {
        let file = self.entry.files.first().ok_or("Pacchetto mancante")?;
        fetch(self.root, self.entry, file, self.cancel, self.tx)
    }

    fn download(&self, name: &str, url: &str, sha256: &str) -> Result<PathBuf> {
        fetch(
            self.root,
            self.entry,
            &Resource {
                name: name.into(),
                url: url.into(),
                sha256: sha256.into(),
                bytes: 0,
            },
            self.cancel,
            self.tx,
        )
    }

    fn command(&self, program: &Path, cwd: &Path, path: &[PathBuf]) -> Result<Command> {
        let mut command = Command::new(program);
        command
            .current_dir(cwd)
            .envs(workspace::app_environment(self.root, &self.entry.id)?)
            .env("PATH", workspace::private_path(path.iter().cloned())?)
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("PYTHONNOUSERSITE", "1")
            .env_remove("PYTHONHOME")
            .env_remove("PYTHONPATH")
            .env_remove("VIRTUAL_ENV")
            .env_remove("NODE_OPTIONS")
            .env_remove("NODE_PATH");
        // CEI launches Git indirectly through its batch worker. Pass the
        // configuration through the environment to every descendant process,
        // including git clone and index-pack, without changing system settings.
        if self.entry.id == "comfyui-easy-install" {
            command.env("GIT_CONFIG_COUNT", "1")
                .env("GIT_CONFIG_KEY_0", "core.longpaths")
                .env("GIT_CONFIG_VALUE_0", "true");
        }
        // AI Toolkit's manager spawns uv, which in turn runs Git in its own
        // cache repositories. A per-checkout config does not reach those.
        if self.entry.id == "ai-toolkit-di-ostris" {
            let cache = self.root.join("Cache/at-uv2");
            storage::managed_dir(self.root, &cache)?;
            let config = cache.join("git.cfg");
            // Never write through a pre-existing link in the portable cache.
            use std::os::windows::fs::MetadataExt;
            let settings = "[core]\n\tlongpaths = true\n";
            match fs::OpenOptions::new().write(true).create_new(true).open(&config) {
                Ok(mut file) => { std::io::Write::write_all(&mut file, settings.as_bytes())?; }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                    let meta = fs::symlink_metadata(&config)?;
                    if !meta.is_file() || meta.file_attributes() & 0x400 != 0 || fs::read_to_string(&config)? != settings {
                        return Err("Configurazione Git privata di AI Toolkit non valida".into());
                    }
                }
                Err(e) => return Err(e.into()),
            }
            storage::managed_dir(self.root, &cache.join("uv"))?;
            command.env("GIT_CONFIG_GLOBAL", config)
                .env("GIT_CONFIG_COUNT", "1")
                .env("GIT_CONFIG_KEY_0", "core.longpaths")
                .env("GIT_CONFIG_VALUE_0", "true")
                .env("UV_CACHE_DIR", cache.join("uv"));
        }
        setup_output(self.root, &self.entry.id, &mut command)?;
        Ok(command)
    }

    fn system(&self, name: &str) -> Result<PathBuf> {
        let root = std::env::var_os("SystemRoot").ok_or("SystemRoot assente")?;
        Ok(PathBuf::from(root).join("System32").join(name))
    }

    fn run(&self, command: &mut Command) -> Result<()> {
        let program = Path::new(command.get_program()).file_name()
            .unwrap_or(command.get_program()).to_string_lossy().into_owned();
        workspace::run_setup(command, self.cancel).map_err(|error| {
            format!("{program}: {error}").into()
        })
    }

    fn batch(&self, cwd: &Path, name: &str, args: &[&str], path: &[PathBuf]) -> Result<Command> {
        let mut command = self.command(&self.system("cmd.exe")?, cwd, path)?;
        command.args(["/d", "/c", "call", name]).args(args);
        Ok(command)
    }

    fn git(&self) -> Result<PathBuf> {
        let archive = self.download(
            "MinGit-2.51.2-64-bit.zip",
            "https://github.com/git-for-windows/git/releases/download/v2.51.2.windows.1/MinGit-2.51.2-64-bit.zip",
            "8f0a7bc389c0bccc9daf6107cff4efb176348e34b8d787f02a36679a5588e072",
        )?;
        let folder = self.stage.join("Runtime/Git");
        fs::create_dir_all(&folder)?;
        storage::unpack_zip(&archive, &folder, self.cancel)?;
        let git = folder.join("cmd/git.exe");
        require(&git)?;
        Ok(git)
    }

    fn python(&self) -> Result<(PathBuf, PathBuf)> {
        install_python_runtime(self.root, self.stage, self.entry, self.cancel, self.tx)
    }

    fn pip(&self, uv: &Path, python: &Path) -> Result<Command> {
        let mut command = python_setup(self.root, self.stage, self.entry, uv)?;
        command
            .args(["--no-config", "pip", "install", "--python"])
            .arg(python)
            .arg("--target")
            .arg(python.parent().unwrap().join("Lib/site-packages"));
        Ok(command)
    }

    fn torch_cuda(&self, uv: &Path, python: &Path) -> Result<()> {
        self.phase("Installazione di PyTorch per NVIDIA");
        self.run(self.pip(uv, python)?.args([
            "--default-index",
            "https://download.pytorch.org/whl/cu128",
            "torch==2.9.0",
            "torchvision==0.24.0",
        ]))
    }

    fn easy_comfy(&self, profile: &mut Profile) -> Result<(PathBuf, PathBuf)> {
        self.phase("Preparazione di ComfyUI Easy Install");
        storage::unpack_zip(&self.asset()?, self.stage, self.cancel)?;
        let script = self.stage.join("ComfyUI-Easy-Install.bat");
        require(&script)?;
        let git = self.git()?;
        self.phase("Verifica Git privato (core.longpaths)");
        self.run(self.command(&git, self.stage, &[git.parent().unwrap().to_owned()])?
            .args(["config", "--get", "core.longpaths"]))?;
        self.phase("Installazione dipendenze ComfyUI Easy Install");
        self.run(&mut self.batch(
            self.stage,
            "ComfyUI-Easy-Install.bat",
            &["CEI_WORKER"],
            &[git.parent().unwrap().to_owned()],
        )?)?;
        let output = fs::read_to_string(self.log())?;
        if !output.lines().any(|line| line.trim_start().starts_with("##DONE|"))
            || output.lines().any(|line| line.trim_start().starts_with("##ERR|") || line.trim_start().starts_with("##FATAL|")) {
            return Err("ComfyUI Easy Install non ha confermato il completamento".into());
        }
        let compact = self.stage.join(COMFY_COMPACT_DIR);
        fs::rename(self.stage.join(COMFY_LEGACY_DIR), &compact)?;
        comfy_profile(profile, compact, 8189)
    }

    fn toolkit(&self, profile: &mut Profile) -> Result<(PathBuf, PathBuf)> {
        let git = self.git()?;
        let git_path = [git.parent().unwrap().to_owned()];
        let cwd = self.stage.join("a");
        self.phase("Download del sorgente di AI Toolkit");
        self.run(self.command(&git, self.stage, &git_path)?.args([
            "-c", "core.longpaths=true",
            "clone",
            "--no-checkout",
            "--filter=blob:none",
            "https://github.com/ostris/ai-toolkit.git",
            "a",
        ]))?;
        self.phase("Checkout della revisione AI Toolkit");
        self.run(
            self.command(&git, &cwd, &git_path)?
                .args(["-c", "core.longpaths=true", "checkout", "--detach", "d6a18ad"]),
        )?;
        self.run(self.command(&git, &cwd, &git_path)?.args(["config", "core.longpaths", "true"]))?;
        let (uv, python) = self.python()?;
        let path = [uv.parent().ok_or("Runtime uv non valido")?.to_owned(), git_path[0].clone()];
        self.phase("Preparazione dell’ambiente Python di AI Toolkit");
        self.run(self.command(&uv, &cwd, &path)?
            .args(["--no-config", "venv", "--python"]).arg(&python).arg(".venv"))?;
        self.phase("Installazione di AI Toolkit e delle sue dipendenze");
        self.run(
            self.command(&python, &cwd, &path)?
                .args(["-m", "manager", "install"]),
        )?;
        workspace::restrict_ostris(self.root, &cwd)?;
        profile.args = "-m manager launch --no-browser".into();
        profile.endpoint = "http://127.0.0.1:8675".into();
        Ok((python, cwd))
    }

    fn clm(&self, profile: &mut Profile) -> Result<(PathBuf, PathBuf)> {
        storage::unpack_zip(&self.asset()?, self.stage, self.cancel)?;
        let source = self.stage.join(format!("CLM-{}", self.entry.files[0].name));
        require(&source.join("pyproject.toml"))?;
        let (uv, python) = self.python()?;
        self.phase("Installazione del servizio CLM originale");
        self.run(self.pip(&uv, &python)?.args(["--no-deps"]).arg(&source))?;
        // The upstream projection head stays in its original Python runtime.
        self.run(self.pip(&uv, &python)?.args([
            "numpy", "requests", "torch", "fastapi", "uvicorn", "pyarrow", "huggingface_hub",
        ]))?;
        self.run(self.command(&python, self.stage, &[])?.args(["-m", "clm.server", "--help"]))?;
        self.phase("Preparazione del runtime encoder CLM");
        let engine = peartolauncher::catalog().into_iter().find(|e| e.id == "llama-cpp-cuda-dflash2").ok_or("Manifest llama.cpp assente")?;
        let archive = fetch(self.root, &engine, engine.files.first().ok_or("Archivio llama.cpp assente")?, self.cancel, self.tx)?;
        let folder = self.stage.join("Runtime/Encoder");
        storage::managed_dir(self.root, &folder)?;
        storage::unpack_zip(&archive, &folder, self.cancel)?;
        let executable = crate::find_executable(&folder, |name| name == "llama-server.exe").ok_or("Encoder llama.cpp assente")?;
        let bin = executable.parent().ok_or("Cartella encoder assente")?;
        install_cuda(self.root, &engine, bin, self.cancel, self.tx)?;
        self.run(self.command(&executable, bin, &[bin.to_owned()])?.arg("--version"))?;
        self.phase("Download Qwen3-8B BF16 (16,4 GB)");
        let mut model = self.entry.clone(); model.group = "Modelli".into();
        fetch(self.root, &model, &Resource { name: crate::clm_runtime::MODEL_RELATIVE.into(), url: crate::clm_runtime::MODEL_URL.into(), sha256: crate::clm_runtime::MODEL_SHA.into(), bytes: 0 }, self.cancel, self.tx)?;
        for (name, path) in [("clm-python.txt", &python), ("clm-encoder.txt", &executable)] {
            fs::write(self.stage.join(name), path.strip_prefix(self.stage)?.to_str().ok_or("Percorso runtime CLM non valido")?)?;
        }
        // The same native Rust executable supports a private headless supervisor mode.
        let launcher = self.stage.join("clm-service.exe");
        fs::copy(std::env::current_exe()?, &launcher)?;
        profile.args = "--clm-service".into();
        profile.endpoint = "http://127.0.0.1:8700".into();
        profile.health = "/health".into();
        Ok((launcher, self.stage.to_owned()))
    }

    fn flashvsr(&self, profile: &mut Profile) -> Result<(PathBuf, PathBuf)> {
        let git = self.git()?;
        let cwd = self.stage.join("FlashVSR_plus");
        self.run(self.command(&git, self.stage, &[])?.args([
            "clone",
            "--depth",
            "1",
            "https://github.com/ai-anchorite/FlashVSR_plus.git",
            "FlashVSR_plus",
        ]))?;
        require(&cwd.join("webui.py"))?;
        let (uv, python) = self.python()?;
        self.torch_cuda(&uv, &python)?;
        self.run(self.pip(&uv, &python)?.args([
            "triton-windows==3.5.0.post21",
            "imageio-ffmpeg",
            "https://github.com/woct0rdho/SageAttention/releases/download/v2.2.0-windows.post4/sageattention-2.2.0+cu128torch2.9.0andhigher.post4-cp39-abi3-win_amd64.whl",
        ]))?;
        self.run(
            self.pip(&uv, &python)?
                .arg("-r")
                .arg(cwd.join("requirements.txt")),
        )?;
        // imageio-ffmpeg is an upstream dependency. Copy its packaged executable
        // during installation, not via a proprietary Python launcher at runtime.
        let binaries = python.parent().ok_or("Runtime Python non valido")?
            .join("Lib/site-packages/imageio_ffmpeg/binaries");
        let ffmpeg = bundled_ffmpeg(&binaries)?;
        let bin = cwd.join("bin");
        storage::managed_dir(self.root, &bin)?;
        fs::copy(&ffmpeg, bin.join("ffmpeg.exe"))?;
        self.run(self.command(&bin.join("ffmpeg.exe"), &cwd, &[])?.arg("-version"))?;
        profile.args = "-u webui.py --port 7862".into();
        profile.endpoint = "http://127.0.0.1:7862".into();
        Ok((python, cwd))
    }

    fn kimodo(&self, profile: &mut Profile) -> Result<(PathBuf, PathBuf)> {
        // Restore the pinned dependency preparation from the original PeartoLauncher.
        const VISER_ROOT: &str = "kimodo-viser-7c82ad8f8640bad9dff8ded5c5eee908eeb08f11";
        const SOMA_ROOT: &str = "SOMA-X-01ab5b5c0876058bd27d34b1607d74b2e55e0cf4";
        storage::unpack_zip(&self.asset()?, self.stage, self.cancel)?;
        let original = self.stage.join(format!("kimodo-{}", self.entry.files[0].name));
        require(&original.join("kimodo/demo/__main__.py"))?;
        let source = self.stage.join("k");
        fs::rename(&original, &source)?;
        let (uv, python) = self.python()?;
        let git = self.git()?;
        let (node, npm) = install_node(self.root, self.stage, self.entry, self.cancel, self.tx)?;
        let deps = self.stage.join("b");
        fs::create_dir_all(&deps)?;
        self.phase("Download delle dipendenze Viser e SOMA-X");
        let archive = self.download("kimodo-viser-7c82ad8.zip",
            "https://codeload.github.com/nv-tlabs/kimodo-viser/zip/7c82ad8f8640bad9dff8ded5c5eee908eeb08f11",
            "ac74c6ed35678b78021d79872bcce7bfe9e3d8d33dec1d643bd9deae8b1f56e0")?;
        let ignored = format!("{VISER_ROOT}/docs/source/_static/logo.svg");
        storage::unpack_zip_except_symlink(&archive, &deps, self.cancel, Some(&ignored))?;
        let archive = self.download("kimodo-soma-01ab5b5.zip",
            "https://codeload.github.com/NVlabs/SOMA-X/zip/01ab5b5c0876058bd27d34b1607d74b2e55e0cf4",
            "14f8e85e5d8129ca8980668375a7540d85e9c34b3ccf7ce30f6f3650e1ba3adf")?;
        storage::unpack_zip(&archive, &deps, self.cancel)?;
        let viser = deps.join("v");
        let soma = deps.join("s");
        fs::rename(deps.join(VISER_ROOT), &viser)?;
        fs::rename(deps.join(SOMA_ROOT), &soma)?;
        require(&viser.join("pyproject.toml"))?;
        require(&soma.join("pyproject.toml"))?;
        let client = viser.join("src/viser/client");
        let path = [node.parent().unwrap().to_owned(), git.parent().unwrap().to_owned()];
        self.phase("Compilazione interfaccia Viser");
        self.run(self.command(&node, &client, &path)?.arg(&npm)
            .args(["ci", "--legacy-peer-deps", "--include=optional", "--ignore-scripts", "--no-audit", "--no-fund"]))?;
        // npm ci skips lifecycle scripts intentionally. The locked platform
        // package provides the executable without running those scripts.
        let esbuild = viser_esbuild(&client);
        append_install_log(self.root, &self.entry.id, &format!(
            "[Launcher] Percorso esbuild ({} caratteri UTF-16): {}",
            esbuild.to_string_lossy().encode_utf16().count(), esbuild.display()
        ))?;
        if !esbuild.is_file() {
            return Err(format!("Viser: binario esbuild assente dopo npm ci: {}. Verificare il log npm e l'antivirus.", esbuild.display()).into());
        }
        self.phase("Verifica binario esbuild Windows x64");
        self.run(self.command(&esbuild, &client, &path)?.arg("--version"))?;
        self.run(self.command(&node, &client, &path)?
            .env("ESBUILD_BINARY_PATH", &esbuild)
            .arg("node_modules/vite/bin/vite.js")
            .args(["build", "--base", "./", "--outDir", "build"]))?;
        require(&client.join("build/index.html"))?;
        self.phase("Installazione PyTorch per Kimodo");
        self.run(self.pip(&uv, &python)?.args(["--index-url", "https://download.pytorch.org/whl/cu128", "torch==2.9.1"]))?;
        self.phase("Installazione delle dipendenze Kimodo da sorgenti locali");
        self.run(self.pip(&uv, &python)?
            .env("PATH", workspace::private_path(path.iter().cloned())?)
            .env("SKIP_MOTION_CORRECTION_IN_SETUP", "1")
            .args(["torch==2.9.1", "peft==0.22.0"])
            .arg(&source).arg(&viser).arg(&soma))?;
        let packages = python.parent().ok_or("Runtime Python non valido")?.join("Lib/site-packages");
        require(&packages.join("kimodo/demo/__main__.py"))?;
        require(&packages.join("viser/client/build/index.html"))?;
        // The original compiler-free package disabled the optional postprocessor.
        let ui = packages.join("kimodo/demo/ui.py");
        let content = fs::read_to_string(&ui)?;
        let marker = "initial_value=INIT_POSTPROCESSING,";
        if content.matches(marker).count() != 1 { return Err("Controllo post-elaborazione Kimodo non riconosciuto".into()); }
        fs::write(&ui, content.replace(marker, "initial_value=False,\n                    disabled=True,"))?;
        self.phase("Verifica import e avvio del modulo Kimodo");
        self.run(self.command(&python, self.stage, &path)?.args(["-B", "-m", "kimodo.demo", "--help"]))?;
        fs::remove_dir_all(&deps)?;
        profile.args = "-u -m kimodo.demo".into();
        profile.endpoint = "http://127.0.0.1:7860".into();
        Ok((python, self.stage.to_owned()))
    }

    fn minimax(&self, profile: &mut Profile) -> Result<(PathBuf, PathBuf)> {
        let comfy = peartolauncher::catalog()
            .into_iter()
            .find(|entry| entry.id == "comfyui-portable")
            .ok_or("Manifest ComfyUI Portable mancante")?;
        let archive = fetch(
            self.root,
            &comfy,
            comfy.files.first().ok_or("Archivio ComfyUI mancante")?,
            self.cancel,
            self.tx,
        )?;
        self.phase("Estrazione di ComfyUI per MiniMax H3");
        self.extract_tar(&archive, self.stage)?;
        let cwd = self.stage.join("ComfyUI_windows_portable");
        let app = cwd.join("ComfyUI");
        let script = fs::read_to_string(self.asset()?)?;
        // The upstream batch pauses and returns success even when a model fails.
        let script = script.replace("\r\n", "\n");
        let marker = "goto :fim\n\n\nrem ======================= SUB-ROTINAS";
        if !script.contains(marker) {
            return Err("Versione inattesa dello script MiniMax H3".into());
        }
        let script = script.replacen(
            marker,
            "exit /b !N_FAIL!\n\n\nrem ======================= SUB-ROTINAS",
            1,
        );
        let script = script.replacen(
            "set \"MODELS=%COMFY%\\models\"",
            "set \"MODELS=%AI_LAUNCHER_COMFY_MODELS%\"",
            1,
        );
        let script = script.replace("\npause\n", "\nexit /b 1\n");
        fs::write(
            app.join("install-minimax.bat"),
            script.replace('\n', "\r\n"),
        )?;
        let git = self.git()?;
        let models = self.root.join("Models/ComfyUI");
        storage::managed_dir(self.root, &models)?;
        self.phase("Installazione dei nodi e download dei modelli MiniMax H3");
        self.run(
            self.batch(
                &app,
                "install-minimax.bat",
                &[],
                &[git.parent().unwrap().to_owned()],
            )?
            .env("AI_LAUNCHER_COMFY_MODELS", models),
        )?;
        comfy_profile(profile, cwd, 8190)
    }

    fn extract_tar(&self, archive: &Path, target: &Path) -> Result<()> {
        self.run(
            self.command(&self.system("tar.exe")?, target, &[])?
                .arg("-xf")
                .arg(archive)
                .arg("-C")
                .arg(target),
        )
    }

    fn pinokio(&self, profile: &mut Profile) -> Result<(PathBuf, PathBuf)> {
        // Official standalone Pinokiod web backend, not the Electron desktop app.
        let (node, npm) = install_node(self.root, self.stage, self.entry, self.cancel, self.tx)?;
        fs::write(self.stage.join("package.json"), br#"{"private":true,"dependencies":{"pinokiod":"8.3.7"}}"#)?;
        self.phase("Verifica Node.js 22 x64 (ABI 127)");
        self.run(self.command(&node, self.stage, &[node.parent().unwrap().to_owned()])?
            .args(["-e", "if(process.platform !== 'win32' || process.arch !== 'x64' || process.versions.modules !== '127') throw new Error('ABI Node.js Pinokio non compatibile'); console.log(process.version, process.arch, process.versions.modules)"]))?;
        self.phase("Installazione backend web Pinokiod 8.3.7");
        self.run(self.command(&node, self.stage, &[node.parent().unwrap().to_owned()])?
            // package.json already pins Pinokiod. Do not rewrite it or the
            // lockfile: npm 10's Arborist saveIdealTree can fail on edge.spec.
            // Keep peer dependencies and lifecycle scripts enabled for native PTY.
            .arg(npm).args(["install", "--global=false", "--no-save", "--package-lock=false", "--no-audit", "--no-fund", "--registry=https://registry.npmjs.org"])
            .env("npm_config_userconfig", self.stage.join(".npmrc"))
            .env("npm_config_globalconfig", self.stage.join(".npmrc-global"))
            .env_remove("npm_config_prefix"))?;
        let backend = self.stage.join("node_modules/pinokiod");
        let manifest: serde_json::Value = serde_json::from_slice(&fs::read(backend.join("package.json"))?)?;
        if manifest["name"].as_str() != Some("pinokiod") || manifest["version"].as_str() != Some("8.3.7") {
            return Err("Versione Pinokiod inattesa".into());
        }
        require(&backend.join("script/index.js"))?;
        // Resolve from the backend itself, including nested npm dependencies.
        // A successful npm exit alone does not prove the native module loads.
        self.phase("Verifica caricamento modulo nativo node-pty");
        self.run(self.command(&node, &backend, &[node.parent().unwrap().to_owned()])?
            .args(["-e", "const pty = require('@homebridge/node-pty-prebuilt-multiarch'); if(typeof pty.spawn !== 'function') throw new Error('Modulo node-pty incompleto'); console.log('node-pty OK')"]))?;
        workspace::restrict_pinokio(self.root, self.stage)?;
        profile.args = "node_modules/pinokiod/script/index.js".into();
        profile.endpoint = "http://127.0.0.1:42000".into();
        Ok((node, self.stage.to_owned()))
    }

    fn remotion(&self, profile: &mut Profile) -> Result<(PathBuf, PathBuf)> {
        let (node, npm) = install_node(self.root, self.stage, self.entry, self.cancel, self.tx)?;
        fs::write(self.stage.join("package.json"), br#"{"private":true,"dependencies":{"@remotion/cli":"4.0.545","remotion":"4.0.545","react":"19.2.0","react-dom":"19.2.0"}}"#)?;
        self.phase("Installazione di Remotion Studio");
        self.run(
            self.command(&node, self.stage, &[node.parent().unwrap().to_owned()])?
                .arg(npm)
                .args([
                    "install",
                    "--no-audit",
                    "--no-fund",
                    "--registry=https://registry.npmjs.org",
                ])
                .env("npm_config_userconfig", self.stage.join(".npmrc"))
                .env("npm_config_globalconfig", self.stage.join(".npmrc-global"))
                .env("npm_config_prefix", self.stage),
        )?;
        let script = npm_program(self.stage, "@remotion/cli", "4.0.545", "remotion")?;
        fs::write(
            self.stage.join("video.jsx"),
            include_bytes!("recipes/remotion.jsx"),
        )?;
        profile.args = format!(
            r#""{}" studio video.jsx --port=3002 --no-open"#,
            script.strip_prefix(self.stage)?.display()
        );
        profile.endpoint = "http://127.0.0.1:3002".into();
        Ok((node, self.stage.to_owned()))
    }

    fn rea(&self, profile: &mut Profile) -> Result<(PathBuf, PathBuf)> {
        let (node, script) = install_npm(
            self.root,
            self.stage,
            self.entry,
            ("rea-agents", "6.10.1", "rea"),
            self.cancel,
            self.tx,
        )?;
        profile.args = format!(r#""{}" setup"#, script.strip_prefix(self.stage)?.display());
        profile.terminal = true;
        profile.conpty = true;
        Ok((node, self.stage.to_owned()))
    }
}

fn viser_esbuild(client: &Path) -> PathBuf {
    client.join("node_modules/@esbuild/win32-x64/esbuild.exe")
}

fn require(path: &Path) -> Result<()> {
    if !path.is_file() {
        return Err(format!("File atteso assente: {}", path.display()).into());
    }
    Ok(())
}

fn comfy_profile(profile: &mut Profile, cwd: PathBuf, port: u16) -> Result<(PathBuf, PathBuf)> {
    let python = cwd.join("python_embeded/python.exe");
    require(&python)?;
    require(&cwd.join("ComfyUI/main.py"))?;
    profile.args = format!(
        r#"-s ComfyUI\main.py --windows-standalone-build --disable-auto-launch --listen 127.0.0.1 --port {port}"#
    );
    profile.endpoint = format!("http://127.0.0.1:{port}");
    profile.health = "/system_stats".into();
    Ok((python, cwd))
}

// Resolve only the Windows binary shipped by the app's own imageio-ffmpeg wheel.
fn bundled_ffmpeg(dir: &Path) -> Result<PathBuf> {
    let mut candidates = Vec::new();
    for item in fs::read_dir(dir)? {
        let item = item?;
        let name = item.file_name().to_string_lossy().to_ascii_lowercase();
        if item.file_type()?.is_file() && name.starts_with("ffmpeg-") && name.ends_with(".exe") {
            candidates.push(item.path());
        }
    }
    if candidates.len() != 1 {
        return Err("Pacchetto FFmpeg Windows assente o ambiguo".into());
    }
    Ok(candidates.remove(0))
}

#[cfg(test)]
#[test]
fn ffmpeg_selection_is_unambiguous() {
    let dir = std::env::temp_dir().join(format!("peartolauncher-ffmpeg-test-{}-{}", std::process::id(), SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos()));
    fs::create_dir(&dir).unwrap();
    let result = (|| {
        assert!(bundled_ffmpeg(&dir).is_err());
        fs::write(dir.join("README.txt"), b"test").unwrap();
        let exe = dir.join("ffmpeg-win-x86_64-v7.exe");
        fs::write(&exe, b"test").unwrap();
        assert_eq!(bundled_ffmpeg(&dir).unwrap(), exe);
        fs::write(dir.join("ffmpeg-other.exe"), b"test").unwrap();
        assert!(bundled_ffmpeg(&dir).is_err());
    })();
    fs::remove_dir_all(dir).unwrap();
    result
}

#[cfg(test)]
#[test]
fn viser_esbuild_uses_local_x64_binary() {
    let client = PathBuf::from(r"C:\AI\Data\.k-1-2\b\v\src\viser\client");
    assert_eq!(viser_esbuild(&client), client.join("node_modules/@esbuild/win32-x64/esbuild.exe"));
    let old = PathBuf::from(r"C:\AI\Data\Apps\kimodo\.install-38460-1795536910541624100\BuildDependencies\kimodo-viser-7c82ad8f8640bad9dff8ded5c5eee908eeb08f11\src\viser\client");
    assert!(viser_esbuild(&old).to_string_lossy().len() > viser_esbuild(&client).to_string_lossy().len() + 80);
}
