use peartolauncher::{Config, Entry, Resource, safe_relative, web_url};
use reqwest::{blocking::Client, header};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    os::windows::fs::MetadataExt,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::Duration,
};

pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
pub const DIRS: &[&str] = &[
    "Apps",
    "Models",
    "Downloads",
    "Cache",
    "Temp",
    "Config",
    "Logs",
    "Backups",
    "WebView2",
    "Artwork",
    "Output",
];
pub const WORKFLOWS: &[(&str, &str)] = &[
    ("MiniMax H3 Easy", "1.MiniMax_H3_Easy.json"),
    (
        "Pixal3D + TRELLIS.2",
        "3d_pixal3d_trellis2_image_to_model.json",
    ),
    ("MiniMax Music", "audio_minimax_music_3.json"),
    ("Qwen Image — Edit", "image_qwen_image_2_1_image_edit.json"),
    ("Qwen Image — T2I", "image_qwen_image_2_1_t2i.json"),
    ("Qwen Image — UC", "Qwen_Image_Edit_UC_T2I.json"),
];

pub fn workflow_models(index: usize) -> Option<(&'static str, &'static [usize])> {
    match index {
        0 => Some(("minimax-h3-easy", &[])),
        1 => Some(("pixal3d-trellis-2", &[])),
        3 => Some(("qwen-image-2-1-pack", &[0, 1, 2, 3])),
        4 => Some(("qwen-image-2-1-pack", &[0, 1, 2, 5])),
        5 => Some(("qwen-image-2-1-pack", &[0, 1, 2, 3, 4, 5])),
        _ => None,
    }
}

pub fn setup(root: &Path) -> io::Result<()> {
    for dir in DIRS {
        managed_dir(root, &root.join(dir))?;
    }
    Ok(())
}

// ComfyUI keeps renders in its persistent app state, not the shared Output tree.
const COMFY_OUTPUT_APPS: &[&str] = &["comfyui-easy-install", "comfyui-portable", "minimax-h3-synctile"];

pub fn app_output_dir(root: &Path, id: &str) -> PathBuf {
    if COMFY_OUTPUT_APPS.contains(&id) {
        root.join("Apps").join(id).join("State/Output")
    } else {
        root.join("Output").join(id)
    }
}

// Run only with the workspace lock held. Move old renders without overwriting
// any existing outputs; a second legacy tree is archived in persistent state.
// Never recursively delete or traverse a legacy junction.
pub fn migrate_comfy_outputs(root: &Path) -> io::Result<()> {
    let parent = root.join("Output");
    for &id in COMFY_OUTPUT_APPS {
        let old = parent.join(id);
        let meta = match fs::symlink_metadata(&old) {
            Ok(meta) => meta,
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e),
        };
        managed_dir(root, &parent)?;
        if !meta.is_dir() || meta.file_attributes() & 0x400 != 0 {
            return Err(io::Error::other("Cartella output precedente non valida"));
        }
        let target = app_output_dir(root,id);
        let state = target.parent().ok_or_else(|| io::Error::other("Percorso output non valido"))?;
        managed_dir(root,state)?;
        let occupied = match fs::symlink_metadata(&target) {
            Ok(_) => true,
            Err(e) if e.kind()==io::ErrorKind::NotFound => false,
            Err(e) => return Err(e),
        };
        let dest = if occupied {
            let mut i=1usize;
            loop {
                let candidate=state.join(format!("Output-legacy-{i}"));
                match fs::symlink_metadata(&candidate) {
                    Ok(_) => i+=1,
                    Err(e) if e.kind()==io::ErrorKind::NotFound => break candidate,
                    Err(e) => return Err(e),
                }
            }
        } else { target.clone() };
        fs::rename(&old,&dest)?;
    }
    Ok(())
}

