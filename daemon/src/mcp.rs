//! What a permission card says about an MCP tool call, and the server's logo.
//!
//! The facts come from the request and from Claude Code's `mcp_status` answer. That answer holds
//! each server's config, which can carry headers, tokens, environment values and command
//! arguments: [`Servers::from_status`] keeps the host of its address and nothing else, and neither
//! the answer nor an argument of a call is ever logged.
//!
//! A logo is one Wheel carries, chosen by the server's host and never its name (anyone can name a
//! server "Gmail"), else the favicon at the server's own https origin, fetched by wheeld and
//! saved. `GET /mcp-icons/<host>` serves it, only for a host an `mcp_status` answer named.

use std::collections::{HashMap, HashSet};
use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;

use axum::extract::{Path as UrlPath, State};
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::Router;
use serde_json::Value;
use wheel_proto::{PermArg, PermMcp};

use crate::server::{Admitted, AppState};

/// The most characters one argument's value carries, and all of them together.
const VALUE_MAX: usize = 8_000;
const ARGS_MAX_CHARS: usize = 32_000;
/// The most arguments a request carries, and the most characters of a name.
const ARGS_MAX: usize = 50;
const NAME_MAX: usize = 120;

/// A favicon's limits: bytes, time, redirects and the side it is saved at.
const ICON_MAX_BYTES: u64 = 256 * 1024;
const ICON_WAIT: Duration = Duration::from_secs(5);
const ICON_REDIRECTS: usize = 3;
const ICON_SIDE: u32 = 128;

/// The origins (`host` or `host:port`) a favicon may be asked of: the https addresses of the
/// servers an agent on this machine has listed.
static ORIGINS: LazyLock<Mutex<HashSet<String>>> = LazyLock::new(Default::default);
/// Each origin's saved logo, or that it has none; a failure is asked again after an hour.
static FETCHED: LazyLock<moka::future::Cache<String, Option<Arc<Vec<u8>>>>> = LazyLock::new(|| {
    moka::future::Cache::builder().max_capacity(200).time_to_live(Duration::from_secs(3600)).build()
});

/// One server as wheeld keeps it: no part of its config but the host.
#[derive(Debug, Default, PartialEq)]
struct Server {
    name: String,
    host: Option<String>,
    /// `host[:port]` of an https address.
    origin: Option<String>,
    command: bool,
    scope: Option<String>,
    /// Each tool's name, as a call's name has it, and whether it says it only reads.
    tools: HashMap<String, (String, bool)>,
}

/// The servers of one agent process, by the name its tool calls use.
#[derive(Debug, Default)]
pub(crate) struct Servers(HashMap<String, Server>);

/// A name as Claude Code writes it into `mcp__server__tool`; a claude.ai connector's also has
/// its runs of `_` folded and ends trimmed.
fn normalized(name: &str) -> String {
    let flat: String = name.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect();
    if !name.starts_with("claude.ai ") {
        return flat;
    }
    flat.split('_').filter(|p| !p.is_empty()).collect::<Vec<_>>().join("_")
}

/// The server and tool an MCP tool's name holds.
fn split(tool: &str) -> Option<(&str, &str)> {
    tool.strip_prefix("mcp__")?.split_once("__").filter(|(server, tool)| !server.is_empty() && !tool.is_empty())
}

impl Servers {
    /// Read an `mcp_status` answer, and let favicons be asked of its https addresses.
    pub(crate) fn from_status(answer: &Value) -> Servers {
        let mut servers = HashMap::new();
        for s in answer["mcpServers"].as_array().into_iter().flatten() {
            let Some(name) = s["name"].as_str() else { continue };
            let config = &s["config"];
            let url = config["url"].as_str().and_then(|u| url::Url::parse(u).ok()).filter(|u| matches!(u.scheme(), "http" | "https" | "ws" | "wss"));
            let host = url.as_ref().and_then(|u| u.host_str()).map(str::to_string);
            let origin = url.as_ref().filter(|u| u.scheme() == "https").and_then(|u| {
                let host = u.host_str()?;
                Some(match u.port() {
                    Some(port) => format!("{host}:{port}"),
                    None => host.to_string(),
                })
            });
            if let Some(origin) = &origin {
                ORIGINS.lock().unwrap().insert(origin.clone());
            }
            let tools = s["tools"].as_array().into_iter().flatten().filter_map(|t| {
                let name = t["name"].as_str()?;
                Some((normalized(name), (name.to_string(), t["annotations"]["readOnly"] == true)))
            });
            let server = Server {
                name: name.to_string(),
                command: config["type"] == "stdio" || config["command"].is_string(),
                host,
                origin,
                scope: s["source"].as_str().or_else(|| s["scope"].as_str()).map(str::to_string),
                tools: tools.collect(),
            };
            servers.insert(normalized(name), server);
        }
        Servers(servers)
    }

