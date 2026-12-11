//! Минимальный HTTP/1.1 клиент на `std::net::TcpStream` для локального API Станции (:8088).
//!
//! Без TLS, без C-зависимостей. `Connection: close`, общий дедлайн на весь запрос,
//! поддержка `Content-Length` и `Transfer-Encoding: chunked` (Go `net/http` шлёт chunked для
//! ответов > 2 КБ без явной длины, например `/api/logs` и `/api/config`).

use std::fmt;
use std::io::{self, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::time::{Duration, Instant};

pub const MAX_RESPONSE_BYTES: usize = 4 * 1024 * 1024;
pub const USER_AGENT: &str = concat!("KatyaCast/", env!("CARGO_PKG_VERSION"));

#[derive(Debug)]
pub enum HttpError {
    Connect(io::Error),
    Timeout,
    Io(io::Error),
    BadResponse(String),
    TooLarge,
}

impl fmt::Display for HttpError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            HttpError::Connect(e) => write!(f, "нет соединения со Станцией: {e}"),
            HttpError::Timeout => write!(f, "Станция не ответила вовремя (таймаут)"),
            HttpError::Io(e) => write!(f, "ошибка сети: {e}"),
            HttpError::BadResponse(s) => write!(f, "некорректный HTTP-ответ: {s}"),
            HttpError::TooLarge => write!(f, "слишком большой ответ"),
        }
    }
}

impl std::error::Error for HttpError {}

#[derive(Debug, Clone)]
pub struct HttpResponse {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl HttpResponse {
    pub fn header(&self, name: &str) -> Option<&str> {
        let n = name.to_ascii_lowercase();
        self.headers.iter().find(|(k, _)| *k == n).map(|(_, v)| v.as_str())
    }

    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }
}

/// Выполнить запрос: новое TCP-соединение, таймаут на connect и общий таймаут на обмен.
pub fn request(
    addr: SocketAddr,
    method: &str,
    path: &str,
    body: Option<&[u8]>,
    connect_timeout: Duration,
    timeout: Duration,
) -> Result<HttpResponse, HttpError> {
    let stream = TcpStream::connect_timeout(&addr, connect_timeout).map_err(HttpError::Connect)?;
    request_on_stream(stream, &addr.to_string(), method, path, body, timeout)
}

/// Сформировать сырой HTTP/1.1 запрос.
pub fn build_request(host: &str, method: &str, path: &str, body: Option<&[u8]>) -> Vec<u8> {
    let body = body.unwrap_or(&[]);
    let mut req = Vec::with_capacity(256 + body.len());
    let _ = write!(
        req,
        "{method} {path} HTTP/1.1\r\nHost: {host}\r\nUser-Agent: {USER_AGENT}\r\nAccept: application/json, text/plain, */*\r\nConnection: close\r\n"
    );
    if method != "GET" && method != "HEAD" {
        let _ = write!(req, "Content-Type: application/json; charset=utf-8\r\nContent-Length: {}\r\n", body.len());
    }
    req.extend_from_slice(b"\r\n");
    req.extend_from_slice(body);
    req
}

/// Выполнить запрос на уже открытом соединении (автопоиск переиспользует TCP-пробу порта).
pub fn request_on_stream(
    mut stream: TcpStream,
    host: &str,
    method: &str,
    path: &str,
    body: Option<&[u8]>,
    timeout: Duration,
) -> Result<HttpResponse, HttpError> {
    let deadline = Instant::now() + timeout;
    let _ = stream.set_nodelay(true);
    let req = build_request(host, method, path, body);
    stream.set_write_timeout(Some(remaining(deadline)?)).map_err(HttpError::Io)?;
    stream.write_all(&req).map_err(|e| if is_timeout(&e) { HttpError::Timeout } else { HttpError::Io(e) })?;

    let mut buf: Vec<u8> = Vec::with_capacity(4096);
    let mut chunk = [0u8; 4096];
    loop {
        let rem = remaining(deadline)?;
        stream.set_read_timeout(Some(rem)).map_err(HttpError::Io)?;
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                buf.extend_from_slice(&chunk[..n]);
                if buf.len() > MAX_RESPONSE_BYTES {
                    return Err(HttpError::TooLarge);
                }
                if is_complete(&buf) {
                    break;
                }
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) if is_timeout(&e) => return Err(HttpError::Timeout),
            Err(e) => {
                if buf.is_empty() {
                    return Err(HttpError::Io(e));
                }
                break; // пусть парсер решит, полон ли ответ
            }
        }
    }
    parse_response(&buf)
}

