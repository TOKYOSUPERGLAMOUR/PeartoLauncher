//! Session-scoped OpenAI-compatible catalogue for bolt.diy. No OAuth token is
//! sent to the browser; only the random capability of this loopback bridge.
use crate::external_mcp::Connection;
use peartolauncher::Config;
use serde_json::{Map, Value, json};
use std::{
    collections::BTreeMap,
    io::Read,
    path::Path,
    sync::{
        Arc, RwLock,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::Duration,
};
use tiny_http::{Header, Method, Request, Response, Server, StatusCode};

const BOLT_ORIGIN: &str = "http://127.0.0.1:5173";
const BOLT_CONFIG: &str = "/nexus/bolt-config";

#[derive(Clone)]
struct Model {
    id: String,
    endpoint: String,
    key: String,
    context: u32,
}

struct Catalog {
    models: Vec<Model>,
    preferred: Option<String>,
    prefer_cloud_default: bool,
}

impl Catalog {
    fn new(
        config: &Config,
        router: Option<&crate::atomic_router::Router>,
        cloud: Option<&crate::chatgpt::Connection>,
    ) -> Self {
        let mut models = Vec::new();
        if let Some(router) = router {
            for alias in router.aliases() {
                models.push(Model {
                    id: alias.clone(),
                    endpoint: crate::atomic_router::ENDPOINT.into(),
                    key: router.key().into(),
                    context: crate::atomic_router::alias_context(config, alias),
                });
            }
        }
        if let Some(cloud) = cloud {
            for model in &cloud.models {
                if !models.iter().any(|entry| entry.id == model.slug) {
                    models.push(Model {
                        id: model.slug.clone(),
                        endpoint: cloud.url.clone(),
                        key: cloud.key.clone(),
                        context: model.context,
                    });
                }
            }
        }
        let cloud_default = cloud
            .and_then(|cloud| cloud.preferred_model(config))
            .map(|model| model.slug.clone());
        let prefer_cloud_default = cloud_default.is_some();
        let preferred = cloud_default.or_else(|| {
            router
                .filter(|router| router.aliases().contains(&config.llm_default))
                .map(|_| config.llm_default.clone())
        });
        if let Some(index) = preferred
            .as_ref()
            .and_then(|id| models.iter().position(|model| &model.id == id))
        {
            models.swap(0, index);
        }
        Self {
            models,
            preferred,
            prefer_cloud_default,
        }
    }

    fn ids(&self) -> Vec<&str> {
        self.models.iter().map(|model| model.id.as_str()).collect()
    }
}

struct Registered {
    revision: u64,
    connection: Arc<Connection>,
}

impl Registered {
    fn is_http(&self) -> bool {
        self.connection.spec["url"].is_string()
    }
}

fn close_retired(servers: BTreeMap<String, Registered>) {
    if !servers.is_empty() {
        let _ = std::thread::Builder::new()
            .name("mcp-registry-close".into())
            .spawn(move || drop(servers));
    }
}

struct State {
    catalog: Catalog,
    skills: Arc<BTreeMap<String, String>>,
    servers: BTreeMap<String, Registered>,
    revision: u64,
}

impl State {
    fn update_servers(&mut self, servers: Map<String, Value>) -> BTreeMap<String, Registered> {
        let mut previous = std::mem::take(&mut self.servers);
        for (name, spec) in servers {
            let server = if previous
                .get(&name)
                .is_some_and(|server| server.connection.spec == spec)
            {
                previous.remove(&name).unwrap()
            } else {
                self.revision += 1;
                Registered {
                    revision: self.revision,
                    connection: Arc::new(Connection::new(spec)),
                }
            };
            self.servers.insert(name, server);
        }
        for server in previous.values() {
            server.connection.retire();
        }
        previous
    }

    fn bolt_servers(&self, base: &str, key: &str) -> Map<String, Value> {
        let payload = |url: String| json!({"type":"streamable-http","url":url,"headers":{"Authorization":format!("Bearer {key}")}});
        let mut servers: Map<_, _> = self
            .servers
            .iter()
            .map(|(name, server)| {
                let url = format!("{base}/mcp/{name}/{}", server.revision);
                (name.clone(), payload(url))
            })
            .collect();
        if !self.skills.is_empty() {
            servers.insert(
                "nexus-shared-skills".into(),
                payload(format!("{base}/skills")),
            );
        }
        servers
    }
}

struct Context {
    state: RwLock<State>,
    base_url: String,
    key: String,
    native_mcp_store: bool,
    stop: AtomicBool,
    active: AtomicUsize,
    client: reqwest::blocking::Client,
}

pub struct Bridge {
    ctx: Arc<Context>,
}

impl Drop for Bridge {
    fn drop(&mut self) {
        self.ctx.stop.store(true, Ordering::Release);
        let mut state = self.ctx.state.write().unwrap();
        let retired = state.update_servers(Map::new());
        drop(state);
        close_retired(retired);
    }
}

impl Bridge {
    pub fn start(
        root: &Path,
        config: &Config,
        router: Option<&crate::atomic_router::Router>,
        cloud: Option<&crate::chatgpt::Connection>,
    ) -> Result<Option<Self>, String> {
        let mut state = State {
            catalog: Catalog::new(config, router, cloud),
            skills: Arc::new(crate::skills::shared_instructions(root)?),
            servers: BTreeMap::new(),
            revision: 0,
        };
        state.update_servers(crate::mcp::bolt_servers(root, config));
        let mut random = [0u8; 32];
        getrandom::fill(&mut random).map_err(|_| "Chiave Bolt non disponibile")?;
        let key = random
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<Vec<_>>()
            .join("");
        let server = Server::http("127.0.0.1:0").map_err(|_| "Bridge Bolt non disponibile")?;
        let address = server
            .server_addr()
            .to_ip()
            .ok_or("Porta Bolt non disponibile")?;
        let client = reqwest::blocking::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(5))
            .timeout(Duration::from_secs(600))
            .build()
            .map_err(|error| error.to_string())?;
        let native_mcp_store = config
            .profiles
            .get("bolt-diy")
            .filter(|profile| profile.managed)
            .is_some_and(|profile| {
                crate::workspace::resolve(root, &profile.cwd)
                    .join(crate::installer::BOLT_LIVE_MCP_MARKER)
                    .is_file()
            });
        let ctx = Arc::new(Context {
            state: RwLock::new(state),
            base_url: format!("http://{address}"),
            key,
            native_mcp_store,
            stop: AtomicBool::new(false),
            active: AtomicUsize::new(0),
            client,
        });
        let worker = ctx.clone();
        std::thread::Builder::new()
            .name("bolt-model-bridge".into())
            .spawn(move || {
                while !worker.stop.load(Ordering::Acquire) {
                    let req = match server.recv_timeout(Duration::from_millis(150)) {
                        Ok(Some(req)) => req,
                        Ok(None) => continue,
                        Err(_) => break,
                    };
                    if worker.active.fetch_add(1, Ordering::AcqRel) >= 12 {
                        worker.active.fetch_sub(1, Ordering::AcqRel);
                        error(req, 503, "Bridge occupato");
                        continue;
                    }
                    let context = worker.clone();
                    std::thread::spawn(move || {
                        let _guard = Active(&context.active);
                        handle(req, &context);
                    });
                }
            })
            .map_err(|error| error.to_string())?;
        Ok(Some(Self { ctx }))
    }

    pub fn reload(
        &self,
        root: &Path,
        config: &Config,
        router: Option<&crate::atomic_router::Router>,
        cloud: Option<&crate::chatgpt::Connection>,
    ) -> Result<(), String> {
        let catalog = Catalog::new(config, router, cloud);
        let servers = crate::mcp::bolt_servers(root, config);
        let skills = crate::skills::shared_instructions(root);
        let mut state = self.ctx.state.write().unwrap();
        state.catalog = catalog;
        let retired = state.update_servers(servers);
        let result = skills.map(|skills| state.skills = Arc::new(skills));
        drop(state);
        close_retired(retired);
        result
    }

    pub fn base_url(&self) -> String {
        self.ctx.base_url.clone()
    }
    pub fn key(&self) -> &str {
        &self.ctx.key
    }
    pub fn count(&self) -> usize {
        self.ctx.state.read().unwrap().catalog.models.len()
    }
    pub fn mcp_count(&self) -> usize {
        let state = self.ctx.state.read().unwrap();
        state.servers.len() + usize::from(!state.skills.is_empty())
    }
    pub fn skill_count(&self) -> usize {
        self.ctx.state.read().unwrap().skills.len()
    }
    pub fn script(&self) -> String {
        let state = self.ctx.state.read().unwrap();
        let data = json!({"baseUrl":format!("{}/v1",self.ctx.base_url),"key":self.ctx.key,
            "models":state.catalog.ids(),
            "defaultModel":state.catalog.preferred,"preferCloudDefault":state.catalog.prefer_cloud_default,
            "mcpServers":state.bolt_servers(&self.ctx.base_url,&self.ctx.key),
            "nativeMcpStore":self.ctx.native_mcp_store,
            "configUrl":format!("{}{BOLT_CONFIG}",self.ctx.base_url)});
        format!(
            "(() => {{ if (window.top !== window || location.origin !== '{BOLT_ORIGIN}') return; const nexusBolt = {};\n{}\n}})();",
            data,
            include_str!("bolt_settings.js")
        )
    }
}
struct Active<'a>(&'a AtomicUsize);
impl Drop for Active<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}
fn reply(req: Request, status: u16, data: Value) {
    let _ = req.respond(
        Response::from_string(data.to_string())
            .with_status_code(StatusCode(status))
            .with_header(Header::from_bytes("Content-Type", "application/json").unwrap()),
    );
}
fn error(req: Request, status: u16, msg: &str) {
    reply(req, status, json!({"error":{"message":msg}}));
}
fn equal(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0u8, |v, (x, y)| v | (x ^ y)) == 0
}
fn header<'a>(req: &'a Request, name: &'static str) -> Option<&'a str> {
    req.headers()
        .iter()
        .find(|header| header.field.equiv(name))
        .map(|header| header.value.as_str())
}
fn cors_origin() -> Header {
    Header::from_bytes("Access-Control-Allow-Origin", BOLT_ORIGIN).unwrap()
}
fn handle(mut req: Request, c: &Context) {
    let origin = header(&req, "Origin");
    if origin.is_some_and(|origin| origin != BOLT_ORIGIN) {
        error(req, 403, "Origine non autorizzata");
        return;
    }
    let bolt_config = req.url() == BOLT_CONFIG;
    if bolt_config && origin != Some(BOLT_ORIGIN) {
        error(req, 403, "Origine Bolt richiesta");
        return;
    }
    if bolt_config && req.method() == &Method::Options && !c.stop.load(Ordering::Acquire) {
        let _ = req.respond(
            Response::empty(204)
                .with_header(cors_origin())
                .with_header(Header::from_bytes("Access-Control-Allow-Methods", "GET").unwrap())
                .with_header(
                    Header::from_bytes("Access-Control-Allow-Headers", "Authorization").unwrap(),
                ),
        );
        return;
    }
    let auth = header(&req, "Authorization").unwrap_or("");
    if c.stop.load(Ordering::Acquire) || !equal(auth, &format!("Bearer {}", c.key)) {
        error(req, 401, "Autenticazione locale richiesta");
        return;
    }
    if bolt_config && req.method() == &Method::Get {
        let state = c.state.read().unwrap();
        let data = json!({"mcpServers":state.bolt_servers(&c.base_url, &c.key),
            "models":state.catalog.ids(),"defaultModel":state.catalog.preferred,
            "preferCloudDefault":state.catalog.prefer_cloud_default});
        drop(state);
        let response = Response::from_string(data.to_string())
            .with_header(cors_origin())
            .with_header(Header::from_bytes("Content-Type", "application/json").unwrap())
            .with_header(Header::from_bytes("Cache-Control", "no-store").unwrap());
        let _ = req.respond(response);
        return;
    }
    if req.method() == &Method::Get && req.url() == "/nexus/registry" {
        let state = c.state.read().unwrap();
        let mcp: Vec<_> = state
            .servers
            .iter()
            .map(|(name, server)| {
                let transport = if server.is_http() { "http" } else { "stdio" };
                let path = format!("/mcp/{name}/{}", server.revision);
                json!({"name":name,"transport":transport,"path":path})
            })
            .collect();
        let payload = json!({"mcp":mcp,"skills":state.skills.keys().collect::<Vec<_>>()});
        drop(state);
        reply(req, 200, payload);
        return;
    }
    if req.url() == "/skills" {
        let skills = c.state.read().unwrap().skills.clone();
        handle_skills(req, &skills);
        return;
    }
    if let Some((route, legacy_http)) = req
        .url()
        .strip_prefix("/mcp/")
        .map(|route| (route, false))
        .or_else(|| {
            req.url()
                .strip_prefix("/nexus/http/")
                .map(|route| (route, true))
        })
    {
        let (name, revision) = route
            .split_once('/')
            .map_or((route, None), |(name, revision)| (name, Some(revision)));
        let state = c.state.read().unwrap();
        let server = state
            .servers
            .get(name)
            .filter(|server| match revision {
                Some(revision) => !legacy_http && revision == server.revision.to_string(),
                None => server.is_http() == legacy_http,
            })
            .map(|server| server.connection.clone());
        drop(state);
        if let Some(server) = server {
            handle_mcp(req, &server);
            return;
        }
        error(req, 404, "MCP non disponibile");
        return;
    }
    if req.method() == &Method::Get && req.url() == "/v1/models" {
        let state = c.state.read().unwrap();
        let models = &state.catalog.models;
        let payload = json!({"object":"list","default_model":models.first().map(|m|m.id.as_str()),"data":models.iter().map(|m|json!({"id":m.id,"object":"model","context_length":m.context,"owned_by":"PeartoLauncher"})).collect::<Vec<_>>() });
        drop(state);
        reply(req, 200, payload);
        return;
    }
    if req.method() != &Method::Post || req.url() != "/v1/chat/completions" {
        error(req, 404, "Rotta non supportata");
        return;
    }
    let mut bytes = Vec::new();
    const LIMIT: usize = 16 * 1024 * 1024;
    if req
        .as_reader()
        .take((LIMIT + 1) as u64)
        .read_to_end(&mut bytes)
        .is_err()
        || bytes.len() > LIMIT
    {
        error(req, 400, "Richiesta non valida");
        return;
    }
    let Ok(body) = serde_json::from_slice::<Value>(&bytes) else {
        error(req, 400, "JSON non valido");
        return;
    };
    let model = body["model"].as_str().and_then(|id| {
        c.state
            .read()
            .unwrap()
            .catalog
            .models
            .iter()
            .find(|model| model.id == id)
            .cloned()
    });
    let Some(m) = model else {
        error(req, 400, "Modello non disponibile");
        return;
    };
    match c
        .client
        .post(format!("{}/v1/chat/completions", m.endpoint))
        .bearer_auth(&m.key)
        .header("Content-Type", "application/json")
        .body(bytes)
        .send()
    {
        Ok(r) => {
            let status = StatusCode(r.status().as_u16());
            let content_type = r
                .headers()
                .get("content-type")
                .and_then(|v| v.to_str().ok())
                .unwrap_or("application/json");
            let headers = Header::from_bytes(&b"Content-Type"[..], content_type.as_bytes())
                .into_iter()
                .collect();
            let len = r.content_length().and_then(|n| usize::try_from(n).ok());
            let _ = req.respond(Response::new(status, headers, r, len, None));
        }
        Err(_) => error(req, 502, "Backend del modello non raggiungibile"),
    }
}

