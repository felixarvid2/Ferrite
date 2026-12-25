//! MCP over streamable HTTP, served by the browser on 127.0.0.1: one request
//! per connection, a JSON reply, no sessions and no event streams.
//!
//! The one intended client is an agent that the user's Ferrite gave the port
//! and a fresh secret token. Anyone else who can reach the port is a threat:
//!
//! - A web page using DNS rebinding reaches the port under its own host name:
//!   `Host` must be exactly `127.0.0.1:<port>`.
//! - A web page posting a form or `fetch`ing 127.0.0.1 directly sends `Origin`:
//!   any `Origin` is refused. It cannot send `Authorization` or a JSON
//!   `Content-Type` without a preflight, and no CORS header is ever sent.
//! - Another local user or program can connect: without the token it gets
//!   nothing (compared in constant time, no hint about how to authenticate).
//! - A client that stalls or floods: the head and body are size limited and
//!   must arrive before one deadline.
//!
//! The caller binds the listener to 127.0.0.1; [`serve`] also drops peers that
//! are not loopback.

use std::io::{Read, Write};
use std::net::{Shutdown, TcpStream};
use std::time::{Duration, Instant};

const MAX_HEAD: usize = 16 * 1024;
const MAX_BODY: usize = 1024 * 1024;
const READ_TIME: Duration = Duration::from_secs(10);
const WRITE_TIMEOUT: Duration = Duration::from_secs(30);
/// How long, and how much, to swallow of a refused request.
const DRAIN_TIME: Duration = Duration::from_millis(250);
const DRAIN_MAX: usize = 2 * MAX_BODY;

/// A new secret for [`serve`]: 32 random bytes as hex. `None` when the OS
/// random source cannot be read; there is deliberately no fallback.
pub fn new_token() -> Option<String> {
    let mut buf = [0u8; 32];
    std::fs::File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut buf))
        .ok()?;
    Some(buf.iter().map(|b| format!("{b:02x}")).collect())
}

/// Handle exactly one request on `stream`, then close it. `answer` gets the
/// JSON body and returns the JSON-RPC reply (`None` for notifications); it
/// may take as long as it needs.
pub fn serve(stream: TcpStream, port: u16, token: &str, answer: &dyn Fn(&str) -> Option<String>) {
    serve_within(stream, port, token, answer, READ_TIME);
}

fn serve_within(
    mut stream: TcpStream,
    port: u16,
    token: &str,
    answer: &dyn Fn(&str) -> Option<String>,
    read_time: Duration,
) {
    if !stream.peer_addr().is_ok_and(|a| a.ip().is_loopback()) {
        return;
    }
    // A listener in non-blocking mode passes that on to its streams on some systems.
    if stream.set_nonblocking(false).is_err()
        || stream.set_write_timeout(Some(WRITE_TIMEOUT)).is_err()
    {
        return;
    }
    let deadline = Instant::now() + read_time;
    match request(&mut stream, port, token, deadline) {
        Ok(body) => match answer(&body) {
            Some(reply) => respond(&mut stream, "200 OK", "application/json", "", &reply),
            None => respond(&mut stream, "202 Accepted", "", "", ""),
        },
        Err(status) => {
            let allow = if status.starts_with("405") {
                "Allow: POST\r\n"
            } else {
                ""
            };
            respond(&mut stream, status, "text/plain", allow, status);
            // Closing with unread input resets the connection, which can
            // destroy the reply before the client has read it.
            drain(&mut stream);
        }
    }
}

fn respond(stream: &mut TcpStream, status: &str, content_type: &str, extra: &str, body: &str) {
    let content_type = if content_type.is_empty() {
        String::new()
    } else {
        format!("Content-Type: {content_type}\r\n")
    };
    let message = format!(
        "HTTP/1.1 {status}\r\n{content_type}{extra}Content-Length: {}\r\n\
         Cache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\n\
         Connection: close\r\n\r\n{body}",
        body.len()
    );
    // A client that went away is not our problem.
    let _ = stream.write_all(message.as_bytes());
    let _ = stream.flush();
}

