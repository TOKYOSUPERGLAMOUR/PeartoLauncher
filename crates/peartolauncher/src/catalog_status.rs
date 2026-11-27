//! Presentation of actual transfer and installation state, without fabricated progress.

pub fn percent(received: u64, total: u64) -> Option<u8> {
    weighted_percent([(received, total)])
}

pub fn weighted_percent(parts: impl IntoIterator<Item = (u64, u64)>) -> Option<u8> {
    let (mut done, mut total) = (0u128, 0u128);
    for (received, size) in parts {
        if size == 0 { return None; }
        done += received.min(size) as u128;
        total += size as u128;
    }
    if total == 0 { None } else { Some((done * 100 / total) as u8) }
}

pub fn phase_label(phase: &str, progress: Option<u8>) -> String {
    if phase == "Download" {
        return progress.map_or_else(|| "Download…".into(), |p| format!("Download {p}%"));
    }
    if phase.starts_with("Download ") { return "Download…".into(); }
    if phase.starts_with("Annullamento") { return "Cancelling…".into(); }
    if phase == "Attesa llama.cpp" { return "Waiting for llama.cpp…".into(); }
    if phase == "In coda" { return "Queued…".into(); }
    if phase.starts_with("Connessione") { return "Connecting…".into(); }
    if phase.starts_with("Verifica") { return "Verifying…".into(); }
    if phase.starts_with("Estrazione") { return "Extracting…".into(); }
    if phase.starts_with("Preparazione") { return "Preparing…".into(); }
    if phase.starts_with("Compilazione") { return "Building…".into(); }
    if phase.starts_with("Registrazione") { return "Registering…".into(); }
    "Installing…".into()
}

/// Keep full activity details separate from compact card labels and machine state.
pub fn activity_phase_label(phase: &str) -> &str {
    match phase {
        "In coda" => "Queued",
        "Attesa llama.cpp" => "Waiting for llama.cpp",
        "Connessione" => "Connecting",
        "Verifica" => "Verifying",
        "Annullamento…" => "Cancelling…",
        "Annullato" => "Cancelled",
        "Completato" => "Completed",
        "Installazione skill" => "Installing skill",
        "Installazione delle dipendenze npm" => "Installing npm dependencies",
        "Installazione delle dipendenze Python" => "Installing Python dependencies",
        "Estrazione del pacchetto" => "Extracting package",
        "Preparazione di ComfyUI Easy Install" => "Preparing ComfyUI Easy Install",
        "Installazione dipendenze ComfyUI Easy Install" => "Installing ComfyUI Easy Install dependencies",
        "Verifica Git privato (core.longpaths)" => "Checking private Git (core.longpaths)",
        "Riutilizzo della versione già installata" => "Reusing installed version",
        _ => phase,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pack_is_weighted_by_bytes_not_file_count() {
        assert_eq!(weighted_percent([(10,10),(0,90)]), Some(10));
        assert_eq!(weighted_percent([(10,10),(45,90)]), Some(55));
        assert_eq!(weighted_percent([(10,10),(90,90)]), Some(100));
    }
    #[test]
    fn no_percentage_for_unknown_size_and_no_overflow() {
        assert_eq!(weighted_percent([(10,10),(5,0)]), None);
        assert_eq!(weighted_percent([]), None);
        assert_eq!(weighted_percent([(u64::MAX,u64::MAX),(0,u64::MAX)]), Some(50));
        assert_eq!(percent(200,100), Some(100));
    }
    #[test]
    fn phase_only_when_percentage_not_meaningful() {
        assert_eq!(phase_label("Download",Some(42)), "Download 42%");
        assert_eq!(phase_label("Download",None), "Download…");
        assert_eq!(phase_label("Download del sorgente",None), "Download…");
        assert_eq!(phase_label("Verifica",Some(100)), "Verifying…");
        assert_eq!(phase_label("Installazione delle dipendenze npm",None), "Installing…");
        assert_eq!(phase_label("Attesa llama.cpp",None), "Waiting for llama.cpp…");
        assert_eq!(phase_label("In coda",None), "Queued…");
        assert_eq!(phase_label("Annullamento…",None), "Cancelling…");
    }
}
