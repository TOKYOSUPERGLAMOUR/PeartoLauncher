use peartolauncher::Config;
use serde_json::{Value, json};
use std::{fs, io::{self, BufRead, Read, Write}, path::{Path, PathBuf}};

pub const COMFY: &str = "comfyui-easy-install";
pub const BROWSER: &str = "browser-use";
pub const N8N: &str = "n8n";
const TOKEN: &str = "Config/n8n-mcp-token.dpapi";
const N8N_URL: &str = "http://127.0.0.1:5678/mcp-server/http";
const COMFY_TOOLS: &[&str] = &["server_info", "nodes", "search_models", "validate_workflow",
    "run_workflow", "job", "fetch_outputs"];
const BROWSER_TOOLS: &[&str] = &["browser_exec", "browser_screenshot"];

pub fn comfy_runtime(root: &Path) -> PathBuf { root.join("Runtime/ComfyMcp/0.11.0") }

fn token_path(root: &Path) -> Result<PathBuf, String> {
    let path = root.join(TOKEN);
    crate::skills::checked(root, &path)?;
    Ok(path)
}

pub fn save_n8n_token(root: &Path, token: &str) -> Result<(), String> {
    let token = token.trim().strip_prefix("Bearer ").unwrap_or(token.trim()).trim();
    if token.len() < 16 || token.len() > 8192
        || !token.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'_' | b'-' | b'~' | b'+' | b'/' | b'='))
    {
        return Err("Copia il token MCP di n8n negli appunti e riprova.".into());
    }
    let encrypted = crate::chatgpt::crypt(token.as_bytes(), true)?;
    crate::chatgpt::atomic_write(root, TOKEN, &encrypted)
}

pub fn has_n8n_token(root: &Path) -> bool { token_path(root).is_ok_and(|path| path.is_file()) }

fn n8n_token(root: &Path) -> Result<String, String> {
    let cipher = fs::read(token_path(root)?).map_err(|_| "Collega il token MCP nei dettagli di n8n.")?;
    String::from_utf8(crate::chatgpt::crypt(&cipher, false)?).map_err(|_| "Token MCP non valido".into())
}

fn comfy_project(root: &Path, config: &Config) -> Result<(PathBuf, String), String> {
    for id in [COMFY, "comfyui-portable"] {
        let Some(profile) = config.profiles.get(id).filter(|profile| profile.managed) else { continue; };
        let cwd = crate::workspace::resolve(root, &profile.cwd);
        let folder = if cwd.join("ComfyUI/main.py").is_file() { cwd.join("ComfyUI") } else { cwd };
        let Some(url) = peartolauncher::web_url(&profile.endpoint) else { continue; };
        if url.host_str() != Some("127.0.0.1") || !matches!(url.port(), Some(8188 | 8189)) { continue; }
        if folder.join("main.py").is_file() && crate::skills::checked(root, &folder)? {
            return Ok((folder, url.origin().ascii_serialization()));
        }
    }
    Err("Installa ComfyUI dal Catalogo.".into())
}

pub fn enabled(config: &Config, id: &str) -> bool {
    match id { N8N => config.link_n8n, COMFY => config.link_comfy, BROWSER => config.link_browser_use, _ => false }
}

pub fn present(root: &Path, config: &Config, id: &str) -> bool {
    match id {
        N8N => config.profiles.get(id).is_some_and(|p| p.managed),
        COMFY => comfy_project(root, config).is_ok(),
        BROWSER => crate::installer::browser_cli(root).is_some(),
        _ => false,
    }
}

pub fn comfy_installed(root: &Path) -> bool {
    let runtime = comfy_runtime(root);
    runtime.join("p/python.exe").is_file() && runtime.join("comfy.exe").is_file()
        && runtime.join("p/Lib/site-packages/comfy_mcp/server.py").is_file()
}

pub fn status(root: &Path, config: &Config, id: &str) -> Result<(), String> {
    if !present(root, config, id) { return Err("Installa l’applicazione dal Catalogo.".into()); }
    match id {
        N8N if !has_n8n_token(root) => Err("Collega il token MCP nei dettagli di n8n.".into()),
        COMFY if !comfy_installed(root) => Err("Il connettore MCP verrà preparato al prossimo avvio di ComfyUI.".into()),
        _ => Ok(()),
    }
}

pub fn payload(root: &Path, config: &Config, id: &str) -> Result<Value, String> {
    status(root, config, id)?;
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    Ok(json!({"command":exe,"args":["--additional-mcp",id,root.to_string_lossy().as_ref()]}))
}

fn upstream(root: &Path, config: &Config, id: &str) -> Result<Value, String> {
    status(root, config, id)?;
    match id {
        N8N => Ok(json!({"url":N8N_URL,"localBearer":n8n_token(root)?})),
        COMFY => {
            let (workspace, url) = comfy_project(root, config)?;
            let runtime = comfy_runtime(root);
            let mut env = crate::workspace::app_environment(root, "comfy-mcp").map_err(|e| e.to_string())?
                .into_iter().map(|(key, value)| (key.to_owned(), json!(value.to_string_lossy()))).collect::<serde_json::Map<String, Value>>();
            env.extend([
                ("COMFY_LOCAL_URL".into(), json!(url)), ("COMFY_BIN".into(), json!(runtime.join("comfy.exe"))),
                ("PEARTO_COMFY_WORKSPACE".into(), json!(workspace)), ("NO_PROXY".into(), json!("127.0.0.1,localhost")),
                ("COMFY_NO_TELEMETRY".into(), json!("1")),
            ]);
            Ok(json!({"command":runtime.join("p/python.exe"),"cwd":workspace,
                "args":["-I","-X","utf8","-c","from comfy_mcp.server import main; main()"],"env":env}))
        }
        BROWSER => {
            let cli = crate::installer::browser_cli(root).ok_or("Installa Browser Use.")?;
            let env = crate::workspace::app_environment(root, BROWSER).map_err(|e| e.to_string())?
                .into_iter().map(|(key, value)| (key.to_owned(), json!(value.to_string_lossy()))).collect::<serde_json::Map<String, Value>>();
            Ok(json!({"command":cli,"args":["--mcp"],"env":env}))
        }
        _ => Err("Server MCP sconosciuto".into()),
    }
}

