use crate::paths;
use reqwest::StatusCode;
use reqwest::header::{ACCEPT, CONTENT_TYPE};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap};
use std::env;
use std::error::Error;
use std::fs;
use std::io::{self, BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};

const PROTOCOL_VERSION: &str = "2025-11-25";
const REQUEST_TIMEOUT: Duration = Duration::from_secs(120);
const MAX_NAME_LEN: usize = 64;

#[derive(Deserialize)]
struct ConfigFile {
    #[serde(rename = "mcpServers", default)]
    servers: BTreeMap<String, ServerConfig>,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(untagged)]
pub enum ServerConfig {
    Stdio {
        command: String,
        #[serde(default)]
        args: Vec<String>,
        #[serde(default)]
        env: HashMap<String, String>,
    },
    Http {
        url: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        token_env: Option<String>,
    },
}

impl ServerConfig {
    pub fn stdio(command: &str, args: Vec<String>) -> Self {
        Self::Stdio {
            command: command.to_string(),
            args,
            env: HashMap::new(),
        }
    }

    pub fn http(url: &str, token_env: Option<&str>) -> Self {
        Self::Http {
            url: url.to_string(),
            token_env: token_env.map(str::to_string),
        }
    }
}

pub fn host_of(url: &str) -> Result<String, String> {
    let parsed = reqwest::Url::parse(url).map_err(|err| format!("URL no válida: {err}"))?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err(format!("La URL debe ser http o https: {url}"));
    }
    parsed
        .host_str()
        .map(str::to_string)
        .ok_or_else(|| format!("La URL no tiene servidor: {url}"))
}

pub fn config_path() -> Option<PathBuf> {
    match env::var_os("LIGHT_MCP_CONFIG") {
        Some(path) => Some(PathBuf::from(path)),
        None => paths::home_file(".config/light/mcp.json"),
    }
}

pub fn load_config() -> Result<BTreeMap<String, ServerConfig>, Box<dyn Error>> {
    match config_path() {
        Some(path) => read_config(&path),
        None => Ok(BTreeMap::new()),
    }
}

pub fn read_config(path: &Path) -> Result<BTreeMap<String, ServerConfig>, Box<dyn Error>> {
    if !path.exists() {
        return Ok(BTreeMap::new());
    }
    let file: ConfigFile = serde_json::from_str(&fs::read_to_string(path)?)?;
    Ok(file.servers)
}

pub fn save_server(path: &Path, name: &str, config: &ServerConfig) -> Result<(), Box<dyn Error>> {
    let mut file: Value = match fs::read_to_string(path) {
        Ok(text) => serde_json::from_str(&text)?,
        Err(err) if err.kind() == io::ErrorKind::NotFound => json!({}),
        Err(err) => return Err(err.into()),
    };
    file["mcpServers"][name] = serde_json::to_value(config)?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(path, serde_json::to_string_pretty(&file)? + "\n")?;
    Ok(())
}

struct StdioLink {
    child: Child,
    stdin: ChildStdin,
    lines: Receiver<String>,
    next_id: u64,
}

impl StdioLink {
    fn spawn(
        command: &str,
        args: &[String],
        env: &HashMap<String, String>,
    ) -> Result<Self, Box<dyn Error>> {
        let mut child = Command::new(command)
            .args(args)
            .envs(env)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let stdin = child.stdin.take().ok_or("sin stdin")?;
        let stdout = child.stdout.take().ok_or("sin stdout")?;
        let (sender, lines) = mpsc::channel();
        thread::spawn(move || {
            for line in BufReader::new(stdout).lines() {
                let Ok(line) = line else { break };
                if sender.send(line).is_err() {
                    break;
                }
            }
        });
        Ok(Self {
            child,
            stdin,
            lines,
            next_id: 0,
        })
    }

    fn send(&mut self, message: &Value) -> Result<(), Box<dyn Error>> {
        writeln!(self.stdin, "{message}")?;
        self.stdin.flush()?;
        Ok(())
    }

