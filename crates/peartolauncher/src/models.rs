//! Inventario dei modelli locali. Non segue collegamenti simbolici/junction
//! e non scrive mai durante la scansione.
use std::{fs, io, path::{Path, PathBuf}};

const MAX_VISITED: usize = 80_000;
const MAX_MODELS: usize = 4_000;
const MAX_DEPTH: usize = 9;
const REPARSE_POINT: u32 = 0x400;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModelFile {
    pub path: PathBuf,
    pub relative: PathBuf,
    pub bytes: u64,
    pub format: &'static str,
}

fn model_format(path: &Path) -> Option<&'static str> {
    let extension = path.extension()?.to_str()?;
    if extension.eq_ignore_ascii_case("gguf") { Some("GGUF") }
    else if extension.eq_ignore_ascii_case("safetensors") { Some("SafeTensors") }
    else if extension.eq_ignore_ascii_case("onnx") { Some("ONNX") }
    else if extension.eq_ignore_ascii_case("ckpt") { Some("Checkpoint") }
    else if extension.eq_ignore_ascii_case("pth") || extension.eq_ignore_ascii_case("pt") { Some("PyTorch") }
    else { None }
}

/// Scan Data/Models and Data/Apps with deterministic upper limits.
/// Ordinary errors are skipped for individual entries; an unreadable root
/// returns an error instead of an invented empty inventory.
pub fn scan(data: &Path) -> io::Result<Vec<ModelFile>> {
    if !data.is_dir() { return Err(io::Error::new(io::ErrorKind::NotFound, "Cartella Data assente")); }
    let mut result = Vec::new();
    let mut visited = 0usize;
    for section in ["Models", "Apps"] {
        let base = data.join(section);
        if !base.exists() { continue; }
        let metadata = fs::symlink_metadata(&base)?;
        if metadata.file_type().is_symlink() || reparse(&metadata) || !metadata.is_dir() {
            continue;
        }
        let mut stack = vec![(base, 0usize)];
        while let Some((folder, depth)) = stack.pop() {
            if depth > MAX_DEPTH || visited >= MAX_VISITED || result.len() >= MAX_MODELS { break; }
            let Ok(read) = fs::read_dir(folder) else { continue; };
            for item in read {
                visited += 1;
                if visited > MAX_VISITED || result.len() >= MAX_MODELS { break; }
                let Ok(item) = item else { continue; };
                let path = item.path();
                let Ok(kind) = item.file_type() else { continue; };
                if kind.is_symlink() { continue; }
                let Ok(meta) = fs::symlink_metadata(&path) else { continue; };
                if reparse(&meta) { continue; }
                if kind.is_dir() {
                    if depth < MAX_DEPTH { stack.push((path, depth + 1)); }
                } else if kind.is_file() {
                    if let Some(format) = model_format(&path) {
                        if let Ok(relative) = path.strip_prefix(data) {
                            result.push(ModelFile {
                                path: path.clone(), relative: relative.to_path_buf(),
                                bytes: meta.len(), format,
                            });
                        }
                    }
                }
            }
        }
    }
    result.sort_by(|a, b| a.relative.cmp(&b.relative));
    Ok(result)
}

#[cfg(windows)]
fn reparse(meta: &fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    meta.file_attributes() & REPARSE_POINT != 0
}
#[cfg(not(windows))]
fn reparse(_meta: &fs::Metadata) -> bool { false }

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_known_model_extensions() {
        assert_eq!(model_format(Path::new("model.GGUF")), Some("GGUF"));
        assert_eq!(model_format(Path::new("model.safetensors")), Some("SafeTensors"));
        assert_eq!(model_format(Path::new("script.py")), None);
    }
    #[test]
    fn scans_portable_folders_not_downloads() {
        let path = std::env::temp_dir().join(format!("launcher-model-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(path.join("Models/Example")).unwrap();
        fs::create_dir_all(path.join("Downloads")).unwrap();
        fs::write(path.join("Models/Example/model.gguf"), b"test").unwrap();
        fs::write(path.join("Downloads/unmanaged.gguf"), b"test").unwrap();
        let found = scan(&path).unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].bytes, 4);
        let _ = fs::remove_dir_all(path);
    }
}
