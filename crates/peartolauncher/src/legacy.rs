//! Importazione non distruttiva dei profili legacy salvati in SQLite.
//! La vecchia base rimane sempre in sola lettura. Non importa chat, RAG o segreti.
use peartolauncher::{Config, Profile, web_url};
use rusqlite::{Connection, OpenFlags};
use serde_json::Value;
use std::{error::Error, net::IpAddr, path::Path};

type Result<T> = std::result::Result<T, Box<dyn Error>>;

#[derive(Debug, Default)]
pub struct Preview {
    pub imported: usize,
    pub skipped: usize,
    pub excluded: usize,
    pub profiles: Vec<(String, Profile)>,
}

fn excluded(id: &str, name: &str) -> bool {
    let id = id.to_ascii_lowercase().replace('_', "-");
    let name = name.to_ascii_lowercase();
    id.contains("rag-studio") || id.contains("brain-chat") || id.contains("nexusbrain-chat")
        || name.contains("rag studio") || name.contains("nexusbrain chat")
        || id == "codex-openai" || name == "openai codex cli" || name == "codex cli"
}

fn win_quote(s: &str) -> String {
    if !s.is_empty() && !s.chars().any(|c| c.is_whitespace() || c == '"') {
        return s.into();
    }
    let mut result = String::from("\"");
    let mut slashes = 0;
    for c in s.chars() {
        match c {
            '\\' => slashes += 1,
            '"' => { result.push_str(&"\\".repeat(slashes * 2 + 1)); result.push('"'); slashes = 0; },
            _ => { result.push_str(&"\\".repeat(slashes)); slashes = 0; result.push(c); }
        }
    }
    result.push_str(&"\\".repeat(slashes * 2));
    result.push('"');
    result
}

/// Blocca argomenti che potrebbero contenere credenziali: se presenti, il
/// profilo va ricreato manualmente invece di copiarli nel settings.json.
fn contains_secret(value: &str) -> bool {
    let lower = value.to_ascii_lowercase();
    ["--api-key", "--token", "--password", "--secret", "--auth", "bearer ",
        "sk-", "hf_", "ghp_", "github_pat_", "authorization:"]
        .iter().any(|pattern| lower.contains(pattern))
}

fn convert(raw: &Value) -> Option<Profile> {
    let get = |key| raw.get(key).and_then(Value::as_str).unwrap_or("");
    let name = get("name").trim();
    if name.is_empty() || name.chars().count() > 140 { return None; }
    let program = get("executable");
    let endpoint = get("endpoint");
    let health = get("health_path");
    if program.is_empty() && endpoint.is_empty() { return None; }
    if !endpoint.is_empty() {
        let url = web_url(endpoint)?;
        if url.query().is_some() || url.fragment().is_some() { return None; }
        let host = url.host_str()?;
        let loopback = host.eq_ignore_ascii_case("localhost")
            || host.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback());
        if !loopback { return None; }
    }
    if !health.is_empty() && (endpoint.is_empty() || !health.starts_with('/')
        || health.starts_with("//") || health.chars().any(|c| matches!(c, '\\' | '?' | '#'))
        || health.split('/').any(|part| matches!(part, "." | ".."))) { return None; }
    if [name, program, endpoint, get("cwd"), health]
        .iter().any(|field| field.contains('\0') || field.len() > 4096) { return None; }
    let args = raw.get("args").and_then(Value::as_array).cloned().unwrap_or_default();
    if args.len() > 128 || args.iter().any(|arg| arg.as_str().is_none_or(|s| s.len() > 4096 || s.contains('\0') || contains_secret(s))) {
        return None;
    }
    let args = args.iter().filter_map(Value::as_str).map(win_quote).collect::<Vec<_>>().join(" ");
    // Non copiare env, env_refs, credenziali, token o installazioni dal vecchio workspace.
    // Una app GUI non viene trasformata implicitamente in terminale solo perche' e' un .exe.
    let terminal = endpoint.is_empty() && get("kind") == "dsh";
    Some(Profile {
        name: name.into(), program: program.into(), args, cwd: get("cwd").into(),
        endpoint: endpoint.into(), health: health.into(), terminal,
        conpty: terminal, managed: false,
    })
}

