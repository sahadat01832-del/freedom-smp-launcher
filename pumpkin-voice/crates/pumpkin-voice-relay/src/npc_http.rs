//! Tiny HTTPS/1.1 JSON client used by the text AI layer.
//! Uses the same rustls + webpki-roots stack as the Live API WebSocket client.

use std::sync::{Arc, OnceLock};
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio_rustls::TlsConnector;
use tokio_rustls::rustls::pki_types::ServerName;
use tokio_rustls::rustls::{ClientConfig, RootCertStore};

const MAX_RESPONSE_BYTES: usize = 1024 * 1024;

fn tls_config() -> Arc<ClientConfig> {
    static CONFIG: OnceLock<Arc<ClientConfig>> = OnceLock::new();
    CONFIG
        .get_or_init(|| {
            #[allow(deprecated)]
            let _ = rustls::crypto::ring::default_provider().install_default();
            let mut roots = RootCertStore::empty();
            roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
            #[allow(deprecated)]
            let cfg = ClientConfig::builder()
                .with_root_certificates(roots)
                .with_no_client_auth();
            Arc::new(cfg)
        })
        .clone()
}

fn parse_https_url(url: &str) -> Result<(String, u16, String), String> {
    let rest = url
        .strip_prefix("https://")
        .ok_or_else(|| "only https:// URLs are supported".to_string())?;
    let (host_port, path) = match rest.find('/') {
        Some(idx) => (&rest[..idx], rest[idx..].to_string()),
        None => (rest, "/".to_string()),
    };
    let (host, port) = match host_port.rsplit_once(':') {
        Some((h, p)) => (
            h.to_string(),
            p.parse::<u16>().map_err(|_| "invalid port".to_string())?,
        ),
        None => (host_port.to_string(), 443),
    };
    if host.is_empty() {
        return Err("missing host".to_string());
    }
    Ok((host, port, path))
}

fn decode_chunked(mut raw: &str) -> String {
    let mut out = String::new();
    while let Some((size_line, rest)) = raw.split_once("\r\n") {
        let Ok(size) = usize::from_str_radix(size_line.trim().split(';').next().unwrap_or(""), 16)
        else {
            break;
        };
        if size == 0 {
            break;
        }
        if rest.len() < size {
            break;
        }
        out.push_str(&rest[..size]);
        raw = rest[size..].strip_prefix("\r\n").unwrap_or("");
    }
    out
}

fn parse_content_length(head: &str) -> Option<usize> {
    for line in head.lines().skip(1) {
        if let Some((name, val)) = line.split_once(':') {
            if name.trim().eq_ignore_ascii_case("content-length") {
                return val.trim().parse::<usize>().ok();
            }
        }
    }
    None
}

fn is_chunked_header(head: &str) -> bool {
    head.lines().skip(1).any(|line| {
        if let Some((name, val)) = line.split_once(':') {
            name.trim().eq_ignore_ascii_case("transfer-encoding")
                && val.to_ascii_lowercase().contains("chunked")
        } else {
            false
        }
    })
}

/// Returns `true` when `buf` already holds a complete HTTP/1.1 response, so servers
/// that close TCP without sending TLS `close_notify` (e.g. Google `HTTPServer2`)
/// are not misreported as `UnexpectedEof` failures.
fn has_complete_http_response(buf: &[u8]) -> bool {
    let text = String::from_utf8_lossy(buf);
    let Some((head, body)) = text.split_once("\r\n\r\n") else {
        return false;
    };
    if is_chunked_header(head) {
        return body == "0\r\n\r\n" || body.ends_with("\r\n0\r\n\r\n");
    }
    if let Some(len) = parse_content_length(head) {
        return body.as_bytes().len() >= len;
    }
    // Connection: close response with neither Transfer-Encoding: chunked nor Content-Length.
    !body.is_empty()
}