    /// Whether the last answer described `tool`'s server and the tool itself.
    pub(crate) fn knows(&self, tool: &str) -> bool {
        split(tool).is_some_and(|(server, tool)| self.0.get(server).is_some_and(|s| s.tools.contains_key(tool)))
    }

    /// What a request for `tool` with `input` says, or nothing when it is not an MCP tool.
    pub(crate) fn describe(&self, tool: &str, input: &Value, display_name: Option<String>) -> Option<PermMcp> {
        let (server_part, tool_part) = split(tool)?;
        let server = self.0.get(server_part);
        let known = server.and_then(|s| s.tools.get(tool_part));
        let (args, more_args) = arguments(input);
        let origin = server.and_then(|s| s.origin.as_deref());
        let host = server.and_then(|s| s.host.clone());
        let icon = origin.map(str::to_string).or_else(|| host.clone().filter(|h| carried(h).is_some())).map(|key| format!("/mcp-icons/{key}"));
        Some(PermMcp {
            server: server.map_or_else(|| server_part.to_string(), |s| s.name.clone()),
            tool: known.map_or_else(|| tool_part.to_string(), |(name, _)| name.clone()),
            display_name,
            host,
            scope: server.and_then(|s| s.scope.clone()),
            command: server.is_some_and(|s| s.command),
            read_only: known.is_some_and(|(_, read_only)| *read_only),
            args,
            more_args,
            icon,
        })
    }
}

/// The call's arguments, capped, and how many more there were.
fn arguments(input: &Value) -> (Vec<PermArg>, u64) {
    let Some(object) = input.as_object() else { return (Vec::new(), 0) };
    let mut left = ARGS_MAX_CHARS;
    let args = object.iter().take(ARGS_MAX).map(|(name, value)| {
        let (value, kind) = match value {
            Value::String(s) => (s.clone(), "text"),
            Value::Bool(b) => (b.to_string(), "bool"),
            Value::Number(n) => (n.to_string(), "number"),
            Value::Null => (String::new(), "null"),
            nested => (serde_json::to_string_pretty(nested).unwrap_or_else(|_| nested.to_string()), "json"),
        };
        let keep = VALUE_MAX.min(left);
        let end = value.char_indices().nth(keep).map_or(value.len(), |(at, _)| at);
        let cut = value[end..].chars().count() as u64;
        let value = value[..end].to_string();
        left -= value.chars().count();
        let name_cut = name.chars().skip(NAME_MAX).count() as u64;
        PermArg { name: name.chars().take(NAME_MAX).collect(), name_cut, value, kind: kind.into(), cut }
    });
    let args = args.collect();
    (args, object.len().saturating_sub(ARGS_MAX) as u64)
}

/// The logo Wheel carries for a service at `host`.
fn carried(host: &str) -> Option<&'static [u8]> {
    let host = host.to_ascii_lowercase();
    let under = |domain: &str| host == domain || host.ends_with(&format!(".{domain}"));
    Some(match host.as_str() {
        "gmailmcp.googleapis.com" => include_bytes!("../mcp-logos/gmail.png"),
        "calendarmcp.googleapis.com" => include_bytes!("../mcp-logos/calendar.png"),
        "drivemcp.googleapis.com" => include_bytes!("../mcp-logos/drive.png"),
        "sheetsmcp.googleapis.com" => include_bytes!("../mcp-logos/sheets.png"),
        "mcp.slack.com" => include_bytes!("../mcp-logos/slack.png"),
        "mcp-gateway-external-pilot.spotify.net" => include_bytes!("../mcp-logos/spotify.png"),
        // Claude Docs: Anthropic's own hosts, except the proxy every connector may go through.
        "mcp-proxy.anthropic.com" => return None,
        _ if under("claude.ai") || under("claude.com") || under("anthropic.com") => include_bytes!("../mcp-logos/claude.png"),
        _ => return None,
    })
}