fn remaining(deadline: Instant) -> Result<Duration, HttpError> {
    let now = Instant::now();
    if now >= deadline {
        return Err(HttpError::Timeout);
    }
    Ok((deadline - now).max(Duration::from_millis(1)))
}

fn is_timeout(e: &io::Error) -> bool {
    matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut)
}

pub fn find_header_end(buf: &[u8]) -> Option<usize> {
    buf.windows(4).position(|w| w == &b"\r\n\r\n"[..]).map(|p| p + 4)
}

fn parse_head(head: &str) -> Result<(u16, Vec<(String, String)>), HttpError> {
    let mut lines = head.split("\r\n");
    let status_line = lines.next().unwrap_or("");
    let mut parts = status_line.split_whitespace();
    let proto = parts.next().unwrap_or("");
    if !proto.starts_with("HTTP/") {
        return Err(HttpError::BadResponse(format!("строка статуса '{status_line:.60}'")));
    }
    let status = parts
        .next()
        .and_then(|s| s.parse::<u16>().ok())
        .ok_or_else(|| HttpError::BadResponse(format!("код статуса '{status_line:.60}'")))?;
    let mut headers = Vec::new();
    for line in lines {
        if line.is_empty() {
            continue;
        }
        if let Some((k, v)) = line.split_once(':') {
            headers.push((k.trim().to_ascii_lowercase(), v.trim().to_string()));
        }
    }
    Ok((status, headers))
}

fn header<'a>(headers: &'a [(String, String)], name: &str) -> Option<&'a str> {
    headers.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str())
}

fn is_chunked(headers: &[(String, String)]) -> bool {
    header(headers, "transfer-encoding").map(|v| v.to_ascii_lowercase().contains("chunked")).unwrap_or(false)
}

fn content_length(headers: &[(String, String)]) -> Option<usize> {
    header(headers, "content-length").and_then(|v| v.trim().parse::<usize>().ok())
}

fn is_complete(buf: &[u8]) -> bool {
    let Some(he) = find_header_end(buf) else { return false };
    let head = String::from_utf8_lossy(&buf[..he]);
    let Ok((status, headers)) = parse_head(&head) else { return false };
    let body = &buf[he..];
    if status == 204 || status == 304 || (100..200).contains(&status) {
        return true;
    }
    if is_chunked(&headers) {
        decode_chunked(body).is_some()
    } else if let Some(cl) = content_length(&headers) {
        body.len() >= cl
    } else {
        false // читаем до EOF
    }
}

/// Разобрать полный сырой ответ.
pub fn parse_response(buf: &[u8]) -> Result<HttpResponse, HttpError> {
    let he = find_header_end(buf).ok_or_else(|| {
        HttpError::BadResponse(if buf.is_empty() { "пустой ответ".into() } else { "нет конца заголовков".into() })
    })?;
    let head = String::from_utf8_lossy(&buf[..he]);
    let (status, headers) = parse_head(&head)?;
    let raw = &buf[he..];
    let body = if is_chunked(&headers) {
        decode_chunked(raw).ok_or_else(|| HttpError::BadResponse("обрезанный chunked-ответ".into()))?
    } else if let Some(cl) = content_length(&headers) {
        if raw.len() < cl {
            return Err(HttpError::BadResponse(format!("обрезанное тело: {} из {cl} байт", raw.len())));
        }
        raw[..cl].to_vec()
    } else {
        raw.to_vec()
    };
    Ok(HttpResponse { status, headers, body })
}

