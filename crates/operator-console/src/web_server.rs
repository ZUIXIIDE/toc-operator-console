use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::shared_hub::{AnnotationAction, RemoteCommandRequest, SharedHub};

const INDEX_HTML: &str = include_str!("../web/index.html");
const FAVICON_ICO: &[u8] = include_bytes!("../assets/app_icon.ico");

pub fn spawn_web_server(hub: Arc<Mutex<SharedHub>>, preferred_port: u16) {
    std::thread::Builder::new()
        .name("ron-toc-web".into())
        .spawn(move || run_server(hub, preferred_port))
        .ok();
}

fn run_server(hub: Arc<Mutex<SharedHub>>, preferred_port: u16) {
    let mut bound = None;
    for port in preferred_port..preferred_port.saturating_add(12) {
        if let Ok(listener) = TcpListener::bind(("0.0.0.0", port)) {
            if let Ok(mut h) = hub.lock() {
                h.bound_port = port;
            }
            bound = Some(listener);
            break;
        }
    }

    let Some(listener) = bound else {
        return;
    };

    for stream in listener.incoming().flatten() {
        let hub_clone = Arc::clone(&hub);
        std::thread::spawn(move || {
            let _ = handle_connection(stream, hub_clone);
        });
    }
}

struct HttpRequest {
    method: String,
    path: String,
    query: String,
    headers: HashMap<String, String>,
    body: Vec<u8>,
}

fn parse_http_request(stream: &mut TcpStream) -> Option<HttpRequest> {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let mut reader = BufReader::new(stream.try_clone().ok()?);

    let mut request_line = String::new();
    if reader.read_line(&mut request_line).ok()? == 0 {
        return None;
    }
    let mut parts = request_line.split_whitespace();
    let method = parts.next()?.to_uppercase();
    let raw_target = parts.next()?;
    let (path, query) = match raw_target.split_once('?') {
        Some((p, q)) => (p.to_string(), q.to_string()),
        None => (raw_target.to_string(), String::new()),
    };

    let mut headers = HashMap::new();
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).ok()? == 0 {
            break;
        }
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if trimmed.is_empty() {
            break;
        }
        if let Some((k, v)) = trimmed.split_once(':') {
            headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
        }
    }

    let content_len = headers
        .get("content-length")
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(0)
        .min(512 * 1024);

    let mut body = vec![0u8; content_len];
    if content_len > 0 {
        reader.read_exact(&mut body).ok()?;
    }

    Some(HttpRequest {
        method,
        path,
        query,
        headers,
        body,
    })
}

fn parse_query_param(query: &str, key: &str) -> Option<String> {
    for pair in query.split('&') {
        if let Some((k, v)) = pair.split_once('=') {
            if k == key {
                return Some(v.to_string());
            }
        }
    }
    None
}

fn write_response(
    stream: &mut TcpStream,
    status: &str,
    content_type: &str,
    extra_headers: &str,
    body: &[u8],
) -> std::io::Result<()> {
    let head = format!(
        "HTTP/1.1 {status}\r\n\
         Content-Type: {content_type}\r\n\
         Content-Length: {}\r\n\
         Access-Control-Allow-Origin: *\r\n\
         Access-Control-Allow-Headers: Content-Type, X-Operator-Pin\r\n\
         Access-Control-Allow-Methods: GET, POST, OPTIONS\r\n\
         Connection: close\r\n\
         {extra_headers}\r\n",
        body.len()
    );
    stream.write_all(head.as_bytes())?;
    stream.write_all(body)?;
    stream.flush()
}

