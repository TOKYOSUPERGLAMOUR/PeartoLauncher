use reqwest::blocking::Client;
use reqwest::header::{ACCEPT, CONTENT_TYPE, HeaderValue};
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Read, Write};
use std::os::windows::{
    io::{AsRawHandle, FromRawHandle, OwnedHandle},
    process::CommandExt,
};
use std::process::{Child, Command, Stdio};
use std::sync::{
    Mutex,
    atomic::{AtomicBool, Ordering},
    mpsc,
};
use std::time::{Duration, Instant};
use windows_sys::Win32::System::JobObjects::AssignProcessToJobObject;

const PROTOCOL: &str = "2025-03-26";
const SESSION_ID: &str = "Mcp-Session-Id";
const PROTOCOL_VERSION: &str = "MCP-Protocol-Version";
const MAX_REPLY: u64 = 4 * 1024 * 1024;
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(8);

/// One upstream connection per registered server and launcher tab.
pub(crate) struct Connection {
    pub(crate) spec: Value,
    higgsfield_token: Option<String>,
    retired: AtomicBool,
    session: Mutex<Option<Session>>,
}

impl Connection {
    pub(crate) fn new(spec: Value) -> Self {
        Self {
            spec,
            higgsfield_token: None,
            retired: AtomicBool::new(false),
            session: Mutex::new(None),
        }
    }

    pub(crate) fn higgsfield(token: String) -> Self {
        let mut connection = Self::new(json!({"url":crate::higgsfield::ENDPOINT}));
        connection.higgsfield_token = Some(token);
        connection
    }

    pub(crate) fn retire(&self) {
        self.retired.store(true, Ordering::Release);
    }

    pub(crate) fn operation(&self, method: &str, params: Value) -> Result<Value, String> {
        let timeout = match method {
            "tools/list" => HANDSHAKE_TIMEOUT,
            "tools/call" => Duration::from_secs(90),
            _ => return Err("Unsupported MCP operation".into()),
        };
        let mut session = self
            .session
            .lock()
            .map_err(|_| "MCP session unavailable")?;
        if self.retired.load(Ordering::Acquire) {
            return Err("MCP configuration was replaced".into());
        }
        if session.is_none() {
            *session = Some(Session::connect(&self.spec, self.higgsfield_token.as_deref())?);
        }
        if self.retired.load(Ordering::Acquire) {
            *session = None;
            return Err("MCP configuration was replaced".into());
        }
        let result = session.as_mut().unwrap().operation(method, params, timeout);
        // The next operation can reconnect after a transport failure. The
        // server could have already executed this operation, so never replay it.
        if matches!(result, Err(RpcError::Transport(_))) {
            *session = None;
        }
        result.map_err(RpcError::message)
    }
}

enum RpcError {
    Transport(String),
    Server,
}

impl RpcError {
    fn message(self) -> String {
        match self {
            Self::Transport(message) => message,
            Self::Server => "The MCP server returned an error".into(),
        }
    }
}

impl From<&str> for RpcError {
    fn from(message: &str) -> Self {
        Self::Transport(message.into())
    }
}

type RpcResult = Result<Value, RpcError>;

fn result(response: Value, id: u64) -> RpcResult {
    if response["jsonrpc"] != "2.0" || response["id"] != id {
        return Err("Invalid MCP response".into());
    }
    if response["error"].is_object() {
        return Err(RpcError::Server);
    }
    response
        .get("result")
        .cloned()
        .ok_or_else(|| "MCP response is missing result".into())
}

enum Transport {
    Http(Http),
    Stdio(StdioSession),
}

impl Transport {
    fn exchange(&mut self, message: Value, id: Option<u64>, timeout: Duration) -> RpcResult {
        match self {
            Self::Http(http) => http.exchange(message, id, timeout),
            Self::Stdio(stdio) => stdio.exchange(message, id, timeout),
        }
    }
}

struct Session {
    transport: Transport,
    next_id: u64,
}

impl Session {
    fn connect(spec: &Value, higgsfield_token: Option<&str>) -> Result<Self, String> {
        let mut transport = match spec["url"].as_str() {
            Some(url) => Transport::Http(Http::new(url, spec["localBearer"].as_str(), higgsfield_token)?),
            None => Transport::Stdio(StdioSession::new(spec)?),
        };
        let initialize = json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{
            "protocolVersion":PROTOCOL,"capabilities":{},
            "clientInfo":{"name":"PeartoLauncher MCP","version":"1.0"}
        }});
        let response = transport
            .exchange(initialize, Some(1), HANDSHAKE_TIMEOUT)
            .map_err(RpcError::message)?;
        let protocol = response["protocolVersion"]
            .as_str()
            .filter(|value| !value.is_empty())
            .ok_or("Invalid MCP handshake")?;
        if let Transport::Http(http) = &mut transport {
            http.protocol =
                HeaderValue::from_str(protocol).map_err(|_| "Invalid MCP version")?;
        }
        let initialized = json!({"jsonrpc":"2.0","method":"notifications/initialized"});
        transport
            .exchange(initialized, None, HANDSHAKE_TIMEOUT)
            .map_err(RpcError::message)?;
        Ok(Self {
            transport,
            next_id: 2,
        })
    }

    fn operation(&mut self, method: &str, params: Value, timeout: Duration) -> RpcResult {
        let id = self.next_id;
        self.next_id += 1;
        let message = json!({"jsonrpc":"2.0","id":id,"method":method,"params":params});
        self.transport.exchange(message, Some(id), timeout)
    }
}