fn allowed(id: &str, tool: &str) -> bool {
    match id { COMFY => COMFY_TOOLS.contains(&tool), BROWSER => BROWSER_TOOLS.contains(&tool), N8N => true, _ => false }
}

pub fn run(root: &Path, server: &str) -> io::Result<()> {
    let mut input = io::stdin().lock();
    let mut output = io::stdout().lock();
    let mut connection = None;
    loop {
        let mut line = String::new();
        if (&mut input).take(4 * 1024 * 1024).read_line(&mut line)? == 0 { return Ok(()); }
        if !line.ends_with('\n') { return Err(io::Error::other("Richiesta MCP troppo grande")); }
        let Ok(message) = serde_json::from_str::<Value>(&line) else { continue; };
        let Some(id) = message.get("id") else { continue; };
        let method = message["method"].as_str().unwrap_or("");
        let params = &message["params"];
        let result: Result<Value, String> = match method {
            "initialize" => Ok(json!({"protocolVersion":"2025-03-26","capabilities":{"tools":{}},
                "serverInfo":{"name":format!("PeartoLauncher {server}"),"version":"1.0.0"}})),
            "ping" => Ok(json!({})),
            "tools/list" | "tools/call" => (|| {
                let config = crate::storage::read_config(&root.join("Config/settings.json")).map_err(|e| e.to_string())?;
                let tool = params["name"].as_str().unwrap_or("");
                if method == "tools/call" && (!enabled(&config, server) || !allowed(server, tool)) {
                    connection = None;
                    return Err("Collegamento MCP spento o strumento non disponibile.".into());
                }
                if connection.is_none() || server == N8N {
                    connection = Some(crate::external_mcp::Connection::new(upstream(root, &config, server)?));
                }
                let mut request = if params.is_object() { params.clone() } else { json!({}) };
                if server == COMFY && method == "tools/call" && tool == "run_workflow" {
                    if !request["arguments"].is_object() { return Err("Argomenti del workflow non validi.".into()); }
                    request["arguments"]["wait"] = json!(false);
                    request["arguments"]["confirm_spend"] = json!(false);
                }
                let mut result = connection.as_ref().unwrap().operation(method, request)?;
                if method == "tools/list" && let Some(tools) = result["tools"].as_array_mut() {
                    tools.retain(|tool| allowed(server, tool["name"].as_str().unwrap_or("")));
                }
                Ok(result)
            })(),
            _ => Err("Metodo MCP non supportato".into()),
        };
        let reply = match result {
            Ok(result) => json!({"jsonrpc":"2.0","id":id,"result":result}),
            Err(error) if method == "tools/call" => json!({"jsonrpc":"2.0","id":id,
                "result":{"isError":true,"content":[{"type":"text","text":error}]}}),
            Err(error) => json!({"jsonrpc":"2.0","id":id,"error":{"code":-32000,"message":error}}),
        };
        writeln!(output, "{reply}")?;
        output.flush()?;
    }
}

#[cfg(test)]
#[test]
fn additional_mcp_uses_private_tokens_and_enabled_registry_entries() {
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let root = std::env::temp_dir().join(format!("pearto-extra-mcp-{}-{stamp}", std::process::id()));
    fs::create_dir_all(root.join("Config")).unwrap();
    let mut config = Config::default();
    config.profiles.insert(N8N.into(), peartolauncher::Profile { managed: true, ..Default::default() });
    assert!(payload(&root, &config, N8N).is_err());
    assert!(save_n8n_token(&root, "token con spazi").is_err());
    let test_token = "fake-token-for-local-tests";
    save_n8n_token(&root, test_token).unwrap();
    assert!(!fs::read(root.join(TOKEN)).unwrap().windows(test_token.len()).any(|bytes| bytes == test_token.as_bytes()));
    assert_eq!(n8n_token(&root).unwrap(), test_token);
    let public = payload(&root, &config, N8N).unwrap();
    assert_eq!(public["args"][0], "--additional-mcp");
    assert!(!public.to_string().contains(test_token));
    assert!(!crate::mcp::bolt_servers(&root, &config).contains_key("nexus-n8n"));
    config.link_n8n = true;
    assert!(crate::mcp::bolt_servers(&root, &config).contains_key("nexus-n8n"));
    assert_eq!(upstream(&root, &config, N8N).unwrap()["url"], N8N_URL);
    assert!(allowed(COMFY, "run_workflow") && !allowed(COMFY, "launch_comfyui"));
    assert!(allowed(BROWSER, "browser_screenshot") && !allowed(BROWSER, "browser_login"));
    fs::remove_dir_all(root).unwrap();
}