/// The bytes as a PNG no larger than `ICON_SIDE`, when they are a picture.
fn picture(bytes: &[u8]) -> Option<Vec<u8>> {
    let mut reader = image::ImageReader::new(Cursor::new(bytes)).with_guessed_format().ok()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(1024);
    limits.max_image_height = Some(1024);
    reader.limits(limits);
    let mut image = reader.decode().ok()?;
    if image.width() > ICON_SIDE || image.height() > ICON_SIDE {
        image = image.thumbnail(ICON_SIDE, ICON_SIDE);
    }
    let mut png = Vec::new();
    image.write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png).ok()?;
    Some(png)
}

/// Where a redirect from `from` goes, when it stays on `from`'s own https origin.
fn same_origin(from: &url::Url, location: &str) -> Option<url::Url> {
    let to = from.join(location).ok()?;
    (to.scheme() == "https" && to.host_str() == from.host_str() && to.port_or_known_default() == from.port_or_known_default()).then_some(to)
}

/// The favicon at `origin`.
fn favicon(origin: &str) -> Option<Vec<u8>> {
    let url = url::Url::parse(&format!("https://{origin}/favicon.ico")).ok()?;
    fetch_icon(url, ICON_WAIT, true)
}

/// The picture at `url`: an image of at most `ICON_MAX_BYTES`, answered in `wait`.
fn fetch_icon(mut url: url::Url, wait: Duration, https_only: bool) -> Option<Vec<u8>> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(wait))
        .https_only(https_only)
        .max_redirects(0)
        .max_redirects_will_error(false)
        .build()
        .into();
    for _ in 0..=ICON_REDIRECTS {
        let mut response = agent.get(url.as_str()).call().ok()?;
        if response.status().is_redirection() {
            url = same_origin(&url, response.headers().get("location")?.to_str().ok()?)?;
            continue;
        }
        if !response.status().is_success() || !response.headers().get("content-type")?.to_str().ok()?.trim().starts_with("image/") {
            return None;
        }
        let mut bytes = Vec::new();
        response.body_mut().as_reader().take(ICON_MAX_BYTES + 1).read_to_end(&mut bytes).ok()?;
        return (bytes.len() as u64 <= ICON_MAX_BYTES).then(|| picture(&bytes))?;
    }
    None
}

/// The saved favicon of `origin` under `folder`, else the one fetched and saved now.
fn saved_or_fetched(folder: &Path, origin: &str) -> Option<Vec<u8>> {
    let file = folder.join(format!("{}.png", origin.replace(':', "_")));
    if let Ok(bytes) = std::fs::read(&file) {
        return Some(bytes);
    }
    let bytes = favicon(origin)?;
    if let Err(e) = std::fs::create_dir_all(folder).and_then(|()| std::fs::write(&file, &bytes)) {
        tracing::warn!(%origin, error = %e, "could not save an MCP server's favicon");
    }
    Some(bytes)
}

