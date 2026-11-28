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

pub fn phase_detail(phase: &str) -> &str {
    match phase {
        "Download" => "Downloading",
        "Verifica" => "Verifying",
        "Connessione" => "Connecting",
        "In coda" => "Queued",
        "Attesa llama.cpp" => "Waiting for llama.cpp",
        "Annullamento…" => "Canceling…",
        "Annullato" => "Canceled",
        "Installazione skill" => "Installing skill",
        "Registrazione del profilo" => "Registering profile",
        "Completato" => "Complete",
        "Installato" => "Installed",
        "Versione preparata. Registrazione del profilo non riuscita." =>
            "Version prepared. Failed to register the profile.",
        _ => phase,
    }
}

pub fn phase_label(phase: &str, progress: Option<u8>) -> String {
    if phase == "Download" {
        return progress.map_or_else(|| "Downloading…".into(), |p| format!("Downloading {p}%"));
    }
    let phase = phase_detail(phase);
    let label = match phase {
        "Canceling…" => "Canceling…",
        "Waiting for llama.cpp" => "Waiting for llama.cpp…",
        "Queued" => "Queued…",
        _ if phase.starts_with("Connecting") => "Connecting…",
        _ if phase.starts_with("Verifying") => "Verifying…",
        _ if phase.starts_with("Download") => "Downloading…",
        _ if phase.starts_with("Extracting") => "Extracting…",
        _ if phase.starts_with("Preparing") => "Preparing…",
        _ if phase.starts_with("Compiling") => "Compiling…",
        _ if phase.starts_with("Registering") => "Registering…",
        _ => "Installing…",
    };
    label.into()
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
        assert_eq!(phase_label("Download",Some(42)), "Downloading 42%");
        assert_eq!(phase_label("Download",None), "Downloading…");
        assert_eq!(phase_label("Downloading source",None), "Downloading…");
        assert_eq!(phase_label("Verifica",Some(100)), "Verifying…");
        assert_eq!(phase_label("Installing npm dependencies",None), "Installing…");
        assert_eq!(phase_label("Attesa llama.cpp",None), "Waiting for llama.cpp…");
        assert_eq!(phase_label("In coda",None), "Queued…");
        assert_eq!(phase_label("Annullamento…",None), "Canceling…");
    }
}