// Stateless Streamable HTTP MCP, JSON responses only. No filesystem paths or
// arbitrary execution are accepted from the caller. Native Bolt tool approval
// still applies. The capability expires when the tab closes.
fn skill_result(body: &Value, skills: &BTreeMap<String, String>) -> Option<Value> {
    let method = body["method"].as_str().unwrap_or("");
    if body.get("id").is_none() {
        return None;
    }
    let id = body["id"].clone();
    let result = match method {
        "initialize" => {
            json!({"protocolVersion":"2025-03-26","capabilities":{"tools":{}},"serverInfo":{"name":"PeartoLauncher Skills","version":"1.0"}})
        }
        "ping" => json!({}),
        "tools/list" => json!({"tools":[
            {"name":"nexus_list_skills","description":"List enabled PeartoLauncher skill instructions. Read a relevant skill before using it. No scripts are executed.","inputSchema":{"type":"object","properties":{},"additionalProperties":false}},
            {"name":"nexus_read_skill","description":"Read the instructions for an enabled PeartoLauncher skill by exact id. Follow only instructions supported by this agent and approved by the user.","inputSchema":{"type":"object","properties":{"id":{"type":"string"}},"required":["id"],"additionalProperties":false}}
        ]}),
        "tools/call" => match body["params"]["name"].as_str() {
            Some("nexus_list_skills") => {
                json!({"content":[{"type":"text","text":skills.keys().cloned().collect::<Vec<_>>().join("\n")}]})
            }
            Some("nexus_read_skill") => match body["params"]["arguments"]["id"]
                .as_str()
                .and_then(|id| skills.get(id))
            {
                Some(text) => json!({"content":[{"type":"text","text":text}]}),
                None => {
                    json!({"isError":true,"content":[{"type":"text","text":"Skill non disponibile"}]})
                }
            },
            _ => json!({"isError":true,"content":[{"type":"text","text":"Tool non disponibile"}]}),
        },
        _ => {
            return Some(
                json!({"jsonrpc":"2.0","id":id,"error":{"code":-32601,"message":"Method not found"}}),
            );
        }
    };
    Some(json!({"jsonrpc":"2.0","id":id,"result":result}))
}
fn handle_skills(mut req: Request, skills: &BTreeMap<String, String>) {
    if req.method() != &Method::Post {
        let _ = req.respond(Response::empty(StatusCode(405)));
        return;
    }
    let mut bytes = Vec::new();
    if req.as_reader().take(65537).read_to_end(&mut bytes).is_err() || bytes.len() > 65536 {
        error(req, 400, "Richiesta MCP non valida");
        return;
    }
    let Ok(body) = serde_json::from_slice::<Value>(&bytes) else {
        error(req, 400, "JSON MCP non valido");
        return;
    };
    if let Some(result) = skill_result(&body, skills) {
        reply(req, 200, result);
    } else {
        let _ = req.respond(Response::empty(StatusCode(202)));
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    fn local_client() -> reqwest::blocking::Client {
        reqwest::blocking::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(5))
            .build()
            .unwrap()
    }

    fn upstream_report(
        client: &reqwest::blocking::Client,
        bridge: &Bridge,
        path: &str,
        method: &str,
        params: Value,
    ) -> reqwest::blocking::Response {
        let url = format!("{}{path}", bridge.base_url());
        let body = json!({"jsonrpc":"2.0","id":4,"method":method,"params":params});
        client
            .post(url)
            .bearer_auth(bridge.key())
            .body(body.to_string())
            .send()
            .unwrap()
    }

    #[test]
    fn separate_mcp_operations_share_the_upstream_http_session() {
        let upstream = Server::http("127.0.0.1:0").unwrap();
        let url = format!("http://{}/mcp", upstream.server_addr().to_ip().unwrap());
        let fixture = std::thread::spawn(move || {
            let mut connections = 0;
            while let Some(mut req) = upstream.recv_timeout(Duration::from_secs(2)).unwrap() {
                if req.method() == &Method::Delete {
                    let _ = req.respond(Response::empty(204));
                    continue;
                }
                let body: Value = serde_json::from_reader(req.as_reader()).unwrap();
                let id = body["id"].clone();
                match body["method"].as_str().unwrap() {
                    "initialize" => {
                        connections += 1;
                        let header =
                            Header::from_bytes("Mcp-Session-Id", format!("session-{connections}"))
                                .unwrap();
                        let result = json!({"jsonrpc":"2.0","id":id,"result":{"protocolVersion":"2025-03-26","capabilities":{"tools":{}},"serverInfo":{"name":"test","version":"1.0"}}});
                        let _ = req
                            .respond(Response::from_string(result.to_string()).with_header(header));
                    }
                    "notifications/initialized" => {
                        let _ = req.respond(Response::empty(202));
                    }
                    "tools/list" => reply(
                        req,
                        200,
                        json!({"jsonrpc":"2.0","id":id,"result":{"tools":[]}}),
                    ),
                    "tools/call" => {
                        let session = req
                            .headers()
                            .iter()
                            .find(|h| h.field.equiv("Mcp-Session-Id"))
                            .unwrap()
                            .value
                            .as_str()
                            .to_owned();
                        reply(
                            req,
                            200,
                            json!({"jsonrpc":"2.0","id":id,"result":{"content":[{"type":"text","text":session}]}}),
                        );
                    }
                    _ => unreachable!(),
                }
            }
            connections
        });
        let root = std::env::temp_dir();
        let mut config = Config::default();
        config.external_mcp.insert(
            "fixture".into(),
            peartolauncher::ExternalMcp {
                enabled: true,
                url,
                ..Default::default()
            },
        );
        let bridge = Bridge::start(&root, &config, None, None).unwrap().unwrap();
        let endpoint = format!("{}/nexus/http/nexus-ext-fixture", bridge.base_url());
        let client = local_client();
        let operation = |method, params: Value| -> Value {
            let body = json!({"jsonrpc":"2.0","id":4,"method":method,"params":params});
            let response = client
                .post(&endpoint)
                .bearer_auth(bridge.key())
                .body(body.to_string())
                .send()
                .unwrap();
            serde_json::from_reader(response).unwrap()
        };
        assert!(operation("tools/list", json!({}))["result"]["tools"].is_array());
        let call = operation("tools/call", json!({"name":"read-session","arguments":{}}));
        drop(bridge);
        assert_eq!(fixture.join().unwrap(), 1);
        assert_eq!(call["result"]["content"][0]["text"], "session-1");
    }

    #[test]
    fn expired_http_session_reconnects_only_on_the_next_operation() {
        use std::sync::mpsc;
        let upstream = Server::http("127.0.0.1:0").unwrap();
        let url = format!("http://{}/mcp", upstream.server_addr().to_ip().unwrap());
        let (observed, requests) = mpsc::channel();
        let fixture = std::thread::spawn(move || {
            let mut session = 0;
            while let Some(mut req) = upstream.recv_timeout(Duration::from_secs(3)).unwrap() {
                if req.method() == &Method::Delete {
                    observed
                        .send((
                            "delete".to_owned(),
                            header(&req, "Mcp-Session-Id").unwrap().to_owned(),
                        ))
                        .unwrap();
                    req.respond(Response::empty(204)).unwrap();
                    break;
                }
                let body: Value = serde_json::from_reader(req.as_reader()).unwrap();
                let method = body["method"].as_str().unwrap();
                let incoming = header(&req, "Mcp-Session-Id").unwrap_or("").to_owned();
                observed
                    .send((method.to_owned(), incoming.clone()))
                    .unwrap();
                let id = &body["id"];
                match method {
                    "initialize" => {
                        session += 1;
                        let header =
                            Header::from_bytes("Mcp-Session-Id", format!("session-{session}"))
                                .unwrap();
                        let data = json!({"jsonrpc":"2.0","id":id,"result":{"protocolVersion":"2025-06-18","capabilities":{"tools":{}},"serverInfo":{"name":"test","version":"1.0"}}});
                        req.respond(Response::from_string(data.to_string()).with_header(header))
                            .unwrap();
                    }
                    "notifications/initialized" => {
                        assert_eq!(header(&req, "MCP-Protocol-Version"), Some("2025-06-18"));
                        req.respond(Response::empty(202)).unwrap();
                    }
                    "tools/list" => {
                        let data = json!({"jsonrpc":"2.0","id":id,"result":{"tools":[]}});
                        let response = Response::from_string(format!(
                            "event: message\r\ndata: {data}\r\n\r\n"
                        ))
                        .with_header(
                            Header::from_bytes("Content-Type", "text/event-stream").unwrap(),
                        );
                        req.respond(response).unwrap();
                    }
                    "tools/call" if body["params"]["name"] == "application-error" => {
                        reply(
                            req,
                            200,
                            json!({"jsonrpc":"2.0","id":id,"error":{"code":-32602,"message":"Fixture error"}}),
                        );
                    }
                    "tools/call" => req.respond(Response::empty(404)).unwrap(),
                    _ => unreachable!(),
                }
            }
        });
        let connection = Connection::new(json!({"url":url}));
        assert_eq!(
            connection.operation("tools/list", json!({})).unwrap()["tools"],
            json!([])
        );
        assert!(
            connection
                .operation("tools/call", json!({"name":"application-error"}))
                .is_err()
        );
        assert!(
            connection
                .operation("tools/call", json!({"name":"expired-session"}))
                .is_err()
        );
        assert_eq!(
            connection.operation("tools/list", json!({})).unwrap()["tools"],
            json!([])
        );
        drop(connection);
        fixture.join().unwrap();
        assert_eq!(
            requests
                .into_iter()
                .map(|(method, session)| format!("{method}:{session}"))
                .collect::<Vec<_>>(),
            [
                "initialize:",
                "notifications/initialized:session-1",
                "tools/list:session-1",
                "tools/call:session-1",
                "tools/call:session-1",
                "initialize:",
                "notifications/initialized:session-2",
                "tools/list:session-2",
                "delete:session-2",
            ]
        );
    }

    #[test]
    fn registry_reload_preserves_unchanged_routes_and_rejects_stale_bindings() {
        let root = std::env::temp_dir();
        let mut config = Config::default();
        for (name, port) in [("alpha", 12001), ("beta", 12002)] {
            config.external_mcp.insert(
                name.into(),
                peartolauncher::ExternalMcp {
                    enabled: true,
                    url: format!("http://127.0.0.1:{port}/mcp"),
                    ..Default::default()
                },
            );
        }
        let bridge = Bridge::start(&root, &config, None, None).unwrap().unwrap();
        let client = local_client();
        let url = format!("{}{BOLT_CONFIG}", bridge.base_url());
        let registry = || -> Value {
            let response = client
                .get(&url)
                .header("Origin", BOLT_ORIGIN)
                .bearer_auth(bridge.key())
                .send()
                .unwrap();
            assert_eq!(
                response.headers()["Access-Control-Allow-Origin"],
                BOLT_ORIGIN
            );
            serde_json::from_reader(response).unwrap()
        };
        assert_eq!(
            client
                .get(&url)
                .header("Origin", "https://invalid.example")
                .bearer_auth(bridge.key())
                .send()
                .unwrap()
                .status(),
            403
        );
        assert_eq!(
            client
                .get(&url)
                .header("Origin", BOLT_ORIGIN)
                .send()
                .unwrap()
                .status(),
            401
        );
        let original = registry();
        config.external_mcp.get_mut("alpha").unwrap().url = "http://127.0.0.1:12003/mcp".into();
        bridge.reload(&root, &config, None, None).unwrap();
        let updated = registry();
        let old_url = original["mcpServers"]["nexus-ext-alpha"]["url"]
            .as_str()
            .unwrap();
        assert_ne!(updated["mcpServers"]["nexus-ext-alpha"]["url"], old_url);
        assert_eq!(
            updated["mcpServers"]["nexus-ext-beta"],
            original["mcpServers"]["nexus-ext-beta"]
        );
        let old_path = old_url.strip_prefix(&bridge.base_url()).unwrap();
        assert_eq!(
            upstream_report(&client, &bridge, old_path, "tools/list", json!({})).status(),
            404
        );
        config.external_mcp.get_mut("alpha").unwrap().enabled = false;
        bridge.reload(&root, &config, None, None).unwrap();
        assert!(registry()["mcpServers"].get("nexus-ext-alpha").is_none());
        assert_eq!(
            upstream_report(
                &client,
                &bridge,
                "/nexus/http/nexus-ext-alpha",
                "tools/list",
                json!({})
            )
            .status(),
            404
        );
    }

    #[test]
    #[ignore = "spawned by the stdio MCP integration test"]
    fn stdio_fixture_process() {
        use std::io::{BufRead, Write};
        if std::env::var_os("NEXUS_TEST_STDIO_FIXTURE").is_none() {
            return;
        }
        let mut stdout = std::io::stdout().lock();
        let mut initialized = false;
        let mut number = 0;
        for line in std::io::stdin().lock().lines() {
            let body: Value = serde_json::from_str(&line.unwrap()).unwrap();
            let id = &body["id"];
            let result = match body["method"].as_str().unwrap() {
                "initialize" => {
                    json!({"protocolVersion":"2025-03-26","capabilities":{"tools":{}},"serverInfo":{"name":"test","version":"1.0"}})
                }
                "notifications/initialized" => {
                    initialized = true;
                    continue;
                }
                "tools/list" => {
                    assert!(initialized);
                    number += 1;
                    json!({"tools":[]})
                }
                "tools/call" => json!({"content":[{"type":"text","text":number.to_string()}]}),
                _ => unreachable!(),
            };
            let response = json!({"jsonrpc":"2.0","id":id,"result":result});
            writeln!(stdout, "{response}").unwrap();
            stdout.flush().unwrap();
        }
    }

    #[test]
    fn stdio_process_keeps_state_between_operations() {
        let executable = std::env::current_exe().unwrap();
        let server = Connection::new(json!({"command":executable,"args":["--ignored","--exact",
            "bolt_bridge::tests::stdio_fixture_process","--quiet","--nocapture"],
            "env":{"NEXUS_TEST_STDIO_FIXTURE":"1"}}));
        assert_eq!(
            server.operation("tools/list", json!({})).unwrap()["tools"],
            json!([])
        );
        let first = server
            .operation("tools/call", json!({"name":"count-lists"}))
            .unwrap();
        assert_eq!(first["content"][0]["text"], "1");
        assert_eq!(
            server.operation("tools/list", json!({})).unwrap()["tools"],
            json!([])
        );
        let second = server
            .operation("tools/call", json!({"name":"count-lists"}))
            .unwrap();
        assert_eq!(second["content"][0]["text"], "2");
    }
    #[test]
    fn skills_read_only_and_exact_ids() {
        let skills = BTreeMap::from([("test/one".into(), "example".into())]);
        let list = skill_result(
            &json!({"id":1,"method":"tools/call","params":{"name":"nexus_list_skills"}}),
            &skills,
        )
        .unwrap();
        assert_eq!(list["result"]["content"][0]["text"], "test/one");
        let read = |id: &str| {
            skill_result(&json!({"id":2,"method":"tools/call","params":{"name":"nexus_read_skill","arguments":{"id":id}}}),&skills).unwrap()
        };
        assert_eq!(read("test/one")["result"]["content"][0]["text"], "example");
        assert_eq!(read("../other")["result"]["isError"], true);
        assert!(skill_result(&json!({"method":"notifications/initialized"}), &skills).is_none());
    }
}

