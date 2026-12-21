//! A stand-in for `hex service --embedded` used only by the dictation engine
//! tests. It speaks the documented Hex API 2 handshake and HTTP routes, plus
//! the few CLI shapes HARU reads (`--version`, `model list --json`).
//!
//! Each test copies the compiled fixture into its own directory next to a
//! `scenario.txt` of `key=value` lines:
//!
//! ```text
//! model_present=true       # /models and `hex model list`
//! prepare=ok               # or prepare_error=<code>, prepare_hang_ms=<ms>
//! transcripts=one|two      # per transcription request, last one repeats
//! hang_first_ms=5000       # delay the first transcription request
//! hang_ms=100              # delay every transcription request
//! transcribe_error=<code>  # answer 400 {"code": …}
//! crash_after=1            # exit after the Nth transcription request
//! crash_once=true          # … only once (a marker file records the crash)
//! bad_handshake=true       # print a malformed startup line
//! ```
//!
//! It never opens a microphone, loads a model or writes audio: request bodies
//! are read to keep the HTTP connection honest and then discarded.

use std::io::{BufRead, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

const TOKEN: &str = "hex_test_token_0123456789abcdef0123456789abcdef";

fn scenario_dir() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|path| path.parent().map(PathBuf::from))
        .unwrap_or_else(|| PathBuf::from("."))
}

fn scenario() -> Vec<(String, String)> {
    let Ok(text) = std::fs::read_to_string(scenario_dir().join("scenario.txt")) else {
        return Vec::new();
    };
    text.lines()
        .filter_map(|line| {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                return None;
            }
            let (key, value) = line.split_once('=')?;
            Some((key.trim().to_string(), value.trim().to_string()))
        })
        .collect()
}

fn value(scenario: &[(String, String)], key: &str) -> Option<String> {
    scenario
        .iter()
        .find(|(name, _)| name == key)
        .map(|(_, value)| value.clone())
}

fn flag(scenario: &[(String, String)], key: &str, default: bool) -> bool {
    value(scenario, key)
        .map(|value| value != "false" && value != "0")
        .unwrap_or(default)
}

fn number(scenario: &[(String, String)], key: &str) -> Option<u64> {
    value(scenario, key).and_then(|value| value.parse().ok())
}

fn model_entry(installed: bool) -> String {
    format!(
        concat!(
            "{{\"id\":\"parakeet_unified_en\",\"name\":\"Parakeet Unified English\",",
            "\"installed\":{},\"verified\":{},\"managed\":false,\"downloadBytes\":null,",
            "\"languages\":[\"en\"],\"supportsLanguageDetection\":false,\"source\":\"hex\"}}"
        ),
        installed, installed
    )
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let scenario = scenario();
    if args.iter().any(|argument| argument == "--version") {
        println!("hex 3.8.1");
        return;
    }
    if args.first().map(String::as_str) == Some("model") {
        let installed = flag(&scenario, "model_present", true);
        println!(
            "{{\"version\":6,\"status\":\"models\",\"models\":[{{\"id\":\"parakeet_unified_en\",\"name\":\"Parakeet Unified English\",\"languages\":[\"en\"],\"size\":\"731 MB\",\"installed\":{},\"selected\":{}}}]}}",
            installed, installed
        );
        return;
    }
    if args.first().map(String::as_str) == Some("service") {
        service(&scenario);
        return;
    }
    eprintln!("fake hex: unsupported arguments {args:?}");
    std::process::exit(2);
}

fn service(scenario: &[(String, String)]) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback");
    let port = listener.local_addr().expect("local address").port();
    if flag(scenario, "bad_handshake", false) {
        println!("this is not the handshake");
    } else {
        println!(
            "{{\"type\":\"ready\",\"url\":\"http://127.0.0.1:{port}\",\"token\":\"{TOKEN}\",\"apiVersion\":\"2\",\"pid\":{}}}",
            std::process::id()
        );
    }
    let _ = std::io::stdout().flush();

    // The host owns stdin as the lifetime lease; EOF means shut down.
    thread::spawn(|| {
        let stdin = std::io::stdin();
        let mut lock = stdin.lock();
        let mut line = String::new();
        loop {
            line.clear();
            match lock.read_line(&mut line) {
                Ok(0) | Err(_) => break,
                Ok(_) => {}
            }
        }
        std::process::exit(0);
    });

    let counter = Arc::new(AtomicU64::new(0));
    for stream in listener.incoming() {
        let Ok(stream) = stream else { continue };
        let scenario = scenario.to_vec();
        let counter = Arc::clone(&counter);
        thread::spawn(move || handle(stream, &scenario, &counter));
    }
}

