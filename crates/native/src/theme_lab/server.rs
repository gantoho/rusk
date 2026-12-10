//! Loopback HTTP server for the theme lab.
//!
//! The surface is deliberately tiny: the embedded page, the current token map
//! and three POST endpoints (preview, save, validate). Requests must carry the
//! one-time token from the page URL, and a present `Origin` must be loopback.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use serde_json::{Map, Value, json};
use theme::Theme;
use tiny_http::{Header, Method, Request, Response, Server};

use super::LabEvent;
use super::css::{self, Diagnostic};

const PAGE: &str = include_str!("../../../app/assets/theme-lab.html");
const RECV_TIMEOUT: Duration = Duration::from_millis(250);

/// The thread-side handle returned to [`super::Lab`].
pub struct Running {
    pub url: String,
    pub stop: Arc<AtomicBool>,
}

struct Shared {
    /// The theme the page starts from; previews never mutate it, so the page can
    /// always reset to a known state.
    base: Theme,
    draft: Mutex<Theme>,
    path: Mutex<Option<PathBuf>>,
    project_root: Option<PathBuf>,
    token: String,
    events: Sender<LabEvent>,
}

pub fn start(
    base: Theme,
    path: Option<PathBuf>,
    project_root: Option<PathBuf>,
    events: Sender<LabEvent>,
) -> Result<Running, String> {
    let server = Server::http("127.0.0.1:0").map_err(|error| error.to_string())?;
    let address = server
        .server_addr()
        .to_ip()
        .ok_or_else(|| "主题实验室：无法解析监听地址".to_owned())?;
    let token = make_token();

    let shared = Arc::new(Shared {
        draft: Mutex::new(base.clone()),
        base,
        path: Mutex::new(path),
        project_root,
        token,
        events,
    });

    // The token travels in the page URL; the page forwards it on every API call.
    let url = format!(
        "http://127.0.0.1:{}/?token={}",
        address.port(),
        shared.token
    );

    let stop = Arc::new(AtomicBool::new(false));
    let thread_stop = Arc::clone(&stop);
    thread::Builder::new()
        .name("theme-lab".to_owned())
        .spawn(move || {
            while !thread_stop.load(Ordering::Relaxed) {
                match server.recv_timeout(RECV_TIMEOUT) {
                    Ok(Some(request)) => handle(request, &shared),
                    Ok(None) => {}
                    Err(_) => break,
                }
            }
        })
        .map_err(|error| error.to_string())?;

    Ok(Running { url, stop })
}

/// A token that is hard to guess but needs no cryptography crate: the clock plus
/// the process id is enough for a loopback-only development tool.
fn make_token() -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or_default();
    format!("{:x}{:x}", nanos, std::process::id())
}

fn handle(request: Request, shared: &Shared) {
    if !authorized(&request, shared) || !loopback_origin(&request) {
        respond_text(request, 403, "forbidden");
        return;
    }

    let path = request.url().split('?').next().unwrap_or("/").to_owned();
    match (request.method().clone(), path.as_str()) {
        (Method::Get, "/") => respond_html(request, 200, PAGE),
        (Method::Get, "/api/theme") => {
            let draft = shared.draft.lock().expect("theme lock").clone();
            let path = shared.path.lock().expect("path lock").clone();
            respond_json(request, 200, theme_payload(&draft, path.as_deref()));
        }
        (Method::Post, "/api/preview") => preview(request, shared),
        (Method::Post, "/api/save") => save(request, shared),
        (Method::Post, "/api/validate") => validate(request, shared),
        (Method::Post, "/api/reset") => reset(request, shared),
        _ => respond_text(request, 404, "not found"),
    }
}

fn preview(mut request: Request, shared: &Shared) {
    let Some(stylesheet) = read_stylesheet(&mut request) else {
        respond_json(
            request,
            400,
            json!({ "ok": false, "message": "请求体不是有效的 JSON" }),
        );
        return;
    };

    let mut draft = shared.base.clone();
    let diagnostics = css::apply(&mut draft, &stylesheet);
    *shared.draft.lock().expect("theme lock") = draft.clone();
    let _ = shared.events.send(LabEvent::Theme(Box::new(draft.clone())));

    respond_json(
        request,
        200,
        json!({
            "ok": diagnostics.iter().all(|diagnostic| diagnostic.warning),
            "vars": vars_map(&draft),
            "diagnostics": diagnostics_payload(&diagnostics),
        }),
    );
}

fn validate(mut request: Request, shared: &Shared) {
    let Some(stylesheet) = read_stylesheet(&mut request) else {
        respond_json(
            request,
            400,
            json!({ "ok": false, "message": "请求体不是有效的 JSON" }),
        );
        return;
    };

    let mut draft = shared.base.clone();
    let diagnostics = css::apply(&mut draft, &stylesheet);
    respond_json(
        request,
        200,
        json!({
            "ok": diagnostics.iter().all(|diagnostic| diagnostic.warning),
            "diagnostics": diagnostics_payload(&diagnostics),
        }),
    );
}