struct Http {
    client: Client,
    url: String,
    session_id: Option<HeaderValue>,
    protocol: HeaderValue,
}

impl Http {
    fn new(url: &str, local_bearer: Option<&str>, higgsfield_token: Option<&str>) -> Result<Self, String> {
        let mut headers = reqwest::header::HeaderMap::new();
        if let Some(bearer) = higgsfield_token.or(local_bearer) {
            let parsed = reqwest::Url::parse(url).map_err(|_| "Invalid MCP URL")?;
            let permitted = if higgsfield_token.is_some() {
                url == crate::higgsfield::ENDPOINT && local_bearer.is_none()
            } else {
                parsed.host_str() == Some("127.0.0.1") && parsed.username().is_empty() && parsed.password().is_none()
            };
            if !permitted {
                return Err("Invalid MCP endpoint for these credentials".into());
            }
            let mut value = HeaderValue::from_str(&format!("Bearer {bearer}")).map_err(|_| "Invalid MCP token")?;
            value.set_sensitive(true);
            headers.insert(reqwest::header::AUTHORIZATION, value);
        }
        let client = Client::builder()
            .default_headers(headers)
            .no_proxy()
            .connect_timeout(Duration::from_secs(5))
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .build()
            .map_err(|error| error.to_string())?;
        Ok(Self {
            client,
            url: url.into(),
            session_id: None,
            protocol: HeaderValue::from_static(PROTOCOL),
        })
    }