fn handle(mut stream: TcpStream, scenario: &[(String, String)], counter: &AtomicU64) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
    let mut buffer = Vec::new();
    let mut chunk = [0u8; 4096];
    let header_end = loop {
        match stream.read(&mut chunk) {
            Ok(0) | Err(_) => return,
            Ok(read) => buffer.extend_from_slice(&chunk[..read]),
        }
        if let Some(position) = find(&buffer, b"\r\n\r\n") {
            break position + 4;
        }
        if buffer.len() > 64 * 1024 {
            return;
        }
    };
    let header = String::from_utf8_lossy(&buffer[..header_end]).into_owned();
    let mut lines = header.split("\r\n");
    let request = lines.next().unwrap_or_default();
    let mut parts = request.split_whitespace();
    let method = parts.next().unwrap_or_default().to_string();
    let target = parts.next().unwrap_or_default().to_string();
    let path = target.split('?').next().unwrap_or_default().to_string();
    let mut content_length = 0usize;
    for line in lines {
        if let Some((name, value)) = line.split_once(':') {
            if name.eq_ignore_ascii_case("content-length") {
                content_length = value.trim().parse().unwrap_or(0);
            }
        }
    }
    let mut body = buffer[header_end..].to_vec();
    while body.len() < content_length {
        match stream.read(&mut chunk) {
            Ok(0) | Err(_) => break,
            Ok(read) => body.extend_from_slice(&chunk[..read]),
        }
    }
    // Audio is intentionally discarded here; the fixture never persists it.
    respond(stream, &method, &path, scenario, counter);
}

fn respond(
    mut stream: TcpStream,
    method: &str,
    path: &str,
    scenario: &[(String, String)],
    counter: &AtomicU64,
) {
    let installed = flag(scenario, "model_present", true);
    if method == "GET" && path == "/health" {
        return json(&mut stream, 200, "{\"version\":\"3.8.1\",\"apiVersion\":\"2\"}");
    }
    if method == "GET" && path == "/models" {
        let entry = if installed {
            model_entry(true)
        } else {
            model_entry(false)
        };
        return json(&mut stream, 200, &format!("[{entry}]"));
    }
    if method == "POST" && path.starts_with("/models/") && path.ends_with("/prepare") {
        if let Some(error) = value(scenario, "prepare_error") {
            return json(&mut stream, 400, &format!("{{\"code\":\"{error}\"}}"));
        }
        if value(scenario, "prepare").as_deref() == Some("error") {
            return json(&mut stream, 400, "{\"code\":\"model-prepare-failed\"}");
        }
        if let Some(ms) = number(scenario, "prepare_hang_ms") {
            thread::sleep(Duration::from_millis(ms));
        }
        return sse(
            &mut stream,
            &["{\"type\":\"loading\"}", "{\"type\":\"ok\"}"],
        );
    }
    if method == "POST" && path == "/transcriptions" {
        let request = counter.fetch_add(1, Ordering::SeqCst) + 1;
        if let Some(crash_after) = number(scenario, "crash_after") {
            let marker = scenario_dir().join("crashed.marker");
            let once = flag(scenario, "crash_once", false);
            if request >= crash_after && !(once && marker.exists()) {
                let _ = std::fs::write(&marker, b"1");
                std::process::exit(23);
            }
        }
        let hang = if request == 1 {
            number(scenario, "hang_first_ms").or_else(|| number(scenario, "hang_ms"))
        } else {
            number(scenario, "hang_ms")
        };
        if let Some(ms) = hang {
            thread::sleep(Duration::from_millis(ms));
        }
        if let Some(error) = value(scenario, "transcribe_error") {
            return json(&mut stream, 400, &format!("{{\"code\":\"{error}\"}}"));
        }
        let transcripts = value(scenario, "transcripts").unwrap_or_else(|| "hello world".into());
        let list: Vec<&str> = transcripts.split('|').collect();
        let text = list[(request as usize - 1).min(list.len() - 1)];
        let escaped = text.replace('\\', "\\\\").replace('"', "\\\"");
        return json(
            &mut stream,
            200,
            &format!("{{\"transcript\":\"{escaped}\",\"durationMs\":1000}}"),
        );
    }
    json(&mut stream, 404, "{\"code\":\"not-found\"}");
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

fn json(stream: &mut TcpStream, status: u16, body: &str) {
    write_response(stream, status, "application/json", body.as_bytes());
}

fn sse(stream: &mut TcpStream, events: &[&str]) {
    let body: String = events
        .iter()
        .map(|event| format!("data: {event}\n\n"))
        .collect();
    write_response(stream, 200, "text/event-stream", body.as_bytes());
}

fn write_response(stream: &mut TcpStream, status: u16, content_type: &str, body: &[u8]) {
    let reason = match status {
        200 => "OK",
        201 => "Created",
        204 => "No Content",
        400 => "Bad Request",
        401 => "Unauthorized",
        404 => "Not Found",
        409 => "Conflict",
        _ => "Error",
    };
    let head = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    let _ = stream.write_all(head.as_bytes());
    let _ = stream.write_all(body);
    let _ = stream.flush();
}
