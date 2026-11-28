use peartolauncher::Config;
use serde_json::{Value, json};
use std::{
    env,
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::atomic::AtomicBool,
};
use windows_sys::Win32::System::Threading::{CREATE_NEW_CONSOLE, CREATE_NO_WINDOW};

mod install;
pub use install::install;

#[derive(Clone, Copy)]
pub enum Agent {
    Claude,
    Grok,
}

pub const AGENTS: [Agent; 2] = [Agent::Claude, Agent::Grok];
pub const SKILL_TARGETS: [&str; AGENTS.len()] = [Agent::Claude.id(), Agent::Grok.id()];

#[derive(Clone, Copy)]
pub enum Operation {
    Open,
    Login,
    Logout,
}

impl Agent {
    pub const fn id(self) -> &'static str {
        match self { Self::Claude => "claude-code", Self::Grok => "grok-build" }
    }

    pub fn title(self) -> &'static str {
        match self { Self::Claude => "Claude Code", Self::Grok => "Grok Build" }
    }

    pub fn program(self) -> &'static str {
        match self { Self::Claude => "claude.exe", Self::Grok => "grok.exe" }
    }

    pub fn managed_program(self, root: &Path) -> PathBuf {
        root.join("Apps").join(self.id()).join("Runtime").join(self.program())
    }

    fn connection_marker(self) -> String { format!("Apps/{}/State/.pearto-connected", self.id()) }

    pub fn connected(self, root: &Path) -> bool {
        let path = root.join(self.connection_marker());
        matches!(crate::skills::checked(root, &path), Ok(true)) && path.is_file()
    }

    pub fn save_connection(self, root: &Path, connected: bool) -> Result<(), String> {
        let relative = self.connection_marker();
        if connected {
            return crate::chatgpt::atomic_write(root, &relative, b"connected\n");
        }
        let path = root.join(relative);
        if crate::skills::checked(root, &path)? {
            std::fs::remove_file(path).map_err(|error| error.to_string())?;
        }
        Ok(())
    }

    pub fn matches_program(self, path: &Path) -> bool {
        path.is_absolute() && path.is_file()
            && path.file_name().is_some_and(|name| name.eq_ignore_ascii_case(self.program()))
    }

    pub fn executable(self, root: &Path, config: &Config) -> Option<PathBuf> {
        if let Some(saved) = config.cloud_agent_programs.get(self.id()) {
            let path = crate::workspace::resolve(root, saved);
            if self.matches_program(&path) { return Some(path); }
        }
        let managed = self.managed_program(root);
        if matches!(crate::skills::checked(root, &managed), Ok(true)) && self.matches_program(&managed) {
            return Some(managed);
        }
        let local_bin = match self {
            Self::Claude => ".local/bin",
            Self::Grok => ".grok/bin",
        };
        let user_bin = env::var_os("USERPROFILE").map(|home| PathBuf::from(home).join(local_bin));
        let winget = env::var_os("LOCALAPPDATA").map(|home| PathBuf::from(home).join("Microsoft/WinGet/Links"));
        let path = env::var_os("PATH").unwrap_or_default();
        user_bin.into_iter().chain(winget).chain(env::split_paths(&path))
            .map(|dir| dir.join(self.program()))
            .find(|path| self.matches_program(path))
    }
}

fn mcp_document(
    root: &Path,
    launcher: &Path,
    registry: Vec<crate::mcp::SharedServer>,
) -> Value {
    let servers: serde_json::Map<String, Value> = registry.into_iter().filter_map(|row| {
        if !row.enabled || row.name == crate::higgsfield::ID { return None; }
        let mut payload = row.payload.ok()?;
        if payload.get("cwd").is_some() {
            payload = json!({
                "command": launcher.to_str()?,
                "args": ["--shared-mcp-stdio", root.to_str()?, row.name.as_str()],
            });
        }
        payload["type"] = json!(if payload.get("url").is_some() { "http" } else { "stdio" });
        Some((format!("nexus-{}", row.name), payload))
    }).collect();
    json!({ "mcpServers": servers })
}