    fn request(&mut self, method: &str, params: Value) -> Result<Value, Box<dyn Error>> {
        self.next_id += 1;
        let id = self.next_id;
        self.send(&json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }))?;

        let deadline = Instant::now() + REQUEST_TIMEOUT;
        loop {
            let remaining = deadline
                .checked_duration_since(Instant::now())
                .ok_or_else(|| format!("{method}: sin respuesta"))?;
            let line = self
                .lines
                .recv_timeout(remaining)
                .map_err(|err| match err {
                    RecvTimeoutError::Timeout => format!("{method}: sin respuesta"),
                    RecvTimeoutError::Disconnected => "el servidor cerró la conexión".to_string(),
                })?;
            let Ok(message) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            if message.get("method").is_some() {
                if let Some(request_id) = message.get("id") {
                    let reply = json!({
                        "jsonrpc": "2.0",
                        "id": request_id,
                        "error": { "code": -32601, "message": "method not supported" }
                    });
                    self.send(&reply)?;
                }
                continue;
            }
            if message["id"] != json!(id) {
                continue;
            }
            if let Some(error) = message.get("error") {
                return Err(format!("{method}: {error}").into());
            }
            return Ok(message["result"].clone());
        }
    }

    fn notify(&mut self, method: &str) -> Result<(), Box<dyn Error>> {
        self.send(&json!({ "jsonrpc": "2.0", "method": method }))
    }
}

impl Drop for StdioLink {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

struct HttpLink {
    url: String,
    token: Option<String>,
    session: Option<String>,
    client: reqwest::blocking::Client,
    next_id: u64,
}

impl HttpLink {
    fn new(url: &str, token_env: Option<&str>) -> Result<Self, Box<dyn Error>> {
        let token = match token_env {
            Some(name) => {
                Some(env::var(name).map_err(|_| format!("la variable {name} no está definida"))?)
            }
            None => None,
        };
        Ok(Self {
            url: url.to_string(),
            token,
            session: None,
            client: reqwest::blocking::Client::builder()
                .timeout(REQUEST_TIMEOUT)
                .build()?,
            next_id: 0,
        })
    }

    fn post(&mut self, message: &Value) -> Result<reqwest::blocking::Response, Box<dyn Error>> {
        let mut request = self
            .client
            .post(&self.url)
            .header(ACCEPT, "application/json, text/event-stream")
            .header("MCP-Protocol-Version", PROTOCOL_VERSION)
            .json(message);
        if let Some(token) = &self.token {
            request = request.bearer_auth(token);
        }
        if let Some(session) = &self.session {
            request = request.header("MCP-Session-Id", session);
        }
        let response = request.send()?;
        if let Some(session) = response.headers().get("mcp-session-id") {
            self.session = Some(session.to_str()?.to_string());
        }
        match response.status() {
            StatusCode::UNAUTHORIZED => Err(match self.token {
                Some(_) => "autenticación rechazada (401): revisa el token".into(),
                None => {
                    "el servidor pide autenticación (401): añade --token-env con una variable que tenga el token"
                        .into()
                }
            }),
            status if status.is_success() => Ok(response),
            status => Err(format!("HTTP {status}").into()),
        }
    }

    fn request(&mut self, method: &str, params: Value) -> Result<Value, Box<dyn Error>> {
        self.next_id += 1;
        let id = self.next_id;
        let response =
            self.post(&json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }))?;
        let streamed = response
            .headers()
            .get(CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .is_some_and(|value| value.starts_with("text/event-stream"));
        let message = if streamed {
            read_event_response(BufReader::new(response), id)?
        } else {
            response.json::<Value>()?
        };
        if let Some(error) = message.get("error") {
            return Err(format!("{method}: {error}").into());
        }
        Ok(message["result"].clone())
    }

    fn notify(&mut self, method: &str) -> Result<(), Box<dyn Error>> {
        self.post(&json!({ "jsonrpc": "2.0", "method": method }))?;
        Ok(())
    }
}

fn read_event_response(reader: impl BufRead, id: u64) -> Result<Value, Box<dyn Error>> {
    let mut data = String::new();
    for line in reader.lines() {
        let line = line?;
        if let Some(text) = line.strip_prefix("data:") {
            if !data.is_empty() {
                data.push('\n');
            }
            data.push_str(text.strip_prefix(' ').unwrap_or(text));
        } else if line.is_empty() {
            if let Some(message) = response_with_id(&data, id) {
                return Ok(message);
            }
            data.clear();
        }
    }
    response_with_id(&data, id).ok_or_else(|| "el stream terminó sin respuesta".into())
}