fn handle_connection(mut stream: TcpStream, hub: Arc<Mutex<SharedHub>>) -> std::io::Result<()> {
    let Some(req) = parse_http_request(&mut stream) else {
        return Ok(());
    };

    if req.method == "OPTIONS" {
        return write_response(&mut stream, "204 No Content", "text/plain", "", &[]);
    }

    match (req.method.as_str(), req.path.as_str()) {
        ("GET", "/") | ("GET", "/index.html") => write_response(
            &mut stream,
            "200 OK",
            "text/html; charset=utf-8",
            "Cache-Control: no-cache\r\n",
            INDEX_HTML.as_bytes(),
        ),

        ("GET", "/favicon.ico") => write_response(
            &mut stream,
            "200 OK",
            "image/x-icon",
            "Cache-Control: public, max-age=86400\r\n",
            FAVICON_ICO,
        ),

        ("GET", "/api/state") => {
            let json = if let Ok(h) = hub.lock() {
                h.snapshot_json.as_bytes().to_vec()
            } else {
                b"{}".to_vec()
            };
            write_response(
                &mut stream,
                "200 OK",
                "application/json",
                "Cache-Control: no-store\r\n",
                &json,
            )
        }

        ("GET", "/api/stream") => {
            let _ = stream.set_nodelay(true);
            let _ = stream.set_write_timeout(Some(Duration::from_secs(5)));
            let head = "HTTP/1.1 200 OK\r\n\
                        Content-Type: text/event-stream\r\n\
                        Cache-Control: no-cache\r\n\
                        Access-Control-Allow-Origin: *\r\n\
                        Connection: keep-alive\r\n\r\n";
            stream.write_all(head.as_bytes())?;
            stream.flush()?;

            let mut last_sent_seq = 0u64;
            let mut idle_ticks = 0u32;
            loop {
                let next = if let Ok(h) = hub.lock() {
                    if h.snapshot_seq != last_sent_seq {
                        Some((h.snapshot_seq, Arc::clone(&h.snapshot_json)))
                    } else {
                        None
                    }
                } else {
                    None
                };

                if let Some((seq, payload)) = next {
                    last_sent_seq = seq;
                    idle_ticks = 0;
                    if stream
                        .write_all(format!("data: {payload}\n\n").as_bytes())
                        .is_err()
                    {
                        break;
                    }
                    if stream.flush().is_err() {
                        break;
                    }
                } else {
                    idle_ticks += 1;
                    // Periodic SSE comment keepalive every ~5s when idle
                    if idle_ticks >= 300 {
                        idle_ticks = 0;
                        if stream.write_all(b": keepalive\n\n").is_err() || stream.flush().is_err() {
                            break;
                        }
                    }
                }
                std::thread::sleep(Duration::from_millis(16));
            }
            Ok(())
        }

        ("GET", path) if path.starts_with("/api/floor/") => {
            let idx_str = path.trim_start_matches("/api/floor/");
            let Ok(idx) = idx_str.parse::<usize>() else {
                return write_response(
                    &mut stream,
                    "400 Bad Request",
                    "application/json",
                    "",
                    br#"{"error":"bad_floor_index"}"#,
                );
            };
            let mode = parse_query_param(&req.query, "mode").and_then(|v| v.parse::<u8>().ok());
            let hd = parse_query_param(&req.query, "hd").map(|v| v == "1" || v == "true");
            let webp_opt = if let Ok(h) = hub.lock() {
                h.get_floor_webp(idx, mode, hd)
                    .map(|entry| entry.webp_bytes.clone())
            } else {
                None
            };
            match webp_opt {
                Some(bytes) => write_response(
                    &mut stream,
                    "200 OK",
                    "image/webp",
                    "Cache-Control: public, max-age=3600\r\n",
                    &bytes,
                ),
                None => write_response(
                    &mut stream,
                    "404 Not Found",
                    "application/json",
                    "",
                    br#"{"error":"floor_not_ready"}"#,
                ),
            }
        }

        ("POST", "/api/annotations") => {
            let provided_pin = req.headers.get("x-operator-pin").map(String::as_str);
            let Ok(mut h) = hub.lock() else {
                return write_response(
                    &mut stream,
                    "500 Internal Server Error",
                    "application/json",
                    "",
                    br#"{"error":"lock_failed"}"#,
                );
            };
            if !h.verify_pin(provided_pin) {
                return write_response(
                    &mut stream,
                    "403 Forbidden",
                    "application/json",
                    "",
                    br#"{"error":"invalid_pin"}"#,
                );
            }
            match serde_json::from_slice::<AnnotationAction>(&req.body) {
                Ok(action) => {
                    h.apply_annotation_action(action);
                    let resp = format!(r#"{{"ok":true,"rev":{}}}"#, h.annotations.rev);
                    write_response(&mut stream, "200 OK", "application/json", "", resp.as_bytes())
                }
                Err(e) => {
                    let resp = format!(r#"{{"error":"{}"}}"#, e.to_string().replace('"', "'"));
                    write_response(
                        &mut stream,
                        "400 Bad Request",
                        "application/json",
                        "",
                        resp.as_bytes(),
                    )
                }
            }
        }

        ("POST", "/api/command") => {
            let provided_pin = req.headers.get("x-operator-pin").map(String::as_str);
            let Ok(mut h) = hub.lock() else {
                return write_response(
                    &mut stream,
                    "500 Internal Server Error",
                    "application/json",
                    "",
                    br#"{"error":"lock_failed"}"#,
                );
            };
            if !h.verify_pin(provided_pin) {
                return write_response(
                    &mut stream,
                    "403 Forbidden",
                    "application/json",
                    "",
                    br#"{"error":"invalid_pin"}"#,
                );
            }
            match serde_json::from_slice::<RemoteCommandRequest>(&req.body) {
                Ok(cmd) => {
                    h.pending_commands.push(cmd);
                    write_response(&mut stream, "200 OK", "application/json", "", br#"{"ok":true}"#)
                }
                Err(e) => {
                    let resp = format!(r#"{{"error":"{}"}}"#, e.to_string().replace('"', "'"));
                    write_response(
                        &mut stream,
                        "400 Bad Request",
                        "application/json",
                        "",
                        resp.as_bytes(),
                    )
                }
            }
        }

        _ => write_response(
            &mut stream,
            "404 Not Found",
            "application/json",
            "",
            br#"{"error":"not_found"}"#,
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shared_hub::{encode_lossless_webp, MapVariantKey};

    #[test]
    fn pin_verification_and_webp_cache_work() {
        let hub = SharedHub::new(true);
        {
            let mut h = hub.lock().unwrap();
            assert!(h.verify_pin(None)); // OFF by default
            h.pin_enabled = true;
            h.operator_pin = "4217".into();
            assert!(!h.verify_pin(None));
            assert!(!h.verify_pin(Some("0000")));
            assert!(h.verify_pin(Some("4217")));

            let rgba = vec![120u8; 4 * 4 * 4];
            let webp = encode_lossless_webp(&rgba, 4, 4).expect("encode webp");
            let key = MapVariantKey {
                floor_index: 0,
                visual_mode: 1,
                hd: false,
            };
            h.store_floor_webp_bytes(key, webp);
            let cached = h.get_floor_webp(0, Some(1), Some(false)).expect("cache hit");
            assert_eq!(&cached.webp_bytes[0..4], b"RIFF");
            assert_eq!(&cached.webp_bytes[8..12], b"WEBP");
        }
    }
}