/// Performs one HTTPS request with `Connection: close` and returns `(status, body)`.
pub async fn request(
    method: &str,
    url: &str,
    headers: &[(&str, &str)],
    body: Option<&str>,
) -> Result<(u16, String), String> {
    let (host, port, path) = parse_https_url(url)?;
    let addr = format!("{host}:{port}");
    let tcp = tokio::time::timeout(Duration::from_secs(10), TcpStream::connect(&addr))
        .await
        .map_err(|_| "connect timeout".to_string())?
        .map_err(|e| format!("connect: {e}"))?;
    let server_name = ServerName::try_from(host.clone()).map_err(|e| format!("sni: {e}"))?;
    let connector = TlsConnector::from(tls_config());
    let mut tls = tokio::time::timeout(Duration::from_secs(10), connector.connect(server_name, tcp))
        .await
        .map_err(|_| "tls timeout".to_string())?
        .map_err(|e| format!("tls: {e}"))?;

    let payload = body.unwrap_or("");
    let mut req = format!(
        "{method} {path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\nAccept-Encoding: identity\r\n"
    );
    for (k, v) in headers {
        req.push_str(&format!("{k}: {v}\r\n"));
    }
    if body.is_some() {
        req.push_str("Content-Type: application/json\r\n");
        req.push_str(&format!("Content-Length: {}\r\n", payload.len()));
    }
    req.push_str("\r\n");
    req.push_str(payload);
    tls.write_all(req.as_bytes())
        .await
        .map_err(|e| format!("write: {e}"))?;
    tls.flush().await.ok();

    let mut buf = Vec::with_capacity(4096);
    let mut chunk = [0u8; 4096];
    loop {
        let read_res = tokio::time::timeout(Duration::from_secs(20), tls.read(&mut chunk))
            .await
            .map_err(|_| "read timeout".to_string())?;
        let n = match read_res {
            Ok(0) => break,
            Ok(n) => n,
            Err(e)
                if e.kind() == std::io::ErrorKind::UnexpectedEof
                    && has_complete_http_response(&buf) =>
            {
                break;
            }
            Err(e) => return Err(format!("read: {e}")),
        };
        buf.extend_from_slice(&chunk[..n]);
        if has_complete_http_response(&buf) {
            break;
        }
        if buf.len() > MAX_RESPONSE_BYTES {
            buf.truncate(MAX_RESPONSE_BYTES);
            break;
        }
    }
    let text = String::from_utf8_lossy(&buf);
    let (head, body_raw) = text
        .split_once("\r\n\r\n")
        .ok_or_else(|| "malformed HTTP response".to_string())?;
    let status = head
        .lines()
        .next()
        .and_then(|l| l.split_whitespace().nth(1))
        .and_then(|s| s.parse::<u16>().ok())
        .ok_or_else(|| "missing HTTP status".to_string())?;
    let body = if is_chunked_header(head) {
        decode_chunked(body_raw)
    } else {
        body_raw.to_string()
    };
    Ok((status, body))
}

pub fn url_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len() * 2);
    for b in input.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char);
            }
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_complete_chunked_and_content_length_responses() {
        let chunked_ok = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n2\r\nOK\r\n0\r\n\r\n";
        let chunked_partial = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n2\r\nOK\r\n";
        let cl_ok = b"HTTP/1.1 404 Not Found\r\nContent-Length: 5\r\n\r\nerror";
        let cl_partial = b"HTTP/1.1 404 Not Found\r\nContent-Length: 10\r\n\r\nerror";
        assert!(has_complete_http_response(chunked_ok));
        assert!(!has_complete_http_response(chunked_partial));
        assert!(has_complete_http_response(cl_ok));
        assert!(!has_complete_http_response(cl_partial));
        assert!(!has_complete_http_response(b"HTTP/1.1 200 OK\r\n"));
        assert_eq!(decode_chunked("2\r\nOK\r\n0\r\n\r\n"), "OK");
    }
}