    fn exchange(&mut self, message: Value, id: Option<u64>, timeout: Duration) -> RpcResult {
        let mut request = self
            .client
            .post(&self.url)
            .timeout(timeout)
            .header(CONTENT_TYPE, "application/json")
            .header(ACCEPT, "application/json, text/event-stream")
            .body(message.to_string());
        if id != Some(1) {
            request = request.header(PROTOCOL_VERSION, self.protocol.clone());
        }
        if let Some(session_id) = &self.session_id {
            request = request.header(SESSION_ID, session_id.clone());
        }
        let response = request
            .send()
            .map_err(|error| RpcError::Transport(format!("MCP HTTP: {error}")))?;
        if !response.status().is_success() {
            if response.status() == reqwest::StatusCode::NOT_FOUND {
                self.session_id = None;
            }
            return Err(RpcError::Transport(format!(
                "MCP HTTP {}",
                response.status()
            )));
        }
        if id == Some(1) {
            self.session_id = response
                .headers()
                .get(SESSION_ID)
                .cloned()
                .map(|mut value| {
                    value.set_sensitive(true);
                    value
                });
        }
        let Some(id) = id else {
            return Ok(Value::Null);
        };
        let sse = response
            .headers()
            .get(CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .is_some_and(|value| value.starts_with("text/event-stream"));
        let reader = BufReader::new(response.take(MAX_REPLY));
        let response = if sse {
            sse_result(reader, id)?
        } else {
            serde_json::from_reader(reader)
                .map_err(|error| RpcError::Transport(error.to_string()))?
        };
        result(response, id)
    }
}

impl Drop for Http {
    fn drop(&mut self) {
        if let Some(session_id) = self.session_id.take() {
            let request = self
                .client
                .delete(&self.url)
                .header(SESSION_ID, session_id)
                .header(PROTOCOL_VERSION, self.protocol.clone())
                .timeout(Duration::from_secs(3));
            let _ = std::thread::Builder::new()
                .name("mcp-http-close".into())
                .spawn(move || {
                    let _ = request.send();
                });
        }
    }
}

fn sse_result(mut reader: impl BufRead, id: u64) -> RpcResult {
    let mut line = String::new();
    let mut data = String::new();
    loop {
        line.clear();
        if reader
            .read_line(&mut line)
            .map_err(|error| RpcError::Transport(error.to_string()))?
            == 0
        {
            return Err("SSE stream ended without an MCP response".into());
        }
        let line = line.trim_end_matches(['\r', '\n']);
        if line.is_empty() {
            if let Ok(response) = serde_json::from_str::<Value>(&data)
                && response["id"] == id
                && response.get("method").is_none()
            {
                return Ok(response);
            }
            data.clear();
        } else if let Some(part) = line.strip_prefix("data:") {
            data.push_str(part.strip_prefix(' ').unwrap_or(part));
            data.push('\n');
        }
    }
}

struct StdioProcess {
    child: Option<Child>,
    job: Option<OwnedHandle>,
}

impl StdioProcess {
    fn new(command: &mut Command) -> Result<Self, String> {
        let job = crate::workspace::new_job().map_err(|error| format!("Job MCP: {error}"))?;
        let job = unsafe { OwnedHandle::from_raw_handle(job) };
        let mut child = command
            .spawn()
            .map_err(|error| format!("Starting MCP: {error}"))?;
        if unsafe { AssignProcessToJobObject(job.as_raw_handle(), child.as_raw_handle()) } == 0 {
            let error = std::io::Error::last_os_error();
            let _ = child.kill();
            let _ = child.wait();
            return Err(format!("Isolamento processo MCP: {error}"));
        }
        Ok(Self {
            child: Some(child),
            job: Some(job),
        })
    }
}

impl Drop for StdioProcess {
    fn drop(&mut self) {
        drop(self.job.take());
        if let Some(mut child) = self.child.take() {
            let _ = std::thread::Builder::new()
                .name("mcp-stdio-reap".into())
                .spawn(move || {
                    let _ = child.wait();
                });
        }
    }
}

type WriteMessage = (Value, mpsc::Sender<std::io::Result<()>>);

struct StdioSession {
    _process: StdioProcess,
    write: mpsc::Sender<WriteMessage>,
    read: mpsc::Receiver<Value>,
}

impl StdioSession {
    fn new(spec: &Value) -> Result<Self, String> {
        let command = spec["command"].as_str().ok_or("Missing MCP command")?;
        let args: Vec<String> =
            serde_json::from_value(spec["args"].clone()).map_err(|_| "Invalid MCP arguments")?;
        let mut command = Command::new(command);
        command
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .creation_flags(0x08000000)
            .env_clear();
        if let Some(cwd) = spec["cwd"].as_str() {
            command.current_dir(cwd);
        }
        // Pass the process environment needed for Windows startup and only the
        // additional keys supplied by the registered server.
        for key in [
            "SystemRoot",
            "WINDIR",
            "ComSpec",
            "PATH",
            "PATHEXT",
            "TEMP",
            "TMP",
            "USERPROFILE",
            "APPDATA",
            "LOCALAPPDATA",
            "HOME",
        ] {
            if let Some(value) = std::env::var_os(key) {
                command.env(key, value);
            }
        }
        if let Some(env) = spec["env"].as_object() {
            command.envs(
                env.iter()
                    .filter_map(|(key, value)| Some((key, value.as_str()?))),
            );
        }
        let mut process = StdioProcess::new(&mut command)?;
        let child = process.child.as_mut().unwrap();
        let mut stdin = child.stdin.take().ok_or("Missing MCP stdin")?;
        let stdout = child.stdout.take().ok_or("Missing MCP stdout")?;
        let (write, writes) = mpsc::channel::<WriteMessage>();
        let (messages, read) = mpsc::sync_channel(32);
        std::thread::Builder::new()
            .name("mcp-stdio-write".into())
            .spawn(move || {
                while let Ok((message, done)) = writes.recv() {
                    let outcome = writeln!(stdin, "{message}").and_then(|_| stdin.flush());
                    let failed = outcome.is_err();
                    let _ = done.send(outcome);
                    if failed {
                        break;
                    }
                }
            })
            .map_err(|error| error.to_string())?;
        std::thread::Builder::new()
            .name("mcp-stdio-read".into())
            .spawn(move || {
                let mut reader = BufReader::new(stdout);
                let mut line = Vec::new();
                while let Ok(size) = (&mut reader)
                    .take(MAX_REPLY + 1)
                    .read_until(b'\n', &mut line)
                {
                    if size == 0 || size as u64 > MAX_REPLY {
                        break;
                    }
                    if let Ok(message) = serde_json::from_slice::<Value>(&line)
                        && message.get("id").is_some()
                        && messages.send(message).is_err()
                    {
                        break;
                    }
                    line.clear();
                }
            })
            .map_err(|error| error.to_string())?;
        Ok(Self {
            _process: process,
            write,
            read,
        })
    }

    fn send(&self, message: Value, until: Instant) -> Result<(), RpcError> {
        let (tx, rx) = mpsc::channel();
        self.write
            .send((message, tx))
            .map_err(|_| "Failed to send MCP request")?;
        rx.recv_timeout(until.saturating_duration_since(Instant::now()))
            .map_err(|_| "The MCP server timed out or its process ended")?
            .map_err(|_| "Failed to send MCP request".into())
    }

    fn exchange(&mut self, message: Value, id: Option<u64>, timeout: Duration) -> RpcResult {
        let until = Instant::now() + timeout;
        self.send(message, until)?;
        let Some(id) = id else {
            return Ok(Value::Null);
        };
        loop {
            let timeout = until
                .checked_duration_since(Instant::now())
                .ok_or("The MCP server timed out or its process ended")?;
            let response = self
                .read
                .recv_timeout(timeout)
                .map_err(|_| "The MCP server timed out or its process ended")?;
            match response["method"].as_str() {
                Some("ping") => self.send(json!({"jsonrpc":"2.0","id":response["id"],"result":{}}), until)?,
                Some(_) => self.send(json!({"jsonrpc":"2.0","id":response["id"],"error":{"code":-32601,"message":"Method not found"}}), until)?,
                None if response["id"] == id => return result(response, id),
                None => {}
            }
        }
    }
}
