use crate::paths;
use crate::tools::MAX_OUTPUT;
use reqwest::Url;
use reqwest::blocking::{Client, ClientBuilder};
use reqwest::redirect::Policy;
use serde::Deserialize;
use std::env;
use std::fs;
use std::io::Read;
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

const TIMEOUT: Duration = Duration::from_secs(20);
const MAX_BYTES: u64 = 512 * 1024;
const MAX_QUERY_CHARS: usize = 600;
const MAX_REDIRECTS: usize = 5;
const SEARCH_URL: &str = "https://api.search.brave.com/res/v1/web/search";
const DEFAULT_KEY_ENV: &str = "BRAVE_SEARCH_API_KEY";
const RESULT_COUNT: usize = 8;
const WRAP_WIDTH: usize = 100;

#[derive(Deserialize, Default)]
struct ConfigFile {
    search: Option<SearchConfig>,
}

#[derive(Deserialize, Default)]
struct SearchConfig {
    api_key_env: Option<String>,
}

pub fn config_path() -> Option<PathBuf> {
    match env::var_os("LIGHT_WEB_CONFIG") {
        Some(path) => Some(PathBuf::from(path)),
        None => paths::home_file(".config/light/web.json"),
    }
}

fn builder() -> ClientBuilder {
    Client::builder().timeout(TIMEOUT).user_agent("light/0.1")
}

fn redirect_policy() -> Policy {
    Policy::custom(|attempt| {
        if attempt.previous().len() >= MAX_REDIRECTS {
            return attempt.error("too many redirects");
        }
        if validate_url(attempt.url().as_str()).is_err() {
            return attempt.error("redirect to a local or unsupported URL");
        }
        attempt.follow()
    })
}

fn client() -> Result<Client, String> {
    builder()
        .redirect(redirect_policy())
        .build()
        .map_err(|err| format!("Could not create the HTTP client: {err}"))
}

fn search_client() -> Result<Client, String> {
    builder()
        .redirect(Policy::none())
        .build()
        .map_err(|err| format!("Could not create the HTTP client: {err}"))
}

fn key_variable(path: Option<&Path>) -> String {
    path.and_then(|path| fs::read_to_string(path).ok())
        .and_then(|text| serde_json::from_str::<ConfigFile>(&text).ok())
        .and_then(|file| file.search.and_then(|search| search.api_key_env))
        .unwrap_or_else(|| DEFAULT_KEY_ENV.to_string())
}

pub fn search_key() -> Result<String, String> {
    search_key_with(config_path().as_deref())
}

fn search_key_with(path: Option<&Path>) -> Result<String, String> {
    let var = key_variable(path);
    env::var(&var).map_err(|_| {
        format!("environment variable {var} is missing; set it to a Brave Search API key")
    })
}

pub fn search(query: &str, cancel: &AtomicBool) -> String {
    if cancel.load(Ordering::SeqCst) {
        return "Cancelled by the user.".to_string();
    }
    if query.chars().count() > MAX_QUERY_CHARS {
        return format!("Error: search query is too long (max {MAX_QUERY_CHARS} characters)");
    }
    let key = match search_key() {
        Ok(key) => key,
        Err(err) => return format!("Error: {err}"),
    };
    let client = match search_client() {
        Ok(client) => client,
        Err(err) => return format!("Error: {err}"),
    };
    search_with(&client, SEARCH_URL, query, &key)
}

fn search_with(client: &Client, endpoint: &str, query: &str, key: &str) -> String {
    let response = match client
        .get(endpoint)
        .header("X-Subscription-Token", key)
        .header("Accept", "application/json")
        .query(&[
            ("q", query),
            ("count", &RESULT_COUNT.to_string()),
            ("text_decorations", "false"),
        ])
        .send()
    {
        Ok(response) => response,
        Err(err) => return format!("Error: search request failed: {err}"),
    };
    let status = response.status();
    let mut body = String::new();
    if let Err(err) = response.take(MAX_BYTES).read_to_string(&mut body) {
        return format!("Error: could not read the search response: {err}");
    }
    if !status.is_success() {
        let value: serde_json::Value = serde_json::from_str(&body).unwrap_or_default();
        let reason = value["error"]["detail"]
            .as_str()
            .filter(|s| !s.is_empty())
            .or_else(|| value["error"]["code"].as_str())
            .unwrap_or("");
        let mut message = format!("Error: Brave Search returned {status}");
        if !reason.is_empty() {
            message.push_str(&format!(" ({reason})"));
        }
        return message;
    }
    match format_results(&body) {
        Ok(text) => truncate(text),
        Err(err) => format!("Error: {err}"),
    }
}

fn format_results(body: &str) -> Result<String, String> {
    let value: serde_json::Value =
        serde_json::from_str(body).map_err(|err| format!("invalid search response: {err}"))?;
    let results = value["web"]["results"]
        .as_array()
        .ok_or_else(|| "search response has no web results".to_string())?;
    let mut out = String::new();
    for (index, result) in results.iter().take(RESULT_COUNT).enumerate() {
        let title = result["title"].as_str().unwrap_or("(no title)");
        let url = result["url"].as_str().unwrap_or("");
        let description = result["description"].as_str().unwrap_or("");
        out.push_str(&format!("{}. {title}\n   {url}\n", index + 1));
        if !description.is_empty() {
            out.push_str(&format!("   {description}\n"));
        }
    }
    if out.is_empty() {
        return Ok("No search results.".to_string());
    }
    Ok(out.trim_end().to_string())
}

