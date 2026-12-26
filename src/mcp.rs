use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap};
use std::env;
use std::error::Error;
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::PathBuf;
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

#[derive(Deserialize)]
pub struct ServerConfig {
    command: String,
    #[serde(default)]
    args: Vec<String>,
    #[serde(default)]
    env: HashMap<String, String>,
}

pub fn load_config() -> Result<BTreeMap<String, ServerConfig>, Box<dyn Error>> {
    let path = match env::var_os("LIGHT_MCP_CONFIG") {
        Some(path) => PathBuf::from(path),
        None => match env::var_os("HOME") {
            Some(home) => PathBuf::from(home).join(".config/light/mcp.json"),
            None => return Ok(BTreeMap::new()),
        },
    };
    if !path.exists() {
        return Ok(BTreeMap::new());
    }
    let file: ConfigFile = serde_json::from_str(&fs::read_to_string(&path)?)?;
    Ok(file.servers)
}

struct Server {
    child: Child,
    stdin: ChildStdin,
    lines: Receiver<String>,
    next_id: u64,
}

impl Server {
    fn start(config: &ServerConfig) -> Result<Self, Box<dyn Error>> {
        let mut child = Command::new(&config.command)
            .args(&config.args)
            .envs(&config.env)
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

        let mut server = Self {
            child,
            stdin,
            lines,
            next_id: 0,
        };
        server.request(
            "initialize",
            json!({
                "protocolVersion": PROTOCOL_VERSION,
                "capabilities": {},
                "clientInfo": { "name": "light", "version": env!("CARGO_PKG_VERSION") }
            }),
        )?;
        server.send(&json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }))?;
        Ok(server)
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

    fn list_tools(&mut self) -> Result<Vec<Value>, Box<dyn Error>> {
        let mut tools = Vec::new();
        let mut cursor: Option<String> = None;
        loop {
            let params = match &cursor {
                Some(cursor) => json!({ "cursor": cursor }),
                None => json!({}),
            };
            let result = self.request("tools/list", params)?;
            tools.extend(result["tools"].as_array().cloned().unwrap_or_default());
            match result["nextCursor"].as_str() {
                Some(next) => cursor = Some(next.to_string()),
                None => return Ok(tools),
            }
        }
    }

    fn call_tool(&mut self, name: &str, arguments: Value) -> Result<String, Box<dyn Error>> {
        let result = self.request(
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

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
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
    servers: Vec<Server>,
    tools: Vec<McpTool>,
}

impl Mcp {
    pub fn connect(config: &BTreeMap<String, ServerConfig>) -> (Self, Vec<String>) {
        let mut mcp = Self::default();
        let mut warnings = Vec::new();
        for (name, server_config) in config {
            let listed = Server::start(server_config).and_then(|mut server| {
                let tools = server.list_tools()?;
                Ok((server, tools))
            });
            match listed {
                Ok((server, tools)) => {
                    let index = mcp.servers.len();
                    mcp.servers.push(server);
                    for tool in tools {
                        let Some(tool_name) = tool["name"].as_str() else {
                            continue;
                        };
                        mcp.tools.push(McpTool {
                            exposed_name: exposed_name(name, tool_name),
                            server: index,
                            name: tool_name.to_string(),
                            description: tool["description"]
                                .as_str()
                                .unwrap_or_default()
                                .to_string(),
                            schema: tool["inputSchema"].clone(),
                        });
                    }
                }
                Err(err) => warnings.push(format!("{name}: {err}")),
            }
        }
        (mcp, warnings)
    }

    pub fn server_count(&self) -> usize {
        self.servers.len()
    }

    pub fn tool_count(&self) -> usize {
        self.tools.len()
    }

    pub fn definitions(&self) -> Vec<Value> {
        self.tools
            .iter()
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
        self.tools
            .iter()
            .any(|tool| tool.exposed_name == exposed_name)
    }

    pub fn call(&mut self, exposed_name: &str, arguments: Value) -> String {
        let Some(tool) = self
            .tools
            .iter()
            .find(|tool| tool.exposed_name == exposed_name)
        else {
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

    fn fixture_config() -> BTreeMap<String, ServerConfig> {
        let script = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/fake_mcp.py");
        let mut config = BTreeMap::new();
        config.insert(
            "fake".to_string(),
            ServerConfig {
                command: "python3".to_string(),
                args: vec![script.to_string()],
                env: HashMap::new(),
            },
        );
        config
    }

    #[test]
    fn connects_and_lists_tools_from_a_stdio_server() {
        let (mcp, warnings) = Mcp::connect(&fixture_config());
        assert!(warnings.is_empty(), "{warnings:?}");
        assert_eq!(mcp.server_count(), 1);
        assert!(mcp.has("mcp__fake__echo"));
        assert_eq!(mcp.definitions()[0]["function"]["name"], "mcp__fake__echo");
    }

    #[test]
    fn calls_a_tool_and_returns_its_text() {
        let (mut mcp, _) = Mcp::connect(&fixture_config());
        let out = mcp.call("mcp__fake__echo", json!({ "text": "hola" }));
        assert_eq!(out, "echo: hola");
    }

    #[test]
    fn reports_servers_that_fail_to_start() {
        let mut config = BTreeMap::new();
        config.insert(
            "missing".to_string(),
            ServerConfig {
                command: "light-no-such-binary".to_string(),
                args: Vec::new(),
                env: HashMap::new(),
            },
        );
        let (mcp, warnings) = Mcp::connect(&config);
        assert_eq!(mcp.server_count(), 0);
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].starts_with("missing:"));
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