#[cfg(test)]
#[test]
fn comfy_output_migration_preserves_renders_and_does_not_recreate_old_folder() {
    let root=std::env::temp_dir().join(format!("nexus-comfy-output-{}-{}",std::process::id(),std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
    fs::create_dir(&root).unwrap();
    setup(&root).unwrap();
    for &id in COMFY_OUTPUT_APPS {
        let old=root.join("Output").join(id);
        managed_dir(&root,&old).unwrap();
        fs::write(old.join("render.png"),b"original").unwrap();
    }
    migrate_comfy_outputs(&root).unwrap();
    for &id in COMFY_OUTPUT_APPS {
        let dest=app_output_dir(&root,id);
        assert_eq!(fs::read(dest.join("render.png")).unwrap(),b"original");
        assert!(!root.join("Output").join(id).exists());
    }
    let id=COMFY_OUTPUT_APPS[0];
    let old=root.join("Output").join(id);
    managed_dir(&root,&old).unwrap();
    fs::write(old.join("render.png"),b"different").unwrap();
    migrate_comfy_outputs(&root).unwrap();
    assert_eq!(fs::read(app_output_dir(&root,id).join("render.png")).unwrap(),b"original");
    assert_eq!(fs::read(app_output_dir(&root,id).with_file_name("Output-legacy-1").join("render.png")).unwrap(),b"different");
    assert!(!old.exists());
    migrate_comfy_outputs(&root).unwrap();
    fs::remove_dir_all(root).unwrap();
}

/// A regular file inside Artwork; never follow a junction or symlink.
fn regular_art_file(path: &Path) -> io::Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(meta) => Ok(meta.is_file() && meta.file_attributes() & 0x400 == 0),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

/// Convert a user-customized legacy image without deleting its original.
fn custom_legacy_art(artwork: &Path, canonical: &str) -> Option<Vec<u8>> {
    for &(old, new, stock_hash) in super::artwork::LEGACY {
        if new != canonical { continue; }
        let path = artwork.join(old);
        if !regular_art_file(&path).ok()? { continue; }
        if hash_file(&path).ok()?.as_str() == stock_hash { continue; }
        let Ok(bytes) = fs::read(&path) else { continue; };
        let Ok(decoded) = image::load_from_memory(&bytes) else { continue; };
        let mut encoded = std::io::Cursor::new(Vec::new());
        if image::DynamicImage::ImageRgba8(decoded.into_rgba8())
            .write_to(&mut encoded, image::ImageFormat::WebP).is_ok() {
            return Some(encoded.into_inner());
        }
    }
    None
}

fn prune_legacy_artwork(artwork: &Path, legacy: &[(&str, &str, &str)]) -> io::Result<()> {
    for &(old, new, stock_hash) in legacy {
        let old_path = artwork.join(old);
        let new_path = artwork.join(new);
        if regular_art_file(&old_path)? && regular_art_file(&new_path)?
            && hash_file(&old_path)?.as_str() == stock_hash {
            fs::remove_file(old_path)?;
        }
    }
    Ok(())
}

/// Seed only canonical WebP files and remove obsolete, byte-identical stock copies.
/// Customized artwork and unrelated workspace files are never deleted.
pub fn seed_artwork(root: &Path) -> io::Result<usize> {
    let artwork = root.join("Artwork");
    managed_dir(root, &artwork)?;
    let mut created = 0;
    for &(filename, bytes) in super::artwork::FILES {
        let dest = artwork.join(filename);
        if fs::symlink_metadata(&dest).is_ok() {
            if !regular_art_file(&dest)? {
                return Err(io::Error::other(format!("Asset non valido: {}", dest.display())));
            }
            continue;
        }
        let customized = custom_legacy_art(&artwork, filename);
        let payload = customized.as_deref().unwrap_or(bytes);
        match OpenOptions::new().write(true).create_new(true).open(&dest) {
            Ok(mut file) => {
                if let Err(error) = file.write_all(payload).and_then(|_| file.sync_all()) {
                    drop(file);
                    let _ = fs::remove_file(&dest);
                    return Err(error);
                }
                created += 1;
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
    }
    prune_legacy_artwork(&artwork, super::artwork::LEGACY)?;
    Ok(created)
}

pub fn seed_workflows(root: &Path) -> io::Result<()> {
    let workflows = root.join("Config/Workflows");
    managed_dir(root, &workflows)?;
    let bundled = [
        include_bytes!("../workflows/1.MiniMax_H3_Easy.json").as_slice(),
        include_bytes!("../workflows/3d_pixal3d_trellis2_image_to_model.json"),
        include_bytes!("../workflows/audio_minimax_music_3.json"),
        include_bytes!("../workflows/image_qwen_image_2_1_image_edit.json"),
        include_bytes!("../workflows/image_qwen_image_2_1_t2i.json"),
        include_bytes!("../workflows/Qwen_Image_Edit_UC_T2I.json"),
    ];
    for ((_, name), graph) in WORKFLOWS.iter().zip(bundled) {
        let path = workflows.join(name);
        if !path.exists() {
            let pending = path.with_extension("bundled.tmp");
            fs::write(&pending, graph)?;
            fs::rename(pending, path)?;
        }
    }
    Ok(())
}

pub fn managed_dir(root: &Path, path: &Path) -> io::Result<()> {
    checked_dir(root, path, true)
}

fn checked_dir(root: &Path, path: &Path, create: bool) -> io::Result<()> {
    let relative = path.strip_prefix(root).map_err(io::Error::other)?;
    let mut current = root.to_owned();
    let parts = std::iter::once(std::path::Component::CurDir).chain(relative.components());
    for part in parts {
        match part {
            std::path::Component::CurDir => {}
            std::path::Component::Normal(name) => current.push(name),
            _ => return Err(io::Error::other("Percorso esterno a Data")),
        }
        if create && !current.exists() {
            match fs::create_dir(&current) {
                Ok(()) => {}
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error),
            }
        }
        let metadata = fs::symlink_metadata(&current)?;
        if !metadata.is_dir() || metadata.file_attributes() & 0x400 != 0 {
            return Err(io::Error::other(format!(
                "Directory gestita non valida: {}",
                current.display()
            )));
        }
    }
    Ok(())
}

pub fn write_config(path: &Path, config: &Config) -> Result<()> {
    write_json(path, config)
}

pub(crate) fn write_json(path: &Path, value: &impl Serialize) -> Result<()> {
    let pending = path.with_extension("tmp");
    let mut temporary = File::create(&pending)?;
    temporary.write_all(&serde_json::to_vec_pretty(value)?)?;
    temporary.sync_all()?;
    drop(temporary);
    fs::rename(pending, path)?;
    Ok(())
}

pub fn read_config(path: &Path) -> Result<Config> {
    let mut config: Config = serde_json::from_slice(&fs::read(path)?)?;
    // Retired managed runtime: do not expose its old profile or delete its data.
    config.profiles.remove("codex-openai");
    Ok(config)
}

pub fn import_workflows(root: &Path, bundle: &Path) -> Result<usize> {
    let mut zip = zip::ZipArchive::new(File::open(bundle)?)?;
    let dest = root.join("Config/Workflows");
    managed_dir(root, &dest)?;
    let mut imported = 0;
    for (_, name) in WORKFLOWS {
        let current_member = format!("PeartoLauncher - Asset e workflow/Workflow JSON/{name}");
        // Accept the original external workflow archive as well.
        let member = if zip.file_names().any(|entry| {
            entry.is_ok_and(|name| name.as_ref() == current_member.as_str())
        }) {
            current_member
        } else {
            format!("AI Launcher - Asset e workflow/Workflow JSON/{name}")
        };
        if let Ok(entry) = zip.by_name(&member) {
            if entry.size() > 2_000_000 {
                return Err("Workflow troppo grande".into());
            }
            let mut bytes = Vec::new();
            entry.take(2_000_001).read_to_end(&mut bytes)?;
            let graph: serde_json::Value = serde_json::from_slice(&bytes)?;
            if !graph.get("nodes").is_some_and(|nodes| nodes.is_array()) {
                return Err(format!("Workflow non valido: {name}").into());
            }
            let target = dest.join(name);
            let pending = target.with_extension("tmp");
            fs::write(&pending, bytes)?;
            fs::rename(pending, target)?;
            imported += 1;
        }
    }
    if imported == 0 {
        return Err("Nessun workflow riconosciuto nello ZIP".into());
    }
    Ok(imported)
}

pub fn destination(root: &Path, entry: &Entry, resource: &Resource) -> Option<PathBuf> {
    let folder = match entry.group.as_str() {
        "Modelli" => root.join("Models"),
        "ComfyUI" => root.join("Models/ComfyUI"),
        "Pinokio" => root.join("Models").join(&entry.id),
        _ => root.join("Downloads").join(&entry.id),
    };
    Some(folder.join(safe_relative(&resource.name)?))
}

#[derive(Clone)]
pub struct Download {
    pub label: String,
    pub root: PathBuf,
    pub path: PathBuf,
    pub url: String,
    pub sha256: String,
    pub cancel: Arc<AtomicBool>,
}

pub enum Event {
    Progress(u64, Option<u64>),
    Phase(&'static str),
    InstallerDownload(PathBuf),
    Done(std::result::Result<Option<peartolauncher::Profile>, String>),
}

pub fn remove_installer_download(root: &Path, path: &Path) -> io::Result<()> {
    let downloads = root.join("Downloads");
    let relative = path.strip_prefix(&downloads).map_err(io::Error::other)?;
    if relative.components().count() < 2
        || !relative.components().all(|part| matches!(part, std::path::Component::Normal(_)))
    {
        return Err(io::Error::other("Percorso di download non valido"));
    }
    let parent = path.parent().ok_or_else(|| io::Error::other("Cartella di download mancante"))?;
    let metadata = match checked_dir(root, parent, false).and_then(|()| fs::symlink_metadata(path)) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    };
    if !metadata.is_file() || metadata.file_attributes() & 0x400 != 0 {
        return Err(io::Error::other("Il download non è un file gestito"));
    }
    fs::remove_file(path)
}

pub fn prune_empty_download_dirs(root: &Path) -> io::Result<()> {
    fn prune(dir: &Path) -> io::Result<()> {
        for child in fs::read_dir(dir)? {
            let path = child?.path();
            let metadata = fs::symlink_metadata(&path)?;
            if metadata.is_dir() && metadata.file_attributes() & 0x400 == 0 {
                prune(&path)?;
                match fs::remove_dir(path) {
                    Ok(()) => {}
                    Err(error) if matches!(error.kind(), io::ErrorKind::DirectoryNotEmpty | io::ErrorKind::NotFound) => {}
                    Err(error) => return Err(error),
                }
            }
        }
        Ok(())
    }
    let downloads = root.join("Downloads");
    match checked_dir(root, &downloads, false) {
        Ok(()) => prune(&downloads),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

#[derive(Serialize, Deserialize)]
struct Partial {
    url: String,
    etag: String,
}

pub fn start(job: Download) -> mpsc::Receiver<Event> {
    let (tx, rx) = mpsc::channel();
    let failure_tx = tx.clone();
    if let Err(error) = std::thread::Builder::new().name("launcher-download".into()).spawn(move || {
        let result = transfer(&job, &tx)
            .map(|()| None)
            .map_err(|e| e.to_string());
        let _ = tx.send(Event::Done(result));
    }) {
        let _ = failure_tx.send(Event::Done(Err(format!("Impossibile avviare il download: {error}"))));
    }
    rx
}

pub(crate) fn transfer(job: &Download, tx: &mpsc::Sender<Event>) -> Result<()> {
    transfer_with_timeout(job, tx, Duration::from_secs(30))
}

pub(crate) fn transfer_with_timeout(job: &Download, tx: &mpsc::Sender<Event>, timeout: Duration) -> Result<()> {
    if job.cancel.load(Ordering::Relaxed) {
        return Err("Operazione annullata".into());
    }
    let url = web_url(&job.url)
        .filter(|url| url.scheme() == "https")
        .ok_or("Fonte HTTPS non valida")?;
    let client = Client::builder()
        .connect_timeout(Duration::from_secs(10))
        // The blocking client applies this to reads, including connect and response headers.
        .timeout(timeout)
        .user_agent(concat!("PeartoLauncher/", env!("CARGO_PKG_VERSION")))
        .redirect(reqwest::redirect::Policy::custom(|attempt| {
            if attempt.url().scheme() != "https" || attempt.previous().len() >= 10 {
                attempt.error("Redirect di download non valido")
            } else {
                attempt.follow()
            }
        }))
        .build()?;
    transfer_with_client(job, tx, &client, url)
}

fn transfer_with_client(
    job: &Download,
    tx: &mpsc::Sender<Event>,
    client: &Client,
    url: url::Url,
) -> Result<()> {
    let parent = job.path.parent().ok_or("Destinazione non valida")?;
    managed_dir(&job.root, parent)?;
    let name = job
        .path
        .file_name()
        .ok_or("Nome file non valido")?
        .to_string_lossy();
    let partial = parent.join(format!(".{name}.part"));
    let metadata = parent.join(format!(".{name}.resume.json"));
    let info = fs::read(&metadata)
        .ok()
        .and_then(|b| serde_json::from_slice::<Partial>(&b).ok());
    let available = fs::metadata(&partial).map(|m| m.len()).unwrap_or_default();
    let resume =
        info.filter(|info| available > 0 && info.url == job.url && info.etag.starts_with('"'));
    let _ = tx.send(Event::Phase("Connessione"));
    let mut response = if let Some(info) = &resume {
        client
            .get(url.clone())
            .header(header::RANGE, format!("bytes={available}-"))
            .header(header::IF_RANGE, &info.etag)
            .send()?
    } else {
        client.get(url.clone()).send()?
    };
    let resumed_total = if response.status() == 206 {
        response
            .headers()
            .get(header::CONTENT_RANGE)
            .and_then(|value| value.to_str().ok())
            .and_then(|range| range.strip_prefix("bytes "))
            .and_then(|range| range.split_once('/'))
            .and_then(|(range, total)| {
                range
                    .split_once('-')
                    .map(|(start, end)| (start, end, total))
            })
            .and_then(|(start, end, total)| {
                Some((
                    start.parse::<u64>().ok()?,
                    end.parse::<u64>().ok()?,
                    total.parse::<u64>().ok()?,
                ))
            })
            .filter(|(start, end, total)| {
                *start == available && end.checked_add(1) == Some(*total) && start <= end
            })
            .filter(|_| {
                resume.as_ref().is_some_and(|previous| {
                    response
                        .headers()
                        .get(header::ETAG)
                        .and_then(|value| value.to_str().ok())
                        == Some(&previous.etag)
                })
            })
            .map(|(_, _, total)| total)
    } else {
        None
    };
    if resumed_total.is_none() && response.status() != 200 && resume.is_some() {
        response = client.get(url).send()?;
    }
    if resumed_total.is_none() && response.status() != 200 {
        return Err(format!("Il server ha risposto con HTTP {}", response.status()).into());
    }
    let mut count = resumed_total.map(|_| available).unwrap_or_default();
    let total = resumed_total.or_else(|| response.content_length());
    if let Some(total) = total {
        let mut free = 0;
        let directory = crate::workspace::wide(parent);
        if unsafe {
            windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW(
                directory.as_ptr(),
                &mut free,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        } != 0
            && free < total.saturating_sub(count)
        {
            return Err("Spazio insufficiente per completare il download".into());
        }
    }
    let mut file = OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(count == 0)
        .append(count > 0)
        .open(&partial)?;
    if let Some(etag) = response
        .headers()
        .get(header::ETAG)
        .and_then(|value| value.to_str().ok())
    {
        fs::write(
            &metadata,
            serde_json::to_vec(&Partial {
                url: job.url.clone(),
                etag: etag.into(),
            })?,
        )?;
    } else if metadata.exists() {
        fs::remove_file(&metadata)?;
    }
    let _ = tx.send(Event::Phase("Download"));
    let mut buffer = vec![0u8; 128 * 1024];
    let mut last_update = std::time::Instant::now();
    while !job.cancel.load(Ordering::Relaxed) {
        let size = response.read(&mut buffer)?;
        if size == 0 {
            break;
        }
        file.write_all(&buffer[..size])?;
        count += size as u64;
        if last_update.elapsed() >= Duration::from_millis(125) {
            let _ = tx.send(Event::Progress(count, total));
            last_update = std::time::Instant::now();
        }
    }
    if job.cancel.load(Ordering::Relaxed) {
        return Err("Annullato. Puoi riavviare il trasferimento.".into());
    }
    let _ = tx.send(Event::Progress(count, total));
    let _ = tx.send(Event::Phase("Verifica"));
    if count == 0 || total.is_some_and(|n| count != n) {
        return Err("Dimensione del file incompleta".into());
    }
    file.sync_all()?;
    drop(file);
    if !job.sha256.is_empty() {
        if !hash_file(&partial)?.eq_ignore_ascii_case(&job.sha256) {
            fs::remove_file(&partial)?;
            let _ = fs::remove_file(&metadata);
            return Err("Verifica SHA-256 non riuscita".into());
        }
    }
    fs::rename(partial, &job.path)?;
    let _ = fs::remove_file(metadata);
    Ok(())
}

pub fn prepare(root: &Path, id: &str, file: &Path) -> Result<PathBuf> {
    let name = file
        .file_name()
        .and_then(|v| v.to_str())
        .ok_or("Nome pacchetto non valido")?;
    let home = root
        .join("Apps")
        .join(safe_relative(id).ok_or("ID pacchetto non valido")?);
    fs::create_dir_all(&home)?;
    let versions = home.join("Versions");
    managed_dir(root, &versions)?;
    let digest = hash_file(file)?;
    let final_dir = versions.join(&digest[..16]);
    if final_dir.is_dir() {
        return Ok(final_dir);
    }
    let stage = home.join(format!(".stage-{}", std::process::id()));
    fs::create_dir(&stage)?;
    let output = (|| -> Result<()> {
        if name.to_ascii_lowercase().ends_with(".zip")
            || file.extension().is_none()
                && name.len() == 40
                && name.bytes().all(|b| b.is_ascii_hexdigit())
        {
            unpack_zip(file, &stage, &AtomicBool::new(false))?;
        } else {
            fs::copy(
                file,
                stage.join(safe_relative(name).ok_or("Nome pacchetto non valido")?),
            )?;
        }
        fs::rename(&stage, &final_dir)?;
        Ok(())
    })();
    if output.is_err() {
        let _ = fs::remove_dir_all(stage);
    }
    output?;
    Ok(final_dir)
}

pub(crate) fn unpack_zip(file: &Path, stage: &Path, cancel: &AtomicBool) -> Result<()> {
    unpack_zip_except_symlink(file, stage, cancel, None)
}

// Windows ZIP producers may use backslashes or an explicit ./ prefix.
// Normalize separators only here; all remaining components still pass safe_relative.
fn zip_member_path(name: &str) -> Option<PathBuf> {
    let normalized = name.replace('\\', "/");
    let relative = normalized.strip_prefix("./").unwrap_or(&normalized);
    safe_relative(relative.trim_end_matches('/'))
}

pub(crate) fn unpack_zip_except_symlink(file: &Path, stage: &Path, cancel: &AtomicBool, ignored_symlink: Option<&str>) -> Result<()> {
    let mut zip = zip::ZipArchive::new(File::open(file)?)?;
    if zip.len() > 100_000 {
        return Err("Troppi file nel pacchetto".into());
    }
    for i in 0..zip.len() {
        if cancel.load(Ordering::Relaxed) {
            return Err("Operazione annullata".into());
        }
        let mut entry = zip.by_index(i)?;
        let name = entry.name()?.to_owned();
        let normalized = name.replace('\\', "/");
        // The root directory entry is metadata, not an output file.
        if normalized == "./" && !entry.is_symlink() && entry.size() == 0 { continue; }
        let path = zip_member_path(&name).ok_or_else(|| format!("Percorso ZIP non valido: {name:?}"))?;
        if entry.is_symlink() {
            if ignored_symlink == Some(normalized.as_str()) { continue; }
            return Err(format!("Il pacchetto contiene un collegamento simbolico: {name:?}").into());
        }
        let target = stage.join(path);
        if entry.is_dir() || normalized.ends_with('/') {
            fs::create_dir_all(target)?;
        } else {
            if let Some(parent) = target.parent() {
                fs::create_dir_all(parent)?;
            }
            io::copy(
                &mut entry,
                &mut OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(target)?,
            )?;
        }
    }
    Ok(())
}

pub(crate) fn hash_file(path: &Path) -> io::Result<String> {
    let mut file = File::open(path)?;
    let mut hash = Sha256::new();
    let mut buffer = vec![0u8; 128 * 1024];
    loop {
        let count = file.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        hash.update(&buffer[..count]);
    }
    Ok(hash
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn completed_download_cleanup_preserves_partial_and_manual_files() {
        let root = std::env::temp_dir().join(format!("download-cleanup-{}-{}", std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        let downloads = root.join("Downloads");
        let completed = downloads.join("installed/nested/package.zip");
        let partial = downloads.join("pending/.package.zip.part");
        let resume = downloads.join("pending/.package.zip.resume.json");
        let manual = downloads.join("manual.zip");
        for file in [&completed, &partial, &resume, &manual] {
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, b"test").unwrap();
        }
        fs::create_dir_all(downloads.join("old/deep/empty")).unwrap();

        remove_installer_download(&root, &completed).unwrap();
        prune_empty_download_dirs(&root).unwrap();
        assert!(!downloads.join("installed").exists());
        assert!(!downloads.join("old").exists());
        assert!(partial.is_file() && resume.is_file() && manual.is_file());
        assert!(remove_installer_download(&root, &manual).is_err());
        remove_installer_download(&root, &completed).unwrap();
        assert!(!downloads.join("installed").exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn zip_paths_accept_windows_separators_without_allowing_escape() {
        for name in ["app/atomic-agent.exe", r"app\atomic-agent.exe", "./app/atomic-agent.exe"] {
            assert_eq!(zip_member_path(name), Some(PathBuf::from("app").join("atomic-agent.exe")));
        }
        for name in ["../escape", r"app\..\escape", r"C:\escape", r"\\server\share", "/absolute", "./../escape", "app/NUL.txt", "app/file:stream", "app/end. "] {
            assert!(zip_member_path(name).is_none(), "accepted {name:?}");
        }
    }

    #[test]
    fn artwork_seed_is_idempotent_and_preserves_custom_images() {
        let root = std::env::temp_dir().join(format!("artwork-seed-{}-{}", std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        fs::create_dir(&root).unwrap();
        setup(&root).unwrap();
        let artwork = root.join("Artwork");
        let custom = artwork.join("atomic-agent-cover.png");
        let mut encoded = std::io::Cursor::new(Vec::new());
        image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(4, 4, image::Rgba([10,20,30,255])))
            .write_to(&mut encoded, image::ImageFormat::Png).unwrap();
        fs::write(&custom, encoded.into_inner()).unwrap();
        assert_eq!(seed_artwork(&root).unwrap(), super::super::artwork::FILES.len());
        let current = artwork.join("atomic-agent.cover.webp");
        let decoded = image::open(&current).unwrap().into_rgba8();
        assert_eq!(decoded.get_pixel(0,0).0, [10,20,30,255]);
        assert!(custom.exists());
        let stock = artwork.join("old-stock.png");
        fs::write(&stock, b"stock").unwrap();
        let hash = hash_file(&stock).unwrap();
        prune_legacy_artwork(&artwork, &[("old-stock.png", "atomic-agent.cover.webp", &hash)]).unwrap();
        assert!(!stock.exists());
        assert_eq!(seed_artwork(&root).unwrap(), 0);
        assert!(custom.exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn download_resumes_and_rejects_a_bad_hash_before_publication() {
        use std::{
            io::{BufRead, BufReader},
            net::TcpListener,
        };

        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join(format!("download-test-{}", std::process::id()));
        // Il test deve inizializzare anche la cartella target locale al crate.
        fs::create_dir_all(&root).unwrap();
        setup(&root).unwrap();
        let path = root.join("Downloads/artifact.zip");
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/artifact.zip", listener.local_addr().unwrap());
        let worker = std::thread::spawn(move || {
            for (expected, response) in [
                (
                    Some("range: bytes=3-"),
                    "HTTP/1.1 206 Partial Content\r\nContent-Length: 3\r\nContent-Range: bytes 3-5/6\r\nETag: \"v1\"\r\nConnection: close\r\n\r\ndef",
                ),
                (
                    None,
                    "HTTP/1.1 200 OK\r\nContent-Length: 6\r\nConnection: close\r\n\r\nghijkl",
                ),
            ] {
                let (mut stream, _) = listener.accept().unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(3)))
                    .unwrap();
                let request = BufReader::new(&mut stream)
                    .lines()
                    .map_while(|line| line.ok().filter(|line| !line.is_empty()))
                    .collect::<Vec<_>>()
                    .join("\n")
                    .to_ascii_lowercase();
                if let Some(expected) = expected {
                    assert!(request.contains(expected));
                    assert!(request.contains("if-range: \"v1\""));
                }
                stream.write_all(response.as_bytes()).unwrap();
            }
        });
        let partial = root.join("Downloads/.artifact.zip.part");
        fs::write(&partial, b"abc").unwrap();
        fs::write(
            root.join("Downloads/.artifact.zip.resume.json"),
            serde_json::to_vec(&Partial {
                url: url.clone(),
                etag: "\"v1\"".into(),
            })
            .unwrap(),
        )
        .unwrap();
        let mut job = Download {
            label: "Prova".into(),
            root: root.clone(),
            path: path.clone(),
            url: url.clone(),
            sha256: Sha256::digest(b"abcdef")
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect(),
            cancel: Arc::new(AtomicBool::new(false)),
        };
        let client = Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(3))
            .build()
            .unwrap();
        let (tx, _) = mpsc::channel();
        transfer_with_client(&job, &tx, &client, url.parse().unwrap()).unwrap();
        assert_eq!(fs::read(path).unwrap(), b"abcdef");
        job.path = root.join("Downloads/invalid.zip");
        let error = transfer_with_client(&job, &tx, &client, url.parse().unwrap()).unwrap_err();
        assert!(error.to_string().contains("SHA-256"));
        assert!(!job.path.exists());
        assert!(!root.join("Downloads/.invalid.zip.part").exists());
        worker.join().unwrap();
    }

    #[test]
    fn malformed_package_does_not_replace_a_prepared_version() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join(format!("package-test-{}", std::process::id()));
        // Il test deve inizializzare anche la cartella target locale al crate.
        fs::create_dir_all(&root).unwrap();
        setup(&root).unwrap();
        let make_package = |name: &str, entry: &str| {
            let path = root.join(name);
            let mut zip = zip::ZipWriter::new(File::create(&path).unwrap());
            zip.start_file(entry, zip::write::SimpleFileOptions::default())
                .unwrap();
            zip.write_all(b"package content").unwrap();
            zip.finish().unwrap();
            path
        };
        let good = make_package("good.zip", "example/run.txt");
        let bad = make_package("bad.zip", "../escaped.txt");
        let installed = prepare(&root, "example", &good).unwrap();
        assert!(prepare(&root, "example", &bad).is_err());
        assert_eq!(prepare(&root, "example", &good).unwrap(), installed);
        assert_eq!(
            fs::read(installed.join("example/run.txt")).unwrap(),
            b"package content"
        );
        assert_eq!(
            fs::read_dir(root.join("Apps/example/Versions"))
                .unwrap()
                .count(),
            1
        );
    }
}