fn response_with_id(data: &str, id: u64) -> Option<Value> {
    serde_json::from_str::<Value>(data)
        .ok()
        .filter(|message| message["id"] == json!(id))
}

enum Link {
    Stdio(StdioLink),
    Http(HttpLink),
}

impl Link {
    fn request(&mut self, method: &str, params: Value) -> Result<Value, Box<dyn Error>> {
        match self {
            Self::Stdio(link) => link.request(method, params),
            Self::Http(link) => link.request(method, params),
        }
    }

    fn notify(&mut self, method: &str) -> Result<(), Box<dyn Error>> {
        match self {
            Self::Stdio(link) => link.notify(method),
            Self::Http(link) => link.notify(method),
        }
    }
}

struct Server {
    name: String,
    enabled: bool,
    link: Link,
}

impl Server {
    fn start(name: &str, config: &ServerConfig) -> Result<Self, Box<dyn Error>> {
        let link = match config {
            ServerConfig::Stdio { command, args, env } => {
                Link::Stdio(StdioLink::spawn(command, args, env)?)
            }
            ServerConfig::Http { url, token_env } => {
                Link::Http(HttpLink::new(url, token_env.as_deref())?)
            }
        };
        let mut server = Self {
            name: name.to_string(),
            enabled: true,
            link,
        };
        server.link.request(
            "initialize",
            json!({
                "protocolVersion": PROTOCOL_VERSION,
                "capabilities": {},
                "clientInfo": { "name": "light", "version": env!("CARGO_PKG_VERSION") }
            }),
        )?;
        server.link.notify("notifications/initialized")?;
        Ok(server)
    }

    fn list_tools(&mut self) -> Result<Vec<Value>, Box<dyn Error>> {
        let mut tools = Vec::new();
        let mut cursor: Option<String> = None;
        loop {
            let params = match &cursor {
                Some(cursor) => json!({ "cursor": cursor }),
                None => json!({}),
            };
            let result = self.link.request("tools/list", params)?;
            tools.extend(result["tools"].as_array().cloned().unwrap_or_default());
            match result["nextCursor"].as_str() {
                Some(next) => cursor = Some(next.to_string()),
                None => return Ok(tools),
            }
        }
    }

    fn call_tool(&mut self, name: &str, arguments: Value) -> Result<String, Box<dyn Error>> {
        let result = self.link.request(
            "tools/call",
            json!({ "name": name, "arguments": arguments }),
        )?;
        let text = result["content"]
            .as_array()
            .map(|items| {
                items
                    .iter()
                    .filter_map(|item| item["text"].as_str())
                    .collect::<Vec<_>>()
                    .join("\n")
            })
            .unwrap_or_default();
        if result["isError"].as_bool().unwrap_or(false) {
            Ok(format!("Error: {text}"))
        } else {
            Ok(text)
        }
    }
}

struct McpTool {
    exposed_name: String,
    server: usize,
    name: String,
    description: String,
    schema: Value,
}

#[derive(Default)]
pub struct Mcp {
    pending: BTreeMap<String, ServerConfig>,
    servers: Vec<Server>,
    tools: Vec<McpTool>,
}

pub struct ServerStatus {
    pub name: String,
    pub connected: bool,
    pub enabled: bool,
    pub tools: usize,
}

impl Mcp {
    pub fn with_config(config: BTreeMap<String, ServerConfig>) -> Self {
        Self {
            pending: config,
            ..Self::default()
        }
    }

    pub fn queue(&mut self, name: &str, config: ServerConfig) {
        self.pending.insert(name.to_string(), config);
    }

    pub fn forget(&mut self, name: &str) {
        self.pending.remove(name);
    }

    pub fn knows(&self, name: &str) -> bool {
        self.pending.contains_key(name) || self.has_server(name)
    }

