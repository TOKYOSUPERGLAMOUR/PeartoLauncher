pub mod oauth;

use serde_json::{Value, json};
use std::{fs, io, path::Path};

pub const ID: &str = "higgsfield";
pub const ENDPOINT: &str = "https://mcp.higgsfield.ai/mcp";
const TOOLS: &[&str] = &[
    "balance",
    "models_explore",
    "generate_image",
    "generate_video",
    "job_status",
    "jobs_wait",
    "job_display",
    "show_generations",
    "show_medias",
    "media_import_url",
];

pub fn payload(root: &Path) -> Result<Value, String> {
    if !oauth::connected(root) {
        return Err("Connect Higgsfield.".into());
    }
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    Ok(json!({"command":exe,"args":["--higgsfield-mcp",root.to_string_lossy()]}))
}

pub fn run(root: &Path) -> io::Result<()> {
    let mut connection = None;
    let mut previous_token = String::new();
    crate::additional_mcp::serve("Higgsfield", |method, params| {
        if method == "tools/call"
            && !params["name"]
                .as_str()
                .is_some_and(|name| TOOLS.contains(&name))
        {
            return Err("Higgsfield tool unavailable in the launcher.".into());
        }
        let settings = root.join("Config/settings.json");
        crate::skills::checked(root, &settings)?;
        let config = crate::storage::read_config(&settings).map_err(|err| err.to_string())?;
        if !config.link_higgsfield {
            connection = None;
            previous_token.clear();
            return Err("Turn on Higgsfield MCP in Account.".into());
        }
        let token = oauth::access_token(root)?;
        if connection.is_none() || token != previous_token {
            connection = Some(crate::external_mcp::Connection::higgsfield(token.clone()));
            previous_token = token;
        }
        let params = if params.is_object() {
            params.clone()
        } else {
            json!({})
        };
        let mut result = connection.as_ref().unwrap().operation(method, params)?;
        if method == "tools/list"
            && let Some(tools) = result["tools"].as_array_mut()
        {
            tools.retain(|tool| {
                tool["name"]
                    .as_str()
                    .is_some_and(|name| TOOLS.contains(&name))
            });
        }
        Ok(result)
    })
}

pub fn prepare_comfy_nodes(root: &Path, cwd: &Path) -> Result<(), String> {
    let comfy = if cwd.join("ComfyUI/main.py").is_file() {
        cwd.join("ComfyUI")
    } else {
        cwd.to_owned()
    };
    let main = comfy.join("main.py");
    if !crate::skills::checked(root, &main)? || !main.is_file() {
        return Err("Managed ComfyUI directory not found.".into());
    }
    let folder = comfy.join("custom_nodes/pearto_higgsfield");
    let marker = folder.join(".pearto-managed");
    let script = folder.join("__init__.py");
    let managed = b"PeartoLauncher Higgsfield\n";
    if crate::skills::checked(root, &folder)?
        && (!crate::skills::checked(root, &marker)?
            || !fs::read(&marker).is_ok_and(|bytes| bytes == managed))
    {
        return Err(
            "The Higgsfield nodes directory is already in use by another installation.".into(),
        );
    }
    crate::storage::managed_dir(root, &folder).map_err(|e| e.to_string())?;
    let write = |path: &Path, content: &[u8]| -> Result<(), String> {
        let relative = path
            .strip_prefix(root)
            .map_err(|e| e.to_string())?
            .to_str()
            .ok_or("Invalid node path.")?;
        if crate::skills::checked(root, path)? && fs::read(path).is_ok_and(|body| body == content) {
            return Ok(());
        }
        crate::chatgpt::atomic_write(root, relative, content)
    };
    write(&marker, managed)?;
    write(&script, include_bytes!("higgsfield_nodes.py"))
}
