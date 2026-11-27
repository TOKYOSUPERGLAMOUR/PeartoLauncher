//! Workflow ComfyUI: ispezione locale delle dipendenze, senza eseguire codice
//! e senza interpretare le URL incorporate nei grafi come file presenti.
use std::{collections::BTreeSet, fs, path::Path};

use crate::models::ModelFile;

/// Estensioni di pesi e checkpoint usate dai workflow incorporati.
fn is_model_name(value: &str) -> bool {
    let lower = value.to_ascii_lowercase();
    [".safetensors", ".gguf", ".ckpt", ".onnx", ".pth", ".pt"]
        .iter()
        .any(|suffix| lower.ends_with(suffix))
}

/// Ignora stringhe che rappresentano invocazioni di programmi, anche se
/// l'ultimo argomento termina con l'estensione di un modello.
/// Non esclude i normali filename che contengono spazi.
fn looks_like_command(text: &str) -> bool {
    let Some(first) = text.split_whitespace().next() else {
        return false;
    };
    let command = first.to_ascii_lowercase();
    matches!(
        command.as_str(),
        "python" | "python3" | "python.exe" | "python3.exe" | "py" | "py.exe"
            | "pip" | "pip3" | "pip.exe" | "uv" | "uvx"
            | "powershell" | "powershell.exe" | "pwsh" | "pwsh.exe"
            | "cmd" | "cmd.exe" | "bash" | "sh" | "wsl" | "wsl.exe"
            | "node" | "node.exe" | "npm" | "npx" | "cargo"
    ) && text.split_whitespace().nth(1).is_some()
}

fn collect(value: &serde_json::Value, names: &mut BTreeSet<String>) {
    match value {
        serde_json::Value::String(text) => {
            // Solo basename espliciti del grafo: non URL, comandi, percorsi o note.
            let trimmed = text.trim();
            if !trimmed.is_empty()
                && trimmed.len() <= 160
                && !trimmed.chars().any(|c| c.is_control())
                && !trimmed.chars().any(|c| matches!(c, '/' | '\\' | ':' | '?' | '#' | '\n'))
                && !looks_like_command(trimmed)
                && is_model_name(trimmed)
            {
                names.insert(trimmed.to_owned());
            }
        }
        serde_json::Value::Array(items) => {
            for item in items { collect(item, names); }
        }
        serde_json::Value::Object(fields) => {
            for item in fields.values() { collect(item, names); }
        }
        _ => {}
    }
}

/// Legge soltanto il file selezionato; dimensione limitata e grafo validato.
pub fn requirements(path: &Path) -> Result<Vec<String>, String> {
    let size = fs::metadata(path).map_err(|e| e.to_string())?.len();
    if size > 8_000_000 {
        return Err("Workflow troppo grande (massimo 8 MB)".into());
    }
    let text = fs::read(path).map_err(|e| e.to_string())?;
    let json: serde_json::Value = serde_json::from_slice(&text).map_err(|e| e.to_string())?;
    if !json.get("nodes").is_some_and(|v| v.is_array()) {
        return Err("Formato ComfyUI non valido: nodes assente".into());
    }
    let mut names = BTreeSet::new();
    collect(&json["nodes"], &mut names);
    Ok(names.into_iter().collect())
}

/// Inventario limitato ai file di peso visibili nelle cartelle gestite da PeartoLauncher.
/// Non dichiara assenti i modelli che l'utente mantiene in cartelle esterne.
pub fn not_in_inventory(required: &[String], installed: &[ModelFile]) -> Vec<String> {
    let names: BTreeSet<String> = installed
        .iter()
        .filter_map(|model| model.path.file_name()?.to_str())
        .map(str::to_ascii_lowercase)
        .collect();
    required
        .iter()
        .filter(|name| !names.contains(&name.to_ascii_lowercase()))
        .cloned()
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn finds_weights_but_not_urls_or_scripts() {
        let data = serde_json::json!({"nodes": [
          {"widgets_values": ["qwen_model.safetensors", "https://example.org/qwen_model.safetensors", "image.png"]},
          {"widgets_values": ["MODEL.GGUF", "python -m train model.pt", "folder/model.ckpt"]}
        ]});
        let mut out = BTreeSet::new();
        collect(&data["nodes"], &mut out);
        assert_eq!(out.into_iter().collect::<Vec<_>>(), vec!["MODEL.GGUF", "qwen_model.safetensors"]);
    }

    #[test]
    fn permits_model_file_names_with_spaces_but_not_commands() {
        let data = serde_json::json!({"nodes": [
            {"widgets_values": [
                "My Checkpoint v2.safetensors",
                "python3 train.py model.pt",
                "cmd /c copy other.bin model.gguf",
                "powershell -File run.ps1 final.ckpt"
            ]}
        ]});
        let mut out = BTreeSet::new();
        collect(&data["nodes"], &mut out);
        assert_eq!(out.into_iter().collect::<Vec<_>>(), vec!["My Checkpoint v2.safetensors"]);
    }

    #[test]
    fn case_insensitive_inventory_and_no_false_missing() {
        let files = vec![ModelFile {
            path: PathBuf::from("D:/App/Data/Models/Model.GGUF"),
            relative: PathBuf::from("Models/Model.GGUF"),
            bytes: 1024,
            format: "GGUF",
        }];
        assert_eq!(not_in_inventory(&["model.gguf".into(), "need.safetensors".into()], &files), vec!["need.safetensors"]);
    }

    #[test]
    fn supplied_workflows_are_valid_graphs() {
        // Questi file vengono incorporati nella distribuzione e non devono
        // smettere di essere analizzabili dopo la rigenerazione degli asset.
        for name in [
            "1.MiniMax_H3_Easy.json",
            "3d_pixal3d_trellis2_image_to_model.json",
            "audio_minimax_music_3.json",
            "image_qwen_image_2_1_image_edit.json",
            "image_qwen_image_2_1_t2i.json",
            "Qwen_Image_Edit_UC_T2I.json",
        ] {
            let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("workflows").join(name);
            assert!(!requirements(&path).unwrap().is_empty(), "{name}: modelli non rilevati");
        }
    }
}