fn save(mut request: Request, shared: &Shared) {
    let Some(stylesheet) = read_stylesheet(&mut request) else {
        respond_json(
            request,
            400,
            json!({ "ok": false, "message": "请求体不是有效的 JSON" }),
        );
        return;
    };

    let mut draft = shared.base.clone();
    let diagnostics = css::apply(&mut draft, &stylesheet);
    if diagnostics.iter().any(|diagnostic| !diagnostic.warning) {
        respond_json(
            request,
            400,
            json!({
                "ok": false,
                "message": "存在无效值，未保存",
                "diagnostics": diagnostics_payload(&diagnostics),
            }),
        );
        return;
    }

    let target = shared
        .path
        .lock()
        .expect("path lock")
        .clone()
        .unwrap_or_else(|| default_path(shared, &draft));

    // The lab edits a resolved theme, so it must save a self-contained file: a
    // copied theme cannot depend on a parent that may not sit beside it.
    let mut snapshot = draft.clone();
    snapshot.meta.extends = None;

    match theme::save_file(&target, &snapshot) {
        Ok(()) => {
            *shared.path.lock().expect("path lock") = Some(target.clone());
            *shared.draft.lock().expect("theme lock") = draft.clone();
            let _ = shared.events.send(LabEvent::Saved(target.clone()));
            respond_json(
                request,
                200,
                json!({
                    "ok": true,
                    "path": target.display().to_string(),
                    "vars": vars_map(&draft),
                    "diagnostics": diagnostics_payload(&diagnostics),
                }),
            );
        }
        Err(error) => respond_json(
            request,
            500,
            json!({
                "ok": false,
                "message": error.to_string(),
                "diagnostics": diagnostics_payload(&diagnostics),
            }),
        ),
    }
}

fn reset(request: Request, shared: &Shared) {
    *shared.draft.lock().expect("theme lock") = shared.base.clone();
    let _ = shared
        .events
        .send(LabEvent::Theme(Box::new(shared.base.clone())));
    let path = shared.path.lock().expect("path lock").clone();
    respond_json(request, 200, theme_payload(&shared.base, path.as_deref()));
}

/// Where to write when the lab was opened without an on-disk theme.
fn default_path(shared: &Shared, current: &Theme) -> PathBuf {
    let name = theme::slug(&current.meta.name);
    let file = format!("{name}.toml");
    if let Some(root) = shared.project_root.as_deref() {
        return theme::project_dir(root).join(file);
    }
    if let Some(dir) = theme::global_dir() {
        return dir.join(file);
    }
    PathBuf::from(file)
}

fn read_stylesheet(request: &mut Request) -> Option<String> {
    let mut body = String::new();
    request
        .as_reader()
        .take(css::MAX_CSS as u64 + 1)
        .read_to_string(&mut body)
        .ok()?;
    if body.len() > css::MAX_CSS {
        return None;
    }
    let value: Value = serde_json::from_str(&body).ok()?;
    value.get("css").and_then(Value::as_str).map(str::to_owned)
}

fn theme_payload(theme: &Theme, path: Option<&Path>) -> Value {
    let entries: Vec<Value> = css::entries(theme)
        .into_iter()
        .map(|entry| {
            json!({
                "name": entry.name,
                "value": entry.value,
                "kind": entry.kind,
                "group": entry.group,
                "label": entry.label,
                "unit": entry.unit,
            })
        })
        .collect();

    json!({
        "name": theme.meta.name,
        "path": path.map(|path| path.display().to_string()),
        "css": css::to_css(theme),
        "vars": vars_map(theme),
        "entries": entries,
    })
}

fn vars_map(theme: &Theme) -> Value {
    let map: Map<String, Value> = css::vars(theme)
        .into_iter()
        .map(|(name, value)| (name, Value::String(value)))
        .collect();
    Value::Object(map)
}

fn diagnostics_payload(diagnostics: &[Diagnostic]) -> Vec<Value> {
    diagnostics
        .iter()
        .map(|diagnostic| {
            json!({
                "name": diagnostic.name,
                "message": diagnostic.message,
                "warning": diagnostic.warning,
            })
        })
        .collect()
}

fn authorized(request: &Request, shared: &Shared) -> bool {
    if token_of(request.url()).is_some_and(|token| token == shared.token) {
        return true;
    }
    request
        .headers()
        .iter()
        .any(|header| header.field.equiv("x-lab-token") && header.value.as_str() == shared.token)
}

fn token_of(url: &str) -> Option<&str> {
    url.split_once('?')?
        .1
        .split('&')
        .find_map(|pair| pair.strip_prefix("token="))
}

fn loopback_origin(request: &Request) -> bool {
    request
        .headers()
        .iter()
        .find(|header| header.field.equiv("origin"))
        .is_none_or(|header| {
            let origin = header.value.as_str();
            origin.starts_with("http://127.0.0.1") || origin.starts_with("http://localhost")
        })
}

fn respond_text(request: Request, status: u16, body: &str) {
    respond_with(request, status, "text/plain; charset=utf-8", body);
}

fn respond_html(request: Request, status: u16, body: &str) {
    respond_with(request, status, "text/html; charset=utf-8", body);
}