/// Декодер `Transfer-Encoding: chunked`. `None` — ещё не всё пришло или мусор.
pub fn decode_chunked(data: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(data.len());
    let mut pos = 0usize;
    loop {
        let rest = data.get(pos..)?;
        let rel = rest.windows(2).position(|w| w == &b"\r\n"[..])?;
        let line = std::str::from_utf8(&rest[..rel]).ok()?;
        let size_str = line.split(';').next().unwrap_or("").trim();
        let size = usize::from_str_radix(size_str, 16).ok()?;
        pos += rel + 2;
        if size == 0 {
            return Some(out);
        }
        let end = pos.checked_add(size)?;
        out.extend_from_slice(data.get(pos..end)?);
        pos = end;
        if data.get(pos..pos + 2)? != &b"\r\n"[..] {
            return None;
        }
        pos += 2;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::thread;

    #[test]
    fn builds_valid_requests() {
        let r = String::from_utf8(build_request("10.0.0.2:8088", "POST", "/api/volume", Some(br#"{"percent":40}"#))).expect("utf8");
        assert!(r.starts_with("POST /api/volume HTTP/1.1\r\nHost: 10.0.0.2:8088\r\n"));
        assert!(r.contains("Content-Length: 14\r\n"));
        assert!(r.contains("Connection: close\r\n"));
        assert!(r.ends_with("\r\n\r\n{\"percent\":40}"));
        let g = String::from_utf8(build_request("h", "GET", "/api/status", None)).expect("utf8");
        assert!(!g.contains("Content-Length"));
        assert!(g.ends_with("\r\n\r\n"));
    }

    #[test]
    fn parses_content_length_and_chunked() {
        let a = b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 11\r\n\r\n{\"ok\":true}";
        let r = parse_response(a).expect("cl");
        assert_eq!(r.status, 200);
        assert_eq!(r.text(), "{\"ok\":true}");
        assert_eq!(r.header("Content-Type"), Some("application/json"));
        assert!(is_complete(a));

        let c = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n4\r\nWiki\r\n6;ext=1\r\npedia \r\nE\r\nin \r\n\r\nchunks.\r\n0\r\n\r\n";
        let r = parse_response(c).expect("chunked");
        assert_eq!(r.text(), "Wikipedia in \r\n\r\nchunks.");
        assert!(is_complete(c));
        assert!(!is_complete(&c[..c.len() - 8]));

        let bad = b"HTTP/1.1 400 Bad Request\r\nContent-Length: 12\r\n\r\nempty query\n";
        let r = parse_response(bad).expect("400");
        assert_eq!(r.status, 400);
        assert_eq!(r.text().trim(), "empty query");

        assert!(parse_response(b"").is_err());
        assert!(parse_response(b"SSH-2.0-OpenSSH\r\n\r\n").is_err());
        assert!(parse_response(b"HTTP/1.1 200 OK\r\nContent-Length: 50\r\n\r\nshort").is_err());
    }

    #[test]
    fn real_tcp_roundtrip_with_deadline() {
        let l = TcpListener::bind("127.0.0.1:0").expect("bind");
        let addr = l.local_addr().expect("addr");
        let h = thread::spawn(move || {
            let (mut s, _) = l.accept().expect("accept");
            let mut b = [0u8; 1024];
            let n = s.read(&mut b).expect("read");
            let req = String::from_utf8_lossy(&b[..n]).into_owned();
            let body = "line1\nline2";
            let resp = format!("HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nTransfer-Encoding: chunked\r\n\r\n{:x}\r\n{}\r\n0\r\n\r\n", body.len(), body);
            s.write_all(resp.as_bytes()).expect("write");
            // держим соединение открытым: клиент должен завершиться сам по концу chunked
            thread::sleep(Duration::from_millis(800));
            req
        });
        let t0 = Instant::now();
        let r = request(addr, "GET", "/api/logs", None, Duration::from_millis(500), Duration::from_secs(3)).expect("req");
        assert!(t0.elapsed() < Duration::from_millis(700), "не ждём EOF");
        assert_eq!(r.text(), "line1\nline2");
        let req = h.join().expect("join");
        assert!(req.starts_with("GET /api/logs HTTP/1.1\r\n"));
    }

    #[test]
    fn times_out_on_silent_server() {
        let l = TcpListener::bind("127.0.0.1:0").expect("bind");
        let addr = l.local_addr().expect("addr");
        let h = thread::spawn(move || {
            let (_s, _) = l.accept().expect("accept");
            thread::sleep(Duration::from_millis(900));
        });
        let t0 = Instant::now();
        let r = request(addr, "GET", "/api/status", None, Duration::from_millis(500), Duration::from_millis(300));
        assert!(matches!(r, Err(HttpError::Timeout)), "{r:?}");
        assert!(t0.elapsed() < Duration::from_millis(800));
        let _ = h.join();
    }
}
