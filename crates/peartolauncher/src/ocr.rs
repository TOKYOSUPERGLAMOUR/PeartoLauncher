use crate::{installer, storage, workspace};
use peartolauncher::Entry;
use std::{
    fs::{self, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    os::windows::process::CommandExt,
    sync::{Arc, atomic::{AtomicBool, Ordering}, mpsc::{self, Receiver, Sender}},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
pub const ID: &str = "minicpm-ocr";
pub const ENDPOINT: &str = "http://127.0.0.1:8082";
pub const LOG: &str = "minicpm-ocr-conversione.log";
pub const SERVER_ARGS: &str =
    "--host 127.0.0.1 --port 8082 --n-gpu-layers 99 --flash-attn on --ctx-size 8192 --parallel 1 --alias minicpm-ocr --jinja --reasoning off";
const PROJECTOR: &str = "mmproj-model-f16-4x-gguf";

#[derive(Clone, Copy)]
pub struct Variant {
    pub name: &'static str,
    model: &'static str,
    draft: &'static str,
}

const DEFAULT_VARIANT: Variant =
    Variant { name: "Q8_0", model: "minicpm-ocr-1-0-q8-0-gguf", draft: "dspark-minicpm-ocr-1-0-q8-0-gguf" };
pub const DEFAULT_SELECTION: (Variant, bool) = (DEFAULT_VARIANT, true);

pub const VARIANTS: &[Variant] = &[
    Variant { name: "Q4_K_M", model: "minicpm-ocr-1-0-q4-k-m-gguf", draft: "dspark-minicpm-ocr-1-0-q4-k-m-gguf" },
    Variant { name: "Q5_K_M", model: "minicpm-ocr-1-0-q5-k-m-gguf", draft: "dspark-minicpm-ocr-1-0-q5-k-m-gguf" },
    Variant { name: "Q6_K", model: "minicpm-ocr-1-0-q6-k-gguf", draft: "dspark-minicpm-ocr-1-0-q6-k-gguf" },
    DEFAULT_VARIANT,
    Variant { name: "F16", model: "minicpm-ocr-1-0-f16-gguf", draft: "dspark-minicpm-ocr-1-0-f16-gguf" },
];

impl Variant {
    pub fn for_config(config: &peartolauncher::Config) -> Self {
        VARIANTS.iter().find(|v| v.name == config.ocr_variant)
            .copied().unwrap_or(DEFAULT_VARIANT)
    }

    pub fn files(self, use_dspark: bool) -> impl Iterator<Item = (&'static str, &'static str)> {
        [("--model", self.model), ("--mmproj", PROJECTOR)].into_iter()
            .chain(use_dspark.then_some(("--model-draft", self.draft)))
    }
}

pub fn variant_file(id: &str) -> bool {
    id == PROJECTOR || VARIANTS.iter().any(|variant| variant.model == id || variant.draft == id)
}

pub fn server_args(paths: &[(&str, PathBuf)]) -> String {
    let mut args = SERVER_ARGS.to_owned();
    for (flag, path) in paths {
        args.push_str(&format!(" {flag} \"{}\"", path.display()));
        if *flag == "--model-draft" {
            args.push_str(" --gpu-layers-draft 99 --spec-type draft-dspark --spec-draft-n-max 15");
        }
    }
    args
}

#[cfg(test)]
#[test]
fn ocr_variants_use_the_matching_verified_files() {
    let config: peartolauncher::Config = serde_json::from_str("{}").unwrap();
    assert_eq!(Variant::for_config(&config).name, "Q8_0");
    assert!(!config.ocr_no_dspark);
    let entries = peartolauncher::catalog();
    for variant in VARIANTS {
        for use_dspark in [false, true] {
            let paths: Vec<_> = variant.files(use_dspark).map(|(flag, id)| {
                let entry = entries.iter().find(|entry| entry.id == id).unwrap();
                let [file] = entry.files.as_slice() else { panic!("file OCR non univoco: {id}") };
                assert!(file.bytes > 0 && file.sha256.len() == 64);
                if flag == "--mmproj" { assert_eq!(file.name, "mmproj-model-f16-4x.gguf"); }
                else { assert!(file.name.ends_with(&format!("-{}.gguf", variant.name))); }
                (flag, PathBuf::from(&file.name))
            }).collect();
            assert_eq!(paths.len(), if use_dspark { 3 } else { 2 });
            let args = server_args(&paths);
            assert!(args.contains("--host 127.0.0.1"));
            assert_eq!(args.contains("--spec-type draft-dspark"), use_dspark);
            assert_eq!(args.contains("--model-draft"), use_dspark);
        }
    }
}
const SDK: &str = "Apps/minicpm-ocr/Versions/ocr-sdk-1.0.5";
const CLI: &str = "from minicpmvocr.cli import main; raise SystemExit(main())";
const LAYOUT_DIR: &str = "PP-DocLayoutV3_infer";
const LAYOUT_URL: &str = "https://paddle-model-ecology.bj.bcebos.com/paddlex/official_inference_model/paddle3.0.0/PP-DocLayoutV3_infer.tar";
const LAYOUT_SHA256: &str = "98b9bac88c80f6bc0fda7e0bfc2cae180020371c0b2edbb1eb498a70ace751b1";
// Reuse the pinned SDK's checked extraction and installation marker.
const INSTALL_LAYOUT: &str = r#"
from pathlib import Path
import os
import shutil
import sys
from minicpmvocr.layouts import download

archive, layout = map(Path, sys.argv[1:])

def use_verified_archive(target, url, sha256, display):
    try:
        os.link(archive, target)
    except OSError:
        shutil.copyfile(archive, target)
    return sha256

download._download_archive = use_verified_archive
download.ensure_layout_model(layout)
"#;

#[derive(Default)]
pub struct Panel {
    pub input: Option<PathBuf>,
    pub result: Option<Exports>,
    pub task: Option<Task>,
    pub status: String,
}

pub struct Exports {
    pub markdown: PathBuf,
    pub json: PathBuf,
    pub pages: u64,
}

pub enum Event {
    Phase(&'static str),
    Consumed(Vec<PathBuf>),
    Done(std::result::Result<Exports, String>),
}

pub struct Task {
    pub rx: Receiver<Event>,
    pub cancel: Arc<AtomicBool>,
}

impl Drop for Task {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

pub fn valid_input(path: &Path) -> bool {
    path.is_file() && path.extension().and_then(|s| s.to_str()).is_some_and(|ext| {
        matches!(ext.to_ascii_lowercase().as_str(), "pdf" | "png" | "jpg" | "jpeg")
    })
}

pub fn start(root: PathBuf, entry: Entry, input: PathBuf) -> std::io::Result<Task> {
    let (tx, rx) = mpsc::channel();
    let cancel = Arc::new(AtomicBool::new(false));
    let worker_cancel = cancel.clone();
    std::thread::Builder::new().name("minicpm-ocr".into()).spawn(move || {
        let result = convert(&root, &entry, &input, &worker_cancel, &tx)
            .map_err(|error| error.to_string());
        let _ = tx.send(Event::Done(result));
    })?;
    Ok(Task { rx, cancel })
}

fn ensure_sdk(root: &Path, entry: &Entry, stamp: u128, cancel: &Arc<AtomicBool>, tx: &Sender<Event>) -> Result<PathBuf> {
    let sdk = root.join(SDK);
    storage::managed_dir(root, sdk.parent().unwrap())?;
    let python = sdk.join("p/python.exe");
    if python.is_file() {
        return Ok(python);
    }
    let _ = tx.send(Event::Phase("Installazione del componente documenti…"));
    let stage = root.join(format!(".ocr-{stamp:x}"));
    fs::create_dir(&stage)?;
    let (setup_tx, setup_rx) = mpsc::channel();
    let result = installer::install_ocr_sdk(root, &stage, entry, cancel, &setup_tx)
        .and_then(|()| Ok(fs::rename(&stage, &sdk)?));
    if result.is_err() {
        let _ = fs::remove_dir_all(&stage);
    }
    result?;
    let downloads = setup_rx.try_iter().filter_map(|event| match event {
        storage::Event::InstallerDownload(path) => Some(path),
        _ => None,
    }).collect();
    let _ = tx.send(Event::Consumed(downloads));
    Ok(python)
}

fn convert(root: &Path, entry: &Entry, input: &Path, cancel: &Arc<AtomicBool>, tx: &Sender<Event>) -> Result<Exports> {
    if !valid_input(input) {
        return Err("Scegli un documento PDF o un’immagine PNG, JPG o JPEG.".into());
    }
    let stamp = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
    let python = ensure_sdk(root, entry, stamp, cancel, tx)?;
    if cancel.load(Ordering::Relaxed) {
        return Err("Conversione annullata.".into());
    }
    let work = root.join("Temp/minicpm-ocr").join(format!("{stamp:x}"));
    storage::managed_dir(root, work.parent().unwrap())?;
    fs::create_dir(&work)?;
    let result = convert_in(root, &python, input, &work, stamp, cancel, tx);
    let _ = fs::remove_dir_all(&work);
    result
}

fn layout_ready(path: &Path) -> bool {
    !path.join(".minicpmvocr-installing").exists()
        && ["inference.pdiparams", "inference.json", "inference.yml"].into_iter()
            .all(|name| path.join(name).metadata().is_ok_and(|m| m.is_file() && m.len() > 0))
}

fn ensure_layout(root: &Path, python: &Path, assets: &Path, cancel: &Arc<AtomicBool>, tx: &Sender<Event>, mut log: &fs::File) -> Result<PathBuf> {
    let layout = assets.join(LAYOUT_DIR);
    storage::managed_dir(root, &layout)?;
    let archive = assets.join(format!("{LAYOUT_DIR}.tar"));
    if layout_ready(&layout) {
        remove_layout_archive(&archive, log);
        return Ok(layout);
    }
    if !archive.is_file() || !storage::hash_file(&archive).is_ok_and(|hash| hash == LAYOUT_SHA256) {
        let request = storage::Download {
            label: LAYOUT_DIR.into(),
            root: root.to_owned(),
            path: archive.clone(),
            url: LAYOUT_URL.into(),
            sha256: LAYOUT_SHA256.into(),
            cancel: cancel.clone(),
        };
        let (download_tx, _download_rx) = mpsc::channel();
        let _ = tx.send(Event::Phase("Scaricamento del modello di impaginazione…"));
        for attempt in 1..=4 {
            match storage::transfer_with_timeout(&request, &download_tx, Duration::from_secs(120)) {
                Ok(()) => break,
                Err(error) => {
                    let _ = writeln!(log, "PP-DocLayoutV3: tentativo {attempt}/4: {error}");
                    if cancel.load(Ordering::Relaxed) {
                        return Err("Conversione annullata.".into());
                    }
                    if attempt == 4 {
                        return Err("Download del modello di impaginazione interrotto. Premi Converti per riprovare.".into());
                    }
                    let _ = tx.send(Event::Phase("Connessione interrotta. Ripresa del download…"));
                    std::thread::sleep(Duration::from_secs(attempt));
                }
            }
        }
    }
    if cancel.load(Ordering::Relaxed) {
        return Err("Conversione annullata.".into());
    }
    let _ = tx.send(Event::Phase("Installazione del modello di impaginazione…"));
    let mut command = Command::new(python);
    command.current_dir(assets).envs(workspace::app_environment(root, ID)?)
        .stdin(Stdio::null()).stdout(log.try_clone()?).stderr(log.try_clone()?)
        .creation_flags(CREATE_NO_WINDOW)
        .args(["-I", "-X", "utf8", "-u", "-c", INSTALL_LAYOUT]).arg(&archive).arg(&layout);
    workspace::run_setup(&mut command, cancel).map_err(|error| {
        let _ = writeln!(log, "PP-DocLayoutV3: {error}");
        std::io::Error::other(if cancel.load(Ordering::Relaxed) {
            "Conversione annullata.".into()
        } else { format!("Preparazione del modello di impaginazione non riuscita. Consulta {LOG}.") })
    })?;
    if !layout_ready(&layout) {
        return Err(format!("Modello di impaginazione incompleto. Consulta {LOG}.").into());
    }
    remove_layout_archive(&archive, log);
    Ok(layout)
}

fn remove_layout_archive(archive: &Path, mut log: &fs::File) {
    if let Err(error) = fs::remove_file(archive)
        && error.kind() != std::io::ErrorKind::NotFound
    {
        let _ = writeln!(log, "PP-DocLayoutV3: archivio temporaneo non rimosso: {error}");
    }
}

fn convert_in(root: &Path, python: &Path, input: &Path, work: &Path, stamp: u128, cancel: &Arc<AtomicBool>, tx: &Sender<Event>) -> Result<Exports> {
    let assets = root.join("Cache/minicpm-ocr/Documenti");
    storage::managed_dir(root, &assets)?;
    let outputs = storage::app_output_dir(root, ID);
    storage::managed_dir(root, &outputs)?;
    let name = input.file_stem().and_then(|stem| stem.to_str())
        .filter(|stem| peartolauncher::safe_relative(stem).is_some())
        .unwrap_or("Documento");
    let names = (format!("{name}.md"), format!("{name}.json"));
    let stage = work.join("export");
    fs::create_dir(&stage)?;
    let log = OpenOptions::new().create(true).truncate(true).write(true).open(root.join("Logs").join(LOG))?;
    let layout = ensure_layout(root, python, &assets, cancel, tx, &log)?;
    let _ = tx.send(Event::Phase("Conversione in corso…"));
    let mut command = Command::new(python);
    command.current_dir(&assets).envs(workspace::app_environment(root, ID)?)
        .env("PATH", workspace::private_path([])?)
        .env("NO_PROXY", "127.0.0.1,localhost")
        .env("OCR_ASSETS_DIR", &assets)
        .env("OCR_RUN_ROOT", work.join("runs"))
        .env("PADDLE_PDX_DISABLE_MODEL_SOURCE_CHECK", "True")
        .env_remove("OCR_LAYOUT_MODEL_DIR").env_remove("OCR_UPRIGHT_DIR")
        .env_remove("OCR_LAYOUT_PROVIDER").env_remove("OCR_API_KEY")
        .stdin(Stdio::null()).stdout(log.try_clone()?).stderr(log)
        .creation_flags(CREATE_NO_WINDOW)
        .args(["-I", "-X", "utf8", "-u", "-c", CLI, "parse", "--backend", "llamacpp", "--device", "cpu",
            "--server-url", ENDPOINT, "--model", ID, "--workers", "1",
            "--set", "pipeline.page_workers=1", "--set", "engine.max_model_len=8192",
            "--set", "upright.enabled=false", "--layout-model"])
        .arg(layout).arg("--input").arg(input)
        .arg("--output").arg(stage.join(&names.0)).arg("--json").arg(stage.join(&names.1));
    if workspace::run_setup(&mut command, cancel).is_err() {
        return Err(if cancel.load(Ordering::Relaxed) {
            "Conversione annullata.".into()
        } else {
            format!("Conversione non riuscita. Consulta {LOG}.").into()
        });
    }
    let json: serde_json::Value = serde_json::from_reader(fs::File::open(stage.join(&names.1))?)?;
    let pages = json["pages_done"].as_u64().unwrap_or(0);
    if pages == 0 || json["status"] != "Success" || !stage.join(&names.0).is_file() {
        return Err(format!("Conversione incompleta. Consulta {LOG}.").into());
    }
    if cancel.load(Ordering::Relaxed) {
        return Err("Conversione annullata.".into());
    }
    let published = outputs.join(format!("Documento-{stamp:x}"));
    fs::rename(stage, &published)?;
    Ok(Exports { markdown: published.join(names.0), json: published.join(names.1), pages })
}