pub fn start(
    root: &Path,
    config: &Config,
    agent: Agent,
    operation: Operation,
    executable: &Path,
) -> Result<Child, String> {
    let state = crate::skills::state_dir(root, agent.id());
    let relative = format!("Apps/{}/Workspace", agent.id());
    let workspace = root.join(&relative);
    for folder in [&state, &workspace] {
        crate::storage::managed_dir(root, folder).map_err(|error| error.to_string())?;
    }
    crate::skills::checked(root, &state.join("skills"))?;
    let mut command = Command::new(executable);
    command.current_dir(&workspace).creation_flags(CREATE_NEW_CONSOLE);
    match agent {
        Agent::Claude => { command.env("CLAUDE_CONFIG_DIR", &state); }
        Agent::Grok => { command.env("GROK_HOME", &state); }
    }
    match operation {
        Operation::Open => {
            let launcher = env::current_exe().map_err(|error| error.to_string())?;
            let document = mcp_document(root, &launcher, crate::mcp::shared_registry(root, config));
            // Claude reads an explicit session file. Grok imports the project
            // .mcp.json through its documented Claude compatibility layer.
            let filename = match agent {
                Agent::Claude => "pearto-mcp.json",
                Agent::Grok => ".mcp.json",
            };
            let file = format!("{relative}/{filename}");
            let bytes = serde_json::to_vec_pretty(&document).map_err(|error| error.to_string())?;
            crate::chatgpt::atomic_write(root, &file, &bytes)?;
            if matches!(agent, Agent::Claude) {
                command.arg("--mcp-config").arg(root.join(file));
            }
        }
        Operation::Login | Operation::Logout => {
            if matches!(agent, Agent::Claude) { command.arg("auth"); }
            command.arg(if matches!(operation, Operation::Login) { "login" } else { "logout" });
        }
    }
    command.spawn().map_err(|error| error.to_string())
}

// Claude and Grok's common stdio format has no working-directory field.
// Resolve the requested server against the enabled registry before spawning it.
pub fn run_stdio(root: &Path, name: &str) -> Result<(), String> {
    let path = root.join("Config/settings.json");
    crate::skills::checked(root, &path)?;
    let config = crate::storage::read_config(&path).map_err(|error| error.to_string())?;
    let entry = crate::mcp::shared_registry(root, &config).into_iter()
        .find(|row| row.name == name && row.enabled).ok_or("MCP is disabled or missing")?;
    let payload = entry.payload?;
    let cwd = payload["cwd"].as_str().ok_or("Missing MCP working directory")?;
    let program = payload["command"].as_str().ok_or("Missing MCP executable")?;
    let mut command = Command::new(program);
    command.current_dir(cwd).creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::inherit()).stdout(Stdio::inherit()).stderr(Stdio::inherit());
    if let Some(args) = payload["args"].as_array() {
        for arg in args { command.arg(arg.as_str().ok_or("Invalid MCP argument")?); }
    }
    if let Some(env) = payload["env"].as_object() {
        for (key, value) in env { command.env(key, value.as_str().ok_or("Invalid MCP environment")?); }
    }
    crate::workspace::run_setup(&mut command, &AtomicBool::new(false)).map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mcp::SharedServer;

    #[test]
    fn shared_document_uses_only_enabled_valid_servers() {
        let root = Path::new(r"C:\Pearto Launcher\Data");
        let launcher = Path::new(r"C:\Pearto Launcher\PeartoLauncher.exe");
        let rows = vec![
            SharedServer { name: "open".into(), enabled: true,
                payload: Ok(json!({"url":"http://127.0.0.1:8000/mcp"})) },
            SharedServer { name: "closed".into(), enabled: false,
                payload: Ok(json!({"url":"http://127.0.0.1:8001/mcp"})) },
            SharedServer { name: "invalid".into(), enabled: true, payload: Err("invalid".into()) },
            SharedServer { name: "stdio".into(), enabled: true,
                payload: Ok(json!({"command":"node.exe","args":["mcp.js"],"env":{"MODE":"stdio"}})) },
            SharedServer { name: "workspace".into(), enabled: true,
                payload: Ok(json!({"command":"python.exe","cwd":"work","args":["mcp.py"]})) },
        ];
        let doc = mcp_document(root, launcher, rows);
        let servers = doc["mcpServers"].as_object().unwrap();
        assert_eq!(servers.len(), 3);
        assert_eq!(servers["nexus-open"]["type"], "http");
        assert_eq!(servers["nexus-stdio"]["env"]["MODE"], "stdio");
        assert_eq!(servers["nexus-workspace"]["command"], launcher.to_str().unwrap());
        assert_eq!(servers["nexus-workspace"]["args"], json!(["--shared-mcp-stdio",root,"workspace"]));
    }
}