fn respond_with(request: Request, status: u16, content_type: &str, body: &str) {
    let header =
        Header::from_bytes("Content-Type", content_type).expect("static content type is valid");
    let _ = request.respond(
        // Every body is a known length, so `Content-Length` is exact. Raising the
        // chunked threshold above any body keeps tiny_http from switching the page
        // to chunked encoding, where a chunk header can land inside a multi-byte
        // UTF-8 character and leave the stream invalid.
        Response::from_string(body.to_owned())
            .with_status_code(status)
            .with_chunked_threshold(usize::MAX)
            .with_header(header),
    );
}

fn respond_json(request: Request, status: u16, body: Value) {
    let header = Header::from_bytes("Content-Type", "application/json; charset=utf-8")
        .expect("static content type is valid");
    let _ = request.respond(
        Response::from_string(body.to_string())
            .with_status_code(status)
            .with_chunked_threshold(usize::MAX)
            .with_header(header),
    );
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};
    use std::net::TcpStream;

    use super::*;

    fn split(url: &str) -> (String, String) {
        let rest = url.strip_prefix("http://").expect("http url");
        let (address, query) = rest.split_once('/').expect("path");
        let token = query
            .split_once("token=")
            .map(|(_, token)| token.to_owned())
            .expect("token");
        (address.to_owned(), token)
    }

    /// A raw HTTP/1.1 request; `Connection: close` keeps the read simple.
    fn call(address: &str, method: &str, path: &str, body: &str) -> (u16, String) {
        let mut stream = TcpStream::connect(address).expect("connect");
        let request = format!(
            "{method} {path} HTTP/1.1\r\nHost: {address}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        stream.write_all(request.as_bytes()).expect("write request");
        let mut response = String::new();
        stream.read_to_string(&mut response).expect("read response");
        let status = response
            .lines()
            .next()
            .and_then(|line| line.split(' ').nth(1))
            .and_then(|code| code.parse().ok())
            .expect("status line");
        let body = response
            .split_once("\r\n\r\n")
            .map(|(_, body)| body.to_owned())
            .unwrap_or_default();
        (status, body)
    }

    fn unique_dir(label: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        // The system temp directory may be sandboxed away from the editor;
        // the workspace target directory always exists and is writable.
        let base = std::env::var_os("CARGO_TARGET_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target"));
        base.join("test-tmp")
            .join(format!("rusk-lab-{label}-{}-{nanos}", std::process::id()))
    }

    #[test]
    fn requires_the_page_token() {
        let (sender, _events) = std::sync::mpsc::channel();
        let running = start(Theme::default(), None, None, sender).expect("server");
        let (address, token) = split(&running.url);

        let (forbidden, _) = call(&address, "GET", "/api/theme", "");
        assert_eq!(forbidden, 403);

        let (page_status, page) = call(&address, "GET", &format!("/?token={token}"), "");
        assert_eq!(page_status, 200);
        assert!(page.contains("主题实验室"), "the page is embedded");

        let (status, body) = call(&address, "GET", &format!("/api/theme?token={token}"), "");
        assert_eq!(status, 200);
        assert!(body.contains("\"entries\""), "{body}");
        running.stop.store(true, Ordering::Relaxed);
    }

    #[test]
    fn preview_pushes_the_parsed_theme() {
        let (sender, events) = std::sync::mpsc::channel();
        let running = start(Theme::default(), None, None, sender).expect("server");
        let (address, token) = split(&running.url);

        let (status, body) = call(
            &address,
            "POST",
            &format!("/api/preview?token={token}"),
            r##"{"css":"--shell-accent: #ff0000;"}"##,
        );
        assert_eq!(status, 200);
        assert!(body.contains("\"ok\":true"), "{body}");

        match events.recv_timeout(Duration::from_secs(2)) {
            Ok(LabEvent::Theme(theme)) => {
                assert_eq!(theme.colors.shell.accent.to_hex(), "#ff0000");
            }
            other => panic!("unexpected event: {other:?}"),
        }
        running.stop.store(true, Ordering::Relaxed);
    }

    #[test]
    fn save_rejects_invalid_values_and_writes_valid_ones() {
        let dir = unique_dir("save");
        std::fs::create_dir_all(&dir).expect("create dir");
        let path = dir.join("lab.toml");

        let (sender, _events) = std::sync::mpsc::channel();
        let running = start(Theme::default(), Some(path.clone()), None, sender).expect("server");
        let (address, token) = split(&running.url);

        let (invalid, _) = call(
            &address,
            "POST",
            &format!("/api/save?token={token}"),
            r##"{"css":"--metrics-sidebar-width: 9999px;"}"##,
        );
        assert_eq!(invalid, 400);
        assert!(!path.exists(), "invalid stylesheets are not written");

        let (saved, _) = call(
            &address,
            "POST",
            &format!("/api/save?token={token}"),
            r##"{"css":"--shell-accent: #ff0000;"}"##,
        );
        assert_eq!(saved, 200);
        let text = std::fs::read_to_string(&path).expect("saved theme");
        assert!(text.contains("ff0000"), "{text}");

        running.stop.store(true, Ordering::Relaxed);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