    pub fn enable(&mut self, names: &[String]) -> Result<Vec<String>, String> {
        let mut warnings = Vec::new();
        for name in self.targets(names)? {
            if let Some(server) = self.servers.iter_mut().find(|server| server.name == name) {
                server.enabled = true;
                continue;
            }
            let Some(config) = self.pending.get(&name).cloned() else {
                continue;
            };
            match self.connect(&name, &config) {
                Ok(()) => {
                    self.pending.remove(&name);
                }
                Err(err) => warnings.push(format!("{name}: {err}")),
            }
        }
        Ok(warnings)
    }

    pub fn disable(&mut self, names: &[String]) -> Result<(), String> {
        let targets = self.targets(names)?;
        for server in self.servers.iter_mut() {
            if targets.contains(&server.name) {
                server.enabled = false;
            }
        }
        Ok(())
    }

    pub fn status(&self) -> Vec<ServerStatus> {
        self.known_names()
            .into_iter()
            .map(|name| {
                match self
                    .servers
                    .iter()
                    .enumerate()
                    .find(|(_, server)| server.name == name)
                {
                    Some((index, server)) => ServerStatus {
                        connected: true,
                        enabled: server.enabled,
                        tools: self
                            .tools
                            .iter()
                            .filter(|tool| tool.server == index)
                            .count(),
                        name,
                    },
                    None => ServerStatus {
                        connected: false,
                        enabled: false,
                        tools: 0,
                        name,
                    },
                }
            })
            .collect()
    }

    fn targets(&self, names: &[String]) -> Result<Vec<String>, String> {
        let known = self.known_names();
        if names.is_empty() {
            return Ok(known);
        }
        for name in names {
            if !known.contains(name) {
                return Err(format!("No hay ningún servidor MCP «{name}»."));
            }
        }
        Ok(names.to_vec())
    }

    fn known_names(&self) -> Vec<String> {
        let mut names: Vec<String> = self
            .pending
            .keys()
            .cloned()
            .chain(self.servers.iter().map(|server| server.name.clone()))
            .collect();
        names.sort();
        names
    }

    fn connect(&mut self, name: &str, config: &ServerConfig) -> Result<(), Box<dyn Error>> {
        let mut server = Server::start(name, config)?;
        let tools = server.list_tools()?;
        let index = self.servers.len();
        self.servers.push(server);
        for tool in tools {
            let Some(tool_name) = tool["name"].as_str() else {
                continue;
            };
            self.tools.push(McpTool {
                exposed_name: exposed_name(name, tool_name),
                server: index,
                name: tool_name.to_string(),
                description: tool["description"].as_str().unwrap_or_default().to_string(),
                schema: tool["inputSchema"].clone(),
            });
        }
        Ok(())
    }

    fn has_server(&self, name: &str) -> bool {
        self.servers.iter().any(|server| server.name == name)
    }

    pub fn server_count(&self) -> usize {
        self.servers.iter().filter(|server| server.enabled).count()
    }

    pub fn tool_count(&self) -> usize {
        self.enabled_tools().count()
    }

    fn enabled_tools(&self) -> impl Iterator<Item = &McpTool> {
        self.tools
            .iter()
            .filter(|tool| self.servers[tool.server].enabled)
    }

    fn enabled_tool(&self, exposed_name: &str) -> Option<&McpTool> {
        self.enabled_tools()
            .find(|tool| tool.exposed_name == exposed_name)
    }

    pub fn definitions(&self) -> Vec<Value> {
        self.enabled_tools()
            .map(|tool| {
                let parameters = if tool.schema.is_null() {
                    json!({ "type": "object", "properties": {} })
                } else {
                    tool.schema.clone()
                };
                json!({
                    "type": "function",
                    "function": {
                        "name": tool.exposed_name,
                        "description": tool.description,
                        "parameters": parameters
                    }
                })
            })
            .collect()
    }

    pub fn has(&self, exposed_name: &str) -> bool {
        self.enabled_tool(exposed_name).is_some()
    }

    pub fn call(&mut self, exposed_name: &str, arguments: Value) -> String {
        let Some(tool) = self.enabled_tool(exposed_name) else {
            return format!("Error: herramienta MCP desconocida {exposed_name}");
        };
        let (server, name) = (tool.server, tool.name.clone());
        match self.servers[server].call_tool(&name, arguments) {
            Ok(text) => text,
            Err(err) => format!("Error: {err}"),
        }
    }
}