pub fn preview(database: &Path) -> Result<Preview> {
    // SQLITE_OPEN_READ_ONLY garantisce che il DB di origine non sia alterato.
    let connection = Connection::open_with_flags(database, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let mut statement = connection.prepare("SELECT id, data FROM suite_profiles ORDER BY id")?;
    let mut rows = statement.query([])?;
    let mut result = Preview::default();
    while let Some(row) = rows.next()? {
        let (id, data): (String, String) = (row.get(0)?, row.get(1)?);
        let Ok(raw) = serde_json::from_str::<Value>(&data) else { result.skipped += 1; continue; };
        let name = raw.get("name").and_then(Value::as_str).unwrap_or("");
        if excluded(&id, name) { result.excluded += 1; continue; }
        if let Some(profile) = convert(&raw) {
            result.profiles.push((id, profile));
        } else { result.skipped += 1; }
        if result.profiles.len() > 2_000 {
            return Err("La sorgente contiene troppi profili".into());
        }
    }
    result.imported = result.profiles.len();
    Ok(result)
}

/// Assegna ID esterni nuovi, senza modificare o sostituire profili esistenti.
/// Il chiamante deve eseguire il salvataggio atomico attraverso App::save.
pub fn merge(config: &Config, preview: &Preview) -> (Config, usize) {
    let mut next = config.clone();
    let mut number = 1_u64;
    let mut added = 0;
    for (_, profile) in &preview.profiles {
        // Rilanciare lo stesso import non deve creare servizi duplicati.
        if next.profiles.values().any(|existing| existing == profile) { continue; }
        while next.profiles.contains_key(&format!("external-{number}")) { number += 1; }
        next.profiles.insert(format!("external-{number}"), profile.clone());
        added += 1;
        number += 1;
    }
    (next, added)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn removed_only_requested_sections() {
        assert!(excluded("rag-studio", "RAG Studio"));
        assert!(excluded("brain-chat", "NexusBrain Chat"));
        assert!(!excluded("llm-wiki", "LLM Wiki"));
        assert!(!excluded("n8n", "n8n"));
    }
    #[test]
    fn convert_does_not_copy_secrets() {
        let raw = json!({"name":"ComfyUI","executable":"C:\\Tools\\python.exe",
            "args":["-m","some module", "trailing\\"], "endpoint":"http://127.0.0.1:8188",
            "env":{"API_KEY":"secret"},"env_refs":{"token":"TOKEN"}});
        let profile = convert(&raw).unwrap();
        assert!(!profile.managed);
        assert!(!profile.args.contains("secret"));
        assert_eq!(profile.args, "-m \"some module\" trailing\\");
    }
    #[test]
    fn merge_preserves_existing_id() {
        let mut old = Config::default();
        old.profiles.insert("external-1".into(), Profile { name:"old".into(), ..Default::default() });
        let item = Profile { name:"new".into(), ..Default::default() };
        let preview = Preview { profiles: vec![("native".into(),item)], ..Default::default() };
        let (next, n) = merge(&old, &preview);
        assert_eq!(n, 1);
        assert_eq!(next.profiles["external-1"].name, "old");
        assert_eq!(next.profiles["external-2"].name, "new");
    }
    #[test]
    fn repeated_import_is_idempotent() {
        let mut config = Config::default();
        let profile = Profile { name: "n8n".into(), endpoint: "http://127.0.0.1:5678".into(), ..Default::default() };
        let preview = Preview { profiles: vec![("n8n".into(),profile)], ..Default::default() };
        let (once, first) = merge(&config, &preview);
        assert_eq!(first, 1);
        let (twice, second) = merge(&once, &preview);
        assert_eq!(second, 0);
        assert_eq!(once.profiles.len(), twice.profiles.len());
        config = twice;
        assert_eq!(config.profiles.len(), 1);
    }
    #[test]
    fn rejects_secret_args_and_remote_endpoints() {
        assert!(convert(&json!({"name":"unsafe","executable":"app.exe","args":["--api-key=secret"]})).is_none());
        assert!(convert(&json!({"name":"remote","endpoint":"http://example.com:5000"})).is_none());
        assert!(convert(&json!({"name":"with_query","endpoint":"http://localhost:5050/?key=secret"})).is_none());
        assert!(convert(&json!({"name":"unsafe_health","endpoint":"http://localhost:5050", "health_path":"/../file"})).is_none());
    }
    #[test]
    fn gui_app_is_not_assumed_terminal() {
        let gui = convert(&json!({"name":"GUI","kind":"generic","executable":"C:\\App\\app.exe"})).unwrap();
        assert!(!gui.terminal);
        let cli = convert(&json!({"name":"CLI","kind":"dsh","executable":"C:\\App\\dsh.exe"})).unwrap();
        assert!(cli.terminal && cli.conpty);
    }
}