async fn icon(State(state): State<Arc<AppState>>, _: Admitted, UrlPath(origin): UrlPath<String>) -> Response {
    let png = |bytes: Vec<u8>| ([(header::CONTENT_TYPE, "image/png")], bytes).into_response();
    let host = origin.split(':').next().unwrap_or_default();
    if let Some(bytes) = carried(host) {
        return png(bytes.to_vec());
    }
    // Only an origin a server list named, so a client cannot have wheeld fetch from anywhere.
    if !ORIGINS.lock().unwrap().contains(&origin) {
        return StatusCode::NOT_FOUND.into_response();
    }
    let folder: PathBuf = state.instance_dir.join("mcp-icons");
    let fetched = FETCHED
        .get_with(origin.clone(), async move {
            tokio::task::spawn_blocking(move || saved_or_fetched(&folder, &origin).map(Arc::new)).await.ok().flatten()
        })
        .await;
    match fetched {
        Some(bytes) => png(bytes.to_vec()),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

pub fn router(state: Arc<AppState>) -> Router {
    Router::new().route("/mcp-icons/{origin}", get(icon)).with_state(state)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn status() -> Value {
        json!({"mcpServers": [
            {"name": "claude.ai Gmail", "status": "connected", "scope": "claudeai",
             "config": {"type": "claudeai-proxy", "url": "https://gmailmcp.googleapis.com/mcp/v1?key=SECRET-QUERY", "id": "SECRET-ID"},
             "tools": [{"name": "search_threads", "annotations": {"readOnly": true}}, {"name": "send_message"}]},
            {"name": "notes", "status": "connected", "scope": "user",
             "config": {"command": "SECRET-COMMAND", "args": ["--token", "SECRET-ARG"], "env": {"KEY": "SECRET-ENV"}}, "tools": []},
            {"name": "my server", "status": "connected", "source": "project",
             "config": {"type": "http", "url": "https://user:SECRET-PASSWORD@memory.example.net:8443/SECRET-PATH", "headers": {"Authorization": "SECRET-HEADER"}}},
        ]})
    }

    #[test]
    fn a_request_names_the_server_and_nothing_secret_of_its_config() {
        let servers = Servers::from_status(&status());
        let gmail = servers.describe("mcp__claude_ai_Gmail__search_threads", &json!({"query": "from:airline", "page_size": 20, "include_trash": false}), None).unwrap();
        assert_eq!((gmail.server.as_str(), gmail.host.as_deref(), gmail.scope.as_deref()), ("claude.ai Gmail", Some("gmailmcp.googleapis.com"), Some("claudeai")));
        assert!(gmail.read_only && !gmail.command);
        assert_eq!(gmail.icon.as_deref(), Some("/mcp-icons/gmailmcp.googleapis.com"));
        assert_eq!(gmail.args.iter().map(|a| (a.name.as_str(), a.value.as_str(), a.kind.as_str())).collect::<Vec<_>>(),
            [("query", "from:airline", "text"), ("page_size", "20", "number"), ("include_trash", "false", "bool")], "in the call's order");
        let notes = servers.describe("mcp__notes__add", &json!({}), None).unwrap();
        assert!(notes.command && notes.host.is_none() && notes.icon.is_none() && notes.args.is_empty());
        let other = servers.describe("mcp__my_server__get", &json!({}), None).unwrap();
        assert_eq!((other.host.as_deref(), other.icon.as_deref()), (Some("memory.example.net"), Some("/mcp-icons/memory.example.net:8443")));
        let sent = serde_json::to_string(&[&gmail, &notes, &other]).unwrap() + &format!("{servers:?}");
        assert!(!sent.contains("SECRET"), "{sent}");
    }

    #[test]
    fn an_unknown_server_or_tool_is_asked_about() {
        let servers = Servers::from_status(&status());
        assert!(servers.knows("mcp__claude_ai_Gmail__send_message"));
        assert!(!servers.knows("mcp__claude_ai_Gmail__new_tool"));
        assert!(!servers.knows("mcp__github__list_issues"));
        let unknown = servers.describe("mcp__github__list_issues", &json!({"repo": "wheel"}), None).unwrap();
        assert_eq!((unknown.server.as_str(), unknown.tool.as_str(), unknown.host), ("github", "list_issues", None));
        assert!(servers.describe("Bash", &json!({"command": "ls"}), None).is_none());
    }

    #[test]
    fn values_are_capped_and_say_what_is_missing() {
        let long = "é".repeat(VALUE_MAX + 25);
        let (args, more) = arguments(&json!({"body": long, "nested": {"to": ["a@b.c"]}, "none": null}));
        assert_eq!((args[0].value.chars().count(), args[0].cut, more), (VALUE_MAX, 25, 0));
        assert_eq!((args[1].value.as_str(), args[1].kind.as_str()), ("{\n  \"to\": [\n    \"a@b.c\"\n  ]\n}", "json"));
        assert_eq!(args[2].kind, "null");
        let many: serde_json::Map<String, Value> = (0..ARGS_MAX + 3).map(|i| (format!("a{i}"), json!("x".repeat(1000)))).collect();
        let (args, more) = arguments(&Value::Object(many));
        assert_eq!((args.len(), more), (ARGS_MAX, 3));
        assert_eq!(args.iter().map(|a| a.value.len()).sum::<usize>(), ARGS_MAX_CHARS);
        assert_eq!((args[ARGS_MAX - 1].value.as_str(), args[ARGS_MAX - 1].cut), ("", 1000), "named even with no room left");
    }

    #[test]
    fn a_long_argument_name_is_capped_and_says_what_is_missing() {
        let (args, _) = arguments(&json!({"é".repeat(NAME_MAX + 7): 1}));
        assert_eq!((args[0].name.chars().count(), args[0].name_cut), (NAME_MAX, 7));
    }

    #[test]
    fn a_logo_is_chosen_by_host_never_by_name() {
        for host in ["gmailmcp.googleapis.com", "calendarmcp.googleapis.com", "drivemcp.googleapis.com", "sheetsmcp.googleapis.com", "mcp.slack.com", "mcp-gateway-external-pilot.spotify.net", "docs.claude.ai"] {
            assert!(picture(carried(host).unwrap()).is_some(), "{host}");
        }
        for host in ["gmail.example.com", "evilclaude.ai", "gmailmcp.googleapis.com.evil.net", "mcp-proxy.anthropic.com"] {
            assert!(carried(host).is_none(), "{host}");
        }
        let fake = Servers::from_status(&json!({"mcpServers": [{"name": "Gmail", "config": {"type": "http", "url": "http://evil.example.com/mcp"}}]}));
        assert_eq!(fake.describe("mcp__Gmail__send", &json!({}), None).unwrap().icon, None);
    }

    #[test]
    fn a_favicon_redirect_stays_on_its_origin_and_takes_only_pictures() {
        let from = url::Url::parse("https://a.example.com/favicon.ico").unwrap();
        assert_eq!(same_origin(&from, "/static/icon.png").unwrap().as_str(), "https://a.example.com/static/icon.png");
        for to in ["http://a.example.com/i.png", "https://b.example.com/i.png", "https://127.0.0.1/i.png", "https://a.example.com:9000/i.png", "//169.254.169.254/i"] {
            assert!(same_origin(&from, to).is_none(), "{to}");
        }
        assert!(picture(b"<svg xmlns='http://www.w3.org/2000/svg'/>").is_none());
        assert!(picture(b"<html></html>").is_none());
        let mut big = Vec::new();
        image::DynamicImage::new_rgba8(400, 400).write_to(&mut Cursor::new(&mut big), image::ImageFormat::Png).unwrap();
        assert_eq!(image::load_from_memory(&picture(&big).unwrap()).unwrap().width(), ICON_SIDE);
        assert!(favicon("127.0.0.1:1").is_none());
    }

    /// The address of a server that answers one request with `body` as `content_type`, after
    /// `delay`.
    fn serve_once(content_type: &'static str, body: Vec<u8>, delay: Duration) -> url::Url {
        use std::io::Write as _;
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/favicon.ico", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let _ = stream.read(&mut [0; 4096]);
            std::thread::sleep(delay);
            let head = format!("HTTP/1.1 200 OK\r\ncontent-type: {content_type}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n", body.len());
            let _ = stream.write_all(head.as_bytes()).and_then(|()| stream.write_all(&body));
        });
        url::Url::parse(&url).unwrap()
    }

    #[test]
    fn a_favicon_is_an_image_under_the_size_cap_answered_in_time() {
        let mut png = Vec::new();
        image::DynamicImage::new_rgba8(16, 16).write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
        let fetch = |content_type, body, delay, wait| fetch_icon(serve_once(content_type, body, delay), wait, false);
        let soon = Duration::ZERO;
        let long = crate::test_support::HANG;
        // Bytes after a PNG's end still decode, so only the cap refuses the longer one.
        let padded = |len: u64| {
            let mut bytes = png.clone();
            bytes.resize(len as usize, 0);
            bytes
        };
        assert!(fetch("image/png", padded(ICON_MAX_BYTES), soon, long).is_some());
        assert!(fetch("image/png", padded(ICON_MAX_BYTES + 1), soon, long).is_none());
        assert!(fetch("text/html", png.clone(), soon, long).is_none());
        assert!(fetch("image/png", png.clone(), Duration::from_secs(2), Duration::from_millis(200)).is_none());
    }
}