fn handle_mcp(mut req: Request, server: &Connection) {
    if req.method() != &Method::Post {
        let _ = req.respond(Response::empty(StatusCode(405)));
        return;
    }
    let mut bytes = Vec::new();
    if req.as_reader().take(65537).read_to_end(&mut bytes).is_err() || bytes.len() > 65536 {
        error(req, 400, "Richiesta MCP non valida");
        return;
    }
    let Ok(body) = serde_json::from_slice::<Value>(&bytes) else {
        error(req, 400, "JSON MCP non valido");
        return;
    };
    if body.get("id").is_none() {
        let _ = req.respond(Response::empty(StatusCode(202)));
        return;
    }
    let id = body["id"].clone();
    let method = body["method"].as_str().unwrap_or("");
    let result = match method {
        "initialize" => Ok(
            json!({"protocolVersion":"2025-03-26","capabilities":{"tools":{}},"serverInfo":{"name":"PeartoLauncher MCP Bridge","version":"1.0"}}),
        ),
        "ping" => Ok(json!({})),
        "tools/list" | "tools/call" => {
            let params = body.get("params").cloned().unwrap_or_else(|| json!({}));
            server.operation(method, params)
        }
        _ => Err("Metodo MCP non supportato".into()),
    };
    match result {
        Ok(data) => reply(req, 200, json!({"jsonrpc":"2.0","id":id,"result":data})),
        Err(_) => reply(
            req,
            200,
            json!({"jsonrpc":"2.0","id":id,"error":{"code":-32000,"message":"Operazione MCP non riuscita; verifica il server in PeartoLauncher"}}),
        ),
    }
}