pub fn fetch(url: &str, cancel: &AtomicBool) -> String {
    if cancel.load(Ordering::SeqCst) {
        return "Cancelled by the user.".to_string();
    }
    if let Err(err) = validate_url(url) {
        return format!("Error: {err}");
    }
    let client = match client() {
        Ok(client) => client,
        Err(err) => return format!("Error: {err}"),
    };
    fetch_with(&client, url)
}

fn is_private_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => {
            ip.is_loopback()
                || ip.is_private()
                || ip.is_link_local()
                || ip.is_unspecified()
                || ip.is_multicast()
                || ip.is_broadcast()
        }
        IpAddr::V6(ip) => {
            ip.to_ipv4_mapped()
                .is_some_and(|v4| is_private_ip(IpAddr::V4(v4)))
                || ip.is_loopback()
                || ip.is_unique_local()
                || ip.is_unicast_link_local()
                || ip.is_unspecified()
                || ip.is_multicast()
        }
    }
}

fn validate_url(url: &str) -> Result<Url, String> {
    let parsed = Url::parse(url).map_err(|err| format!("invalid URL: {err}"))?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err("only http and https URLs are supported".to_string());
    }
    let host = parsed.host_str().unwrap_or_default();
    let name = host.trim_end_matches('.');
    if name.eq_ignore_ascii_case("localhost") || name.to_ascii_lowercase().ends_with(".localhost") {
        return Err("local and metadata addresses are not allowed".to_string());
    }
    let address = name
        .trim_start_matches('[')
        .trim_end_matches(']')
        .parse::<IpAddr>();
    if let Ok(ip) = address
        && is_private_ip(ip)
    {
        return Err("local and metadata addresses are not allowed".to_string());
    }
    Ok(parsed)
}

fn fetch_with(client: &Client, url: &str) -> String {
    let response = match client.get(url).send() {
        Ok(response) => response,
        Err(err) => return format!("Error: fetch request failed: {err}"),
    };
    let status = response.status();
    let final_url = response.url().to_string();
    let content_type = response
        .headers()
        .get("content-type")
        .and_then(|value| value.to_str().ok())
        .unwrap_or("")
        .to_string();
    let mut bytes = Vec::new();
    if let Err(err) = response.take(MAX_BYTES).read_to_end(&mut bytes) {
        return format!("Error: could not read the page: {err}");
    }
    if !status.is_success() {
        let snippet: String = String::from_utf8_lossy(&bytes).chars().take(200).collect();
        let mut message = format!("Error: fetch returned {status}");
        if !snippet.is_empty() {
            message.push_str(&format!(" ({})", snippet.trim()));
        }
        return message;
    }
    let is_html = content_type.contains("html") || content_type.is_empty();
    let is_text = content_type.starts_with("text/")
        || content_type.contains("json")
        || content_type.contains("xml");
    if !is_html && !is_text {
        return format!("Error: unsupported content type: {content_type}");
    }
    let text = if is_html {
        match html2text::config::plain().string_from_read(&bytes[..], WRAP_WIDTH) {
            Ok(text) => text,
            Err(err) => return format!("Error: could not parse HTML: {err}"),
        }
    } else {
        String::from_utf8_lossy(&bytes).into_owned()
    };
    let mut out = String::new();
    if final_url != url {
        out.push_str(&format!("URL: {final_url}\n\n"));
    }
    out.push_str(&text);
    truncate(out)
}