fn drain(stream: &mut TcpStream) {
    let _ = stream.shutdown(Shutdown::Write);
    let deadline = Instant::now() + DRAIN_TIME;
    let mut sink = [0u8; 4096];
    let mut total = 0;
    while total < DRAIN_MAX {
        match read_by(stream, &mut sink, deadline) {
            Ok(n) => total += n,
            Err(_) => return,
        }
    }
}

/// Read some bytes before `deadline`; `Err` is the HTTP status to refuse with.
fn read_by(
    stream: &mut TcpStream,
    buf: &mut [u8],
    deadline: Instant,
) -> Result<usize, &'static str> {
    const TIMEOUT: &str = "408 Request Timeout";
    const BAD: &str = "400 Bad Request";
    let left = deadline.saturating_duration_since(Instant::now());
    if left.is_zero() {
        return Err(TIMEOUT);
    }
    stream.set_read_timeout(Some(left)).map_err(|_| BAD)?;
    match stream.read(buf) {
        Ok(0) => Err(BAD),
        Ok(n) => Ok(n),
        Err(e) => match e.kind() {
            std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut => Err(TIMEOUT),
            std::io::ErrorKind::Interrupted => Ok(0),
            _ => Err(BAD),
        },
    }
}

/// The request line and the headers the rules look at.
#[derive(Default)]
struct Head<'a> {
    method: &'a str,
    path: &'a str,
    host: Option<&'a str>,
    origin: Option<&'a str>,
    authorization: Option<&'a str>,
    content_length: Option<&'a str>,
    content_type: Option<&'a str>,
    expect: Option<&'a str>,
    transfer_encoding: Option<&'a str>,
}

/// An HTTP token (method or header name).
fn is_token(s: &str) -> bool {
    !s.is_empty()
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b))
}

/// Parse a head without its final empty line. `None`: malformed.
fn parse_head(head: &str) -> Option<Head<'_>> {
    let mut lines = head.split("\r\n");
    let mut request = lines.next()?.split(' ');
    let (method, path, version) = (request.next()?, request.next()?, request.next()?);
    if request.next().is_some()
        || !is_token(method)
        || path.is_empty()
        || !path.bytes().all(|b| b.is_ascii_graphic())
        || version != "HTTP/1.1"
    {
        return None;
    }
    let mut h = Head {
        method,
        path,
        ..Head::default()
    };
    for line in lines {
        // A leading space (obs-fold) fails the name check.
        let (name, value) = line.split_once(':')?;
        if !is_token(name) || value.chars().any(|c| c.is_control() && c != '\t') {
            return None;
        }
        let value = value.trim_matches([' ', '\t']);
        let (slot, once) = match name.to_ascii_lowercase().as_str() {
            "host" => (&mut h.host, true),
            "origin" => (&mut h.origin, true),
            "authorization" => (&mut h.authorization, true),
            "content-length" => (&mut h.content_length, true),
            "content-type" => (&mut h.content_type, false),
            "expect" => (&mut h.expect, false),
            "transfer-encoding" => (&mut h.transfer_encoding, false),
            _ => continue,
        };
        if slot.replace(value).is_some() && once {
            return None;
        }
    }
    Some(h)
}

/// Equality in time that depends only on the lengths.
fn same(a: &[u8], b: &[u8]) -> bool {
    let diff = a.iter().zip(b).fold(0u8, |d, (x, y)| d | (x ^ y));
    a.len() == b.len() && std::hint::black_box(diff) == 0
}