fn exposed_name(server: &str, tool: &str) -> String {
    let sanitize = |text: &str| -> String {
        text.chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '-' {
                    c
                } else {
                    '_'
                }
            })
            .collect()
    };
    let name = format!("mcp__{}__{}", sanitize(server), sanitize(tool));
    name.chars().take(MAX_NAME_LEN).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;
    use std::net::TcpListener;

    fn fixture_config() -> BTreeMap<String, ServerConfig> {
        let script = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/fake_mcp.py");
        let mut config = BTreeMap::new();
        config.insert(
            "fake".to_string(),
            ServerConfig::stdio("python3", vec![script.to_string()]),
        );
        config
    }

    type Reply = (&'static str, &'static str, String);

    fn serve(handler: fn(&Value) -> Reply) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/mcp", listener.local_addr().unwrap());
        thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut length = 0;
                loop {
                    let mut line = String::new();
                    reader.read_line(&mut line).unwrap();
                    if line == "\r\n" || line.is_empty() {
                        break;
                    }
                    if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                        length = value.trim().parse().unwrap();
                    }
                }
                let mut body = vec![0; length];
                reader.read_exact(&mut body).unwrap();
                let request: Value = serde_json::from_slice(&body).unwrap();
                let (status, content_type, reply) = handler(&request);
                let head = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nMcp-Session-Id: test\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    reply.len()
                );
                let _ = stream.write_all(format!("{head}{reply}").as_bytes());
            }
        });
        url
    }

    fn streamable_server(request: &Value) -> Reply {
        let id = request["id"].clone();
        match request["method"].as_str().unwrap_or_default() {
            "initialize" => (
                "200 OK",
                "application/json",
                json!({ "jsonrpc": "2.0", "id": id, "result": { "protocolVersion": PROTOCOL_VERSION, "capabilities": {}, "serverInfo": { "name": "web", "version": "1" } } }).to_string(),
            ),
            "notifications/initialized" => ("202 Accepted", "text/plain", String::new()),
            "tools/list" => (
                "200 OK",
                "application/json",
                json!({ "jsonrpc": "2.0", "id": id, "result": { "tools": [{ "name": "ping", "description": "Responde pong", "inputSchema": { "type": "object", "properties": {} } }] } }).to_string(),
            ),
            _ => (
                "200 OK",
                "text/event-stream",
                format!(
                    "event: message\ndata: {}\n\n",
                    json!({ "jsonrpc": "2.0", "id": id, "result": { "content": [{ "type": "text", "text": "pong" }] } })
                ),
            ),
        }
    }

    #[test]
    fn nothing_starts_until_a_server_is_enabled() {
        let mut mcp = Mcp::with_config(fixture_config());
        assert!(!mcp.status()[0].connected);
        assert_eq!(mcp.server_count(), 0);
        assert!(mcp.enable(&[]).unwrap().is_empty());
        assert_eq!(mcp.server_count(), 1);
        assert!(mcp.status()[0].connected);
    }

    #[test]
    fn connects_and_lists_tools_from_a_stdio_server() {
        let mut mcp = Mcp::with_config(fixture_config());
        let warnings = mcp.enable(&[]).unwrap();
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(mcp.server_count(), 1);
        assert!(mcp.has("mcp__fake__echo"));
        assert_eq!(mcp.definitions()[0]["function"]["name"], "mcp__fake__echo");
    }

    #[test]
    fn enables_and_disables_servers_one_by_one() {
        let mut config = fixture_config();
        config.insert("other".to_string(), config["fake"].clone());
        let mut mcp = Mcp::with_config(config);
        mcp.enable(&["fake".to_string()]).unwrap();
        assert!(mcp.has("mcp__fake__echo"));
        assert!(!mcp.has("mcp__other__echo"));
        mcp.enable(&["other".to_string()]).unwrap();
        assert_eq!(mcp.server_count(), 2);
        mcp.disable(&["fake".to_string()]).unwrap();
        assert!(!mcp.has("mcp__fake__echo"));
        assert!(mcp.has("mcp__other__echo"));
        assert!(mcp.enable(&["nope".to_string()]).is_err());
    }

    #[test]
    fn calls_a_tool_and_returns_its_text() {
        let mut mcp = Mcp::with_config(fixture_config());
        mcp.enable(&[]).unwrap();
        let out = mcp.call("mcp__fake__echo", json!({ "text": "hola" }));
        assert_eq!(out, "echo: hola");
    }

    #[test]
    fn reports_servers_that_fail_to_start() {
        let mut config = BTreeMap::new();
        config.insert(
            "missing".to_string(),
            ServerConfig::stdio("light-no-such-binary", Vec::new()),
        );
        let mut mcp = Mcp::with_config(config);
        let warnings = mcp.enable(&[]).unwrap();
        assert_eq!(mcp.server_count(), 0);
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].starts_with("missing:"));
    }

    #[test]
    fn serves_tools_over_streamable_http() {
        let url = serve(streamable_server);
        let mut config = BTreeMap::new();
        config.insert("web".to_string(), ServerConfig::http(&url, None));
        let mut mcp = Mcp::with_config(config);
        let warnings = mcp.enable(&[]).unwrap();
        assert!(warnings.is_empty(), "{warnings:?}");
        assert!(mcp.has("mcp__web__ping"));
        assert_eq!(mcp.call("mcp__web__ping", json!({})), "pong");
    }

    #[test]
    fn asks_for_a_token_when_the_http_server_requires_auth() {
        let url = serve(|_| ("401 Unauthorized", "text/plain", String::new()));
        let mut config = BTreeMap::new();
        config.insert("secure".to_string(), ServerConfig::http(&url, None));
        let mut mcp = Mcp::with_config(config);
        let warnings = mcp.enable(&[]).unwrap();
        assert!(warnings[0].contains("--token-env"), "{warnings:?}");
    }

    #[test]
    fn http_servers_need_their_token_variable_to_exist() {
        assert!(
            HttpLink::new("http://127.0.0.1:9/mcp", Some("LIGHT_TEST_NO_SUCH_TOKEN"))
                .is_err_and(|err| err.to_string().contains("no está definida"))
        );
    }

    #[test]
    fn saves_a_server_and_keeps_the_rest_of_the_file() {
        let dir = crate::testing::temp_dir("mcp-save");
        let path = dir.join("mcp.json");
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            &path,
            r#"{"otro": true, "mcpServers": {"a": {"command": "x"}}}"#,
        )
        .unwrap();
        save_server(
            &path,
            "b",
            &ServerConfig::stdio("npx", vec!["-y".to_string()]),
        )
        .unwrap();
        let saved: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(saved["otro"], true);
        assert_eq!(saved["mcpServers"]["a"]["command"], "x");
        assert_eq!(saved["mcpServers"]["b"]["command"], "npx");
        assert_eq!(saved["mcpServers"]["b"]["args"], json!(["-y"]));
        assert_eq!(read_config(&path).unwrap().len(), 2);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn saves_http_servers_with_the_variable_name_not_the_token() {
        let dir = crate::testing::temp_dir("mcp-save-http");
        let path = dir.join("mcp.json");
        fs::create_dir_all(&dir).unwrap();
        save_server(
            &path,
            "web",
            &ServerConfig::http("https://x.test/mcp", Some("X_TOKEN")),
        )
        .unwrap();
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.contains("\"token_env\": \"X_TOKEN\""));
        assert!(!text.contains("command"));
        let config = read_config(&path).unwrap();
        assert!(matches!(config["web"], ServerConfig::Http { .. }));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn host_of_accepts_only_http_urls() {
        assert_eq!(
            host_of("https://mcp.example.com/mcp").unwrap(),
            "mcp.example.com"
        );
        assert!(host_of("ftp://example.com").is_err());
        assert!(host_of("no es una url").is_err());
    }

    #[test]
    fn sanitizes_exposed_names() {
        assert_eq!(
            exposed_name("my.server", "get file"),
            "mcp__my_server__get_file"
        );
        assert_eq!(exposed_name("s", &"x".repeat(100)).len(), MAX_NAME_LEN);
    }
}