fn truncate(text: String) -> String {
    if text.chars().count() <= MAX_OUTPUT {
        return text;
    }
    let mut out: String = text.chars().take(MAX_OUTPUT).collect();
    out.push_str("\n[truncated]");
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::thread;

    static NO_CANCEL: AtomicBool = AtomicBool::new(false);

    fn test_client() -> Client {
        builder()
            .no_proxy()
            .redirect(redirect_policy())
            .build()
            .unwrap()
    }

    fn serve(
        status: &str,
        content_type: &str,
        body: &str,
        extra_headers: &str,
    ) -> (String, std::sync::mpsc::Receiver<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let status = status.to_string();
        let content_type = content_type.to_string();
        let body = body.to_string();
        let extra_headers = extra_headers.to_string();
        let (tx, rx) = std::sync::mpsc::channel();
        thread::spawn(move || {
            let (mut stream, _) = match listener.accept() {
                Ok(connection) => connection,
                Err(_) => return,
            };
            let mut buf = [0u8; 4096];
            let n = stream.read(&mut buf).unwrap_or(0);
            let request = String::from_utf8_lossy(&buf[..n]).into_owned();
            let response = format!(
                "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\n{extra_headers}Connection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(response.as_bytes());
            let _ = tx.send(request);
        });
        (format!("http://{addr}/test"), rx)
    }

    #[test]
    fn search_formats_results_and_sends_the_token_and_query() {
        let (url, seen) = serve(
            "200 OK",
            "application/json",
            r#"{"web":{"results":[{"title":"Rust","url":"https://rust-lang.org","description":"A language"},{"title":"Other","url":"https://example.org"}]}}"#,
            "",
        );
        let client = test_client();
        let out = search_with(&client, &url, "rust borrow checker", "secret-token");
        let request = seen.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(
            request
                .to_lowercase()
                .contains("x-subscription-token: secret-token")
        );
        assert!(request.contains("q=rust+borrow+checker"));
        assert!(out.contains("1. Rust\n   https://rust-lang.org\n   A language"));
        assert!(out.contains("2. Other\n   https://example.org"));
        assert!(!out.contains("secret-token"));
    }

    #[test]
    fn search_reports_api_errors() {
        let (url, _seen) = serve(
            "403 Forbidden",
            "application/json",
            r#"{"error":{"code":"API_KEY_EXPIRED","detail":"The key has expired"}}"#,
            "",
        );
        let client = test_client();
        let out = search_with(&client, &url, "rust", "bad-token");
        assert_eq!(
            out,
            "Error: Brave Search returned 403 Forbidden (The key has expired)"
        );
    }

    #[test]
    fn fetch_converts_html_to_plain_text() {
        let (url, _seen) = serve(
            "200 OK",
            "text/html; charset=utf-8",
            "<html><head><title>Demo</title><style>body{color:red}</style></head><body><h1>Heading</h1><script>alert(1)</script><p>Visible text</p></body></html>",
            "",
        );
        let client = test_client();
        let out = fetch_with(&client, &url);
        assert!(out.contains("Heading"));
        assert!(out.contains("Visible text"));
        assert!(!out.contains("<script>"));
        assert!(!out.contains("alert(1)"));
        assert!(!out.contains("color:red"));
    }

    #[test]
    fn fetch_truncates_long_pages() {
        let body = "word ".repeat(4000);
        let (url, _seen) = serve("200 OK", "text/plain", &body, "");
        let client = test_client();
        let out = fetch_with(&client, &url);
        assert!(out.ends_with("[truncated]"));
        assert!(out.chars().count() <= MAX_OUTPUT + "\n[truncated]".len());
    }

    #[test]
    fn fetch_refuses_redirects_to_local_urls() {
        let (url, _seen) = serve(
            "302 Found",
            "text/plain",
            "",
            "Location: http://127.0.0.1/secret\r\n",
        );
        let out = fetch_with(&test_client(), &url);
        assert!(out.contains("error following redirect"), "{out}");
    }

    #[test]
    fn fetch_rejects_binary_content_types() {
        let (url, _seen) = serve("200 OK", "application/pdf", "%PDF-1.4", "");
        let out = fetch_with(&test_client(), &url);
        assert_eq!(out, "Error: unsupported content type: application/pdf");
    }

    #[test]
    fn fetch_rejects_non_http_and_local_urls() {
        assert!(fetch("ftp://example.com", &NO_CANCEL).contains("only http and https"));
        assert!(fetch("not a url", &NO_CANCEL).contains("invalid URL"));
        for url in [
            "http://localhost:8080",
            "http://localhost./test",
            "http://sub.localhost/test",
            "http://127.0.0.1:8080",
            "http://127.0.0.2/test",
            "http://10.0.0.1/test",
            "http://192.168.1.1/test",
            "http://169.254.169.254/latest/meta-data",
            "http://[::1]/test",
            "http://[::ffff:127.0.0.1]/test",
            "http://[fd00::1]/test",
        ] {
            assert!(
                fetch(url, &NO_CANCEL).contains("not allowed"),
                "expected {url} to be rejected"
            );
        }
    }

    #[test]
    fn search_rejects_overlong_queries() {
        let query = "x".repeat(MAX_QUERY_CHARS + 1);
        assert_eq!(
            search(&query, &NO_CANCEL),
            "Error: search query is too long (max 600 characters)"
        );
    }

    #[test]
    fn config_selects_the_key_variable_without_storing_the_key() {
        let dir = crate::testing::temp_dir("web-config");
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("web.json");
        fs::write(
            &path,
            r#"{"search":{"api_key_env":"LIGHT_TEST_UNSET_BRAVE_KEY"}}"#,
        )
        .unwrap();
        assert_eq!(key_variable(Some(&path)), "LIGHT_TEST_UNSET_BRAVE_KEY");
        assert_eq!(key_variable(None), DEFAULT_KEY_ENV);
        let err = search_key_with(Some(&path)).unwrap_err();
        assert!(err.contains("LIGHT_TEST_UNSET_BRAVE_KEY"));
        assert!(!fs::read_to_string(&path).unwrap().contains("secret"));
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn cancel_stops_web_tools_before_the_request() {
        let cancel = AtomicBool::new(true);
        assert_eq!(search("rust", &cancel), "Cancelled by the user.");
        assert_eq!(
            fetch("https://example.com", &cancel),
            "Cancelled by the user."
        );
    }
}