/// Read and check the request; the body, or the status to refuse with.
fn request(
    stream: &mut TcpStream,
    port: u16,
    token: &str,
    deadline: Instant,
) -> Result<String, &'static str> {
    const BAD: &str = "400 Bad Request";
    let mut data = Vec::new();
    let mut chunk = [0u8; 4096];
    let end = loop {
        if let Some(end) = data.windows(4).position(|w| w == b"\r\n\r\n") {
            break end;
        }
        if data.len() >= MAX_HEAD {
            return Err(BAD);
        }
        let n = read_by(stream, &mut chunk, deadline)?;
        data.extend_from_slice(chunk.get(..n).ok_or(BAD)?);
    };
    if end + 4 > MAX_HEAD {
        return Err(BAD);
    }
    let mut body = data.split_off(end + 4);
    data.truncate(end);
    let head = std::str::from_utf8(&data)
        .ok()
        .and_then(parse_head)
        .ok_or(BAD)?;

    if head.host != Some(format!("127.0.0.1:{port}").as_str()) {
        return Err("403 Forbidden");
    }
    if head.origin.is_some() {
        return Err("403 Forbidden");
    }
    let authorized = !token.is_empty()
        && head
            .authorization
            .and_then(|a| a.strip_prefix("Bearer "))
            .is_some_and(|given| same(given.as_bytes(), token.as_bytes()));
    if !authorized {
        return Err("401 Unauthorized");
    }
    if head.path != "/mcp" {
        return Err("404 Not Found");
    }
    if head.method != "POST" {
        return Err("405 Method Not Allowed");
    }
    let length = match (head.transfer_encoding, head.content_length) {
        (None, Some(length)) => length,
        _ => return Err("411 Length Required"),
    };
    if length.is_empty() || !length.bytes().all(|b| b.is_ascii_digit()) {
        return Err(BAD);
    }
    // All digits, so the only parse failure is a number too large.
    let length = length
        .parse::<usize>()
        .ok()
        .filter(|n| *n <= MAX_BODY)
        .ok_or("413 Content Too Large")?;
    let json = head
        .content_type
        .is_some_and(|t| t.to_ascii_lowercase().starts_with("application/json"));
    if !json {
        return Err("415 Unsupported Media Type");
    }
    if head
        .expect
        .is_some_and(|e| e.eq_ignore_ascii_case("100-continue"))
    {
        stream
            .write_all(b"HTTP/1.1 100 Continue\r\n\r\n")
            .map_err(|_| BAD)?;
    }
    while body.len() < length {
        let n = read_by(stream, &mut chunk, deadline)?;
        body.extend_from_slice(chunk.get(..n).ok_or(BAD)?);
    }
    body.truncate(length);
    String::from_utf8(body).map_err(|_| BAD)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rpc::{Backend, Offer, Server, ToolOutput, MODERN_VERSION};
    use crate::tools::Call;
    use serde_json::{json, Value};
    use std::cell::RefCell;
    use std::net::TcpListener;
    use std::thread;

    const TOKEN: &str = "s3cret";

    fn listen() -> (TcpListener, u16) {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        (l, port)
    }

    /// Send `parts` with a pause between them, serve one connection and
    /// return everything that came back.
    fn exchange_within(
        listener: &TcpListener,
        parts: Vec<Vec<u8>>,
        pause: Duration,
        read_time: Duration,
        answer: &dyn Fn(&str) -> Option<String>,
    ) -> String {
        let addr = listener.local_addr().unwrap();
        let client = thread::spawn(move || {
            let mut s = TcpStream::connect(addr).unwrap();
            let mut writer = s.try_clone().unwrap();
            let sender = thread::spawn(move || {
                for part in parts {
                    // The server may refuse and close before all is sent.
                    if writer.write_all(&part).is_err() {
                        break;
                    }
                    thread::sleep(pause);
                }
            });
            let mut got = Vec::new();
            let _ = s.read_to_end(&mut got);
            drop(s);
            sender.join().unwrap();
            String::from_utf8(got).unwrap()
        });
        let (stream, _) = listener.accept().unwrap();
        serve_within(stream, addr.port(), TOKEN, answer, read_time);
        client.join().unwrap()
    }

    /// One raw request; `{port}` is filled in. Reports the body seen.
    fn send(raw: &str) -> (String, Option<String>) {
        let (l, port) = listen();
        let seen = RefCell::new(None);
        let got = exchange_within(
            &l,
            vec![raw.replace("{port}", &port.to_string()).into_bytes()],
            Duration::ZERO,
            Duration::from_secs(5),
            &|body| {
                *seen.borrow_mut() = Some(body.to_string());
                Some("{\"ok\":1}".into())
            },
        );
        (got, seen.into_inner())
    }

    const GOOD: &str = "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\
        Authorization: Bearer s3cret\r\nContent-Type: application/json\r\n\
        Content-Length: 2\r\n\r\n{}";

    fn refused(raw: &str, status: &str) -> String {
        let (got, seen) = send(raw);
        assert!(
            got.starts_with(&format!("HTTP/1.1 {status} ")),
            "{raw:?} -> {got:?}"
        );
        assert!(seen.is_none(), "{raw:?} reached the answer");
        assert!(got.contains("\r\nConnection: close\r\n"));
        assert!(!got.to_ascii_lowercase().contains("access-control"));
        assert!(!got.to_ascii_lowercase().contains("www-authenticate"));
        got
    }

    fn with(from: &str, to: &str) -> String {
        assert!(GOOD.contains(from), "{from:?}");
        GOOD.replace(from, to)
    }

    #[test]
    fn good_request() {
        let (got, seen) = send(GOOD);
        assert_eq!(seen.as_deref(), Some("{}"));
        assert!(got.starts_with("HTTP/1.1 200 OK\r\n"), "{got}");
        for header in [
            "Content-Type: application/json",
            "Content-Length: 8",
            "Cache-Control: no-store",
            "X-Content-Type-Options: nosniff",
            "Connection: close",
        ] {
            assert!(got.contains(&format!("\r\n{header}\r\n")), "{header}");
        }
        assert!(got.ends_with("\r\n\r\n{\"ok\":1}"));
        assert!(!got.contains("Mcp-Session-Id"));
    }

    #[test]
    fn header_names_and_type_case() {
        let (got, seen) = send(
            "POST /mcp HTTP/1.1\r\nhOsT:127.0.0.1:{port}\r\nAUTHORIZATION:  Bearer s3cret \r\n\
             content-type: Application/JSON; charset=utf-8\r\ncontent-LENGTH: 2\r\n\r\n{}",
        );
        assert!(got.starts_with("HTTP/1.1 200"), "{got}");
        assert_eq!(seen.as_deref(), Some("{}"));
    }

    #[test]
    fn malformed_heads() {
        for raw in [
            with("HTTP/1.1", "HTTP/1.0"),
            with("POST /mcp", "POST  /mcp"),
            with("POST /mcp HTTP/1.1", "POST /mcp"),
            with("Content-Type:", "Content-Type :"),
            with("Content-Type:", "no colon\r\nContent-Type:"),
            with("Content-Type:", "X: a\r\n folded\r\nContent-Type:"),
            with("Content-Type:", "X: a\nb\r\nContent-Type:"),
            with("Content-Length: 2", "Content-Length: two"),
            with("Content-Type:", "Content-Length: 2\r\nContent-Type:"),
            with("Content-Type:", "host: 127.0.0.1:{port}\r\nContent-Type:"),
            with(
                "Content-Type:",
                "Authorization: Bearer s3cret\r\nContent-Type:",
            ),
            with("Content-Type:", "Origin: a\r\nOrigin: a\r\nContent-Type:"),
            with(
                "Content-Type:",
                &format!("X: {}\r\nContent-Type:", "a".repeat(MAX_HEAD)),
            ),
            "a".repeat(MAX_HEAD + 100),
        ] {
            refused(&raw, "400");
        }
    }

    #[test]
    fn host_and_origin() {
        for host in [
            "Host: localhost:{port}",
            "Host: 127.0.0.1",
            "Host: evil.example:{port}",
            "Host: 127.0.0.1:{port}0",
            "X-Host: 127.0.0.1:{port}",
        ] {
            refused(&with("Host: 127.0.0.1:{port}", host), "403");
        }
        for origin in ["null", "http://127.0.0.1:{port}", ""] {
            refused(
                &with(
                    "Content-Type:",
                    &format!("Origin: {origin}\r\nContent-Type:"),
                ),
                "403",
            );
        }
    }

    #[test]
    fn token() {
        for auth in [
            "Authorization: Bearer s3creT",
            "Authorization: Bearer s3cre",
            "Authorization: Bearer s3cret2",
            "Authorization: Bearer ",
            "Authorization: s3cret",
            "Authorization: Basic s3cret",
            "X-Authorization: Bearer s3cret",
        ] {
            refused(&with("Authorization: Bearer s3cret", auth), "401");
        }
        assert!(same(b"ab", b"ab"));
        assert!(!same(b"ab", b"abc"));
        assert!(!same(b"", b"a"));
    }

    #[test]
    fn path_method_and_body_rules() {
        for path in ["/", "/mcp/", "/mcp?a=1", "http://127.0.0.1/mcp"] {
            refused(&with("/mcp", path), "404");
        }
        for method in ["GET", "DELETE", "OPTIONS", "PUT", "post"] {
            let got = refused(&with("POST", method), "405");
            assert!(got.contains("\r\nAllow: POST\r\n"), "{got}");
        }
        refused(&with("Content-Length: 2\r\n", ""), "411");
        refused(
            &with(
                "Content-Type:",
                "Transfer-Encoding: chunked\r\nContent-Type:",
            ),
            "411",
        );
        let over = format!("Content-Length: {}", MAX_BODY + 1);
        refused(&with("Content-Length: 2", &over), "413");
        refused(
            &with(
                "Content-Length: 2",
                "Content-Length: 99999999999999999999999",
            ),
            "413",
        );
        refused(&with("application/json", "text/plain"), "415");
        refused(&with("Content-Type: application/json\r\n", ""), "415");
    }

    #[test]
    fn order_of_checks() {
        // A right token does not excuse a bad Host, and a wrong one hides the rest.
        refused(&with("127.0.0.1:{port}", "evil.example"), "403");
        let raw = with("Bearer s3cret", "Bearer no").replace("/mcp", "/other");
        refused(&raw, "401");
        refused(&with("POST /mcp", "GET /other"), "404");
        let raw = with("POST", "GET").replace("Content-Length: 2\r\n", "");
        refused(&raw, "405");
    }

    #[test]
    fn large_refused_request_still_gets_its_status() {
        let body = "a".repeat(512 * 1024);
        let raw = with("Bearer s3cret", "Bearer no")
            .replace(
                "Content-Length: 2",
                &format!("Content-Length: {}", body.len()),
            )
            .replace("{}", &body);
        refused(&raw, "401");
    }

    #[test]
    fn body_in_pieces() {
        let (l, port) = listen();
        let head = GOOD.replace("{port}", &port.to_string());
        let head = head.replace("Content-Length: 2\r\n\r\n{}", "Content-Length: 9\r\n\r\n");
        let (a, b) = head.split_at(10);
        let parts = [a, b, "{\"a\"", ":", "123}", "extra"]
            .iter()
            .map(|p| p.as_bytes().to_vec())
            .collect();
        let got = exchange_within(
            &l,
            parts,
            Duration::from_millis(5),
            Duration::from_secs(5),
            &|body| Some(body.to_string()),
        );
        assert!(got.ends_with("\r\n\r\n{\"a\":123}"), "{got}");
    }

    #[test]
    fn trickling_client_hits_the_deadline() {
        // Each read is quick; only the total is too slow. In the head and in the body.
        for send_head in [false, true] {
            let (l, port) = listen();
            let mut parts = Vec::new();
            if send_head {
                let head = GOOD
                    .replace("{port}", &port.to_string())
                    .replace("Content-Length: 2\r\n\r\n{}", "Content-Length: 99\r\n\r\n");
                parts.push(head.into_bytes());
            }
            parts.extend(std::iter::repeat_n(b"P".to_vec(), 30));
            let start = Instant::now();
            let got = exchange_within(
                &l,
                parts,
                Duration::from_millis(20),
                Duration::from_millis(150),
                &|_| panic!("must not be answered"),
            );
            assert!(got.starts_with("HTTP/1.1 408"), "{got}");
            assert!(start.elapsed() < Duration::from_secs(1));
        }
    }

    #[test]
    fn expect_continue() {
        let (got, seen) = send(&with(
            "Content-Type:",
            "Expect: 100-Continue\r\nContent-Type:",
        ));
        assert!(
            got.starts_with("HTTP/1.1 100 Continue\r\n\r\nHTTP/1.1 200 OK\r\n"),
            "{got}"
        );
        assert_eq!(seen.as_deref(), Some("{}"));
        // A refused request is not told to go on.
        let raw = with("Content-Type:", "Expect: 100-continue\r\nContent-Type:")
            .replace("Bearer s3cret", "Bearer no");
        assert!(!refused(&raw, "401").contains("100 Continue"));
    }

    #[derive(Default)]
    struct Fake {
        calls: RefCell<Vec<Call>>,
    }
    impl Backend for &Fake {
        fn call(&self, call: Call) -> ToolOutput {
            self.calls.borrow_mut().push(call);
            ToolOutput::text("done")
        }
    }

    #[test]
    fn mcp_over_a_real_socket() {
        let fake = Fake::default();
        let server = Server::offering(
            &fake,
            Offer {
                tools: &["list_tabs", "snapshot"],
                ..Offer::ALL
            },
        );
        let (l, port) = listen();
        let post = |msg: Value| -> (String, Value) {
            let body = msg.to_string();
            let raw = GOOD
                .replace("{port}", &port.to_string())
                .replace(
                    "Content-Length: 2",
                    &format!("Content-Length: {}", body.len()),
                )
                .replace("{}", &body);
            let got = exchange_within(
                &l,
                vec![raw.into_bytes()],
                Duration::ZERO,
                Duration::from_secs(5),
                &|b| server.handle_line(b),
            );
            let (head, body) = got.split_once("\r\n\r\n").unwrap();
            let body = serde_json::from_str(body).unwrap_or(Value::Null);
            (head.to_string(), body)
        };
        let meta = json!({ "io.modelcontextprotocol/protocolVersion": MODERN_VERSION });
        let request = |method: &str, mut params: Value| {
            params["_meta"] = meta.clone();
            json!({"jsonrpc":"2.0","id":1,"method":method,"params":params})
        };

        let (_, r) = post(request("server/discover", json!({})));
        assert_eq!(r["result"]["supportedVersions"][0], MODERN_VERSION);
        let (_, r) = post(request("tools/list", json!({})));
        assert_eq!(r["result"]["tools"].as_array().unwrap().len(), 2);
        assert!(!r.to_string().contains("\"evaluate\""));
        let (_, r) = post(request("tools/call", json!({"name":"list_tabs"})));
        assert_eq!(r["result"]["content"][0]["text"], "done");
        let (_, r) = post(request(
            "tools/call",
            json!({"name":"evaluate","arguments":{"tab":1,"js":"1"}}),
        ));
        assert_eq!(r["error"]["message"], "Unknown tool: evaluate");
        assert_eq!(fake.calls.borrow().as_slice(), &[Call::ListTabs]);

        let (head, r) = post(json!({"jsonrpc":"2.0","method":"notifications/initialized"}));
        assert!(head.starts_with("HTTP/1.1 202 Accepted"), "{head}");
        assert!(head.contains("\r\nContent-Length: 0\r\n"));
        assert_eq!(r, Value::Null);
    }

    #[test]
    fn tokens() {
        let a = new_token().unwrap();
        assert_eq!(a.len(), 64);
        assert!(a.bytes().all(|b| b.is_ascii_hexdigit()));
        assert_ne!(a, new_token().unwrap());
    }
}
