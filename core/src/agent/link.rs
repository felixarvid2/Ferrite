//! The WebSocket to goose, on a thread of its own. The thread sleeps in
//! poll(2) until goose says something or a command arrives.

use std::io::{ErrorKind, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::net::UnixStream;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use serde_json::Value;
use tungstenite::client::{client_with_config, IntoClientRequest};
use tungstenite::http::HeaderValue;
use tungstenite::protocol::WebSocketConfig;
use tungstenite::{Error as WsError, HandshakeError, Message, WebSocket};

use super::acp::{Browser, Command, Event, Step, Talk};
use crate::i18n::{tf, tr};

const CONNECT_LIMIT: Duration = Duration::from_secs(10);
/// How long a read waits for the rest of a frame before poll takes over.
const READ_SLICE: Duration = Duration::from_millis(10);
const MAX_MESSAGE: usize = 16 << 20;

/// A connection to goose. Dropping it closes the connection.
#[derive(Debug)]
pub struct Link {
    commands: Option<Sender<Command>>,
    wake: Option<UnixStream>,
    dropped: Arc<AtomicBool>,
}

type Out = Arc<dyn Fn(Event) + Send + Sync>;

impl Link {
    /// Returns at once. `on_event` runs on the connection's thread (or right
    /// here if no thread can be started); Event::Lost is its last call.
    pub fn connect(
        url: String,
        secret: String,
        browser: Option<Browser>,
        on_event: impl Fn(Event) + Send + 'static,
    ) -> Link {
        let on_event = Mutex::new(on_event);
        let out: Out = Arc::new(move |e| {
            (on_event.lock().unwrap_or_else(PoisonError::into_inner))(e);
        });
        let dropped = Arc::new(AtomicBool::new(false));
        let (commands, received) = mpsc::channel();
        let started = UnixStream::pair().and_then(|(wake, woken)| {
            wake.set_nonblocking(true)?;
            woken.set_nonblocking(true)?;
            let (out, dropped) = (out.clone(), dropped.clone());
            std::thread::Builder::new()
                .name("agent".into())
                .spawn(move || {
                    let emit = |e: Event| {
                        if !dropped.load(Ordering::SeqCst) {
                            out(e);
                        }
                    };
                    if let Err(reason) = run(&url, &secret, browser, &received, woken, &emit) {
                        emit(Event::Lost(reason));
                    }
                })?;
            Ok(wake)
        });
        let wake = match started {
            Ok(wake) => Some(wake),
            Err(e) => {
                out(Event::Lost(tf(
                    "Could not start the connection to the agent: {e}",
                    &[("e", &e)],
                )));
                None
            }
        };
        Link {
            commands: Some(commands),
            wake,
            dropped,
        }
    }

    pub fn send(&self, command: Command) {
        if let Some(commands) = &self.commands {
            // After Lost nobody listens, which is fine.
            let _ = commands.send(command);
            self.wake();
        }
    }

    fn wake(&self) {
        if let Some(mut wake) = self.wake.as_ref() {
            // A full buffer means the thread has a wake-up waiting already.
            let _ = wake.write(&[0]);
        }
    }
}

impl Drop for Link {
    fn drop(&mut self) {
        self.dropped.store(true, Ordering::SeqCst);
        self.commands = None;
        self.wake();
    }
}

/// Ok: the Link was dropped. Err: why the connection ended.
fn run(
    url: &str,
    secret: &str,
    browser: Option<Browser>,
    commands: &Receiver<Command>,
    mut woken: UnixStream,
    emit: &dyn Fn(Event),
) -> Result<(), String> {
    let mut socket = open(url, secret)?;
    let fds = [socket.get_ref().as_raw_fd(), woken.as_raw_fd()];
    let (mut talk, init) = Talk::start(browser);
    send(&mut socket, &init)?;
    loop {
        // Read all there is: tungstenite may hold several frames.
        loop {
            // Between frames, so that a long stream cannot hold Cancel back.
            loop {
                match commands.try_recv() {
                    Ok(command) => apply(&mut socket, talk.command(command), emit)?,
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        let _ = socket.close(None);
                        let _ = socket.flush();
                        return Ok(());
                    }
                }
            }
            match socket.read() {
                Ok(Message::Text(text)) => {
                    if let Ok(message) = serde_json::from_str::<Value>(text.as_str()) {
                        let step = talk.receive(&message)?;
                        apply(&mut socket, step, emit)?;
                    }
                }
                Ok(Message::Ping(_)) => socket.flush().map_err(lost)?,
                Ok(Message::Close(_)) => {
                    let _ = socket.flush();
                    return Err(tr("goose closed the connection").into());
                }
                Ok(_) => {}
                Err(WsError::Io(e))
                    if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) =>
                {
                    break
                }
                Err(e) => return Err(lost(e)),
            }
        }
        wait(fds).map_err(|e| tf("The connection to goose was lost: {e}", &[("e", &e)]))?;
        let mut bytes = [0; 64];
        while matches!(woken.read(&mut bytes), Ok(n) if n > 0) {}
    }
}

fn lost(e: WsError) -> String {
    tf("The connection to goose was lost: {e}", &[("e", &e)])
}

fn send(socket: &mut WebSocket<TcpStream>, message: &Value) -> Result<(), String> {
    socket
        .send(Message::text(message.to_string()))
        .map_err(lost)
}

fn apply(
    socket: &mut WebSocket<TcpStream>,
    step: Step,
    emit: &dyn Fn(Event),
) -> Result<(), String> {
    for message in &step.send {
        send(socket, message)?;
    }
    step.events.into_iter().for_each(emit);
    Ok(())
}

/// Sleep until one of the two has something to read, or has hung up.
fn wait(fds: [RawFd; 2]) -> std::io::Result<()> {
    let mut polled = fds.map(|fd| libc::pollfd {
        fd,
        events: libc::POLLIN,
        revents: 0,
    });
    loop {
        // SAFETY: `polled` is a live array of the length given.
        let n = unsafe { libc::poll(polled.as_mut_ptr(), polled.len() as libc::nfds_t, -1) };
        if n >= 0 {
            return Ok(());
        }
        let error = std::io::Error::last_os_error();
        if error.kind() != ErrorKind::Interrupted {
            return Err(error);
        }
    }
}

/// TCP connect and WebSocket handshake.
fn open(url: &str, secret: &str) -> Result<WebSocket<TcpStream>, String> {
    let unreachable = || {
        tf(
            "The agent does not answer at {url}. Is ai-goose.service running?",
            &[("url", &url)],
        )
    };
    let mut request = url.into_client_request().map_err(|_| unreachable())?;
    let secret = HeaderValue::from_str(secret)
        .map_err(|_| tr("The agent's secret is not a valid header value."))?;
    request.headers_mut().insert("X-Secret-Key", secret);
    let host = request.uri().host().ok_or_else(unreachable)?;
    let host = host.trim_start_matches('[').trim_end_matches(']');
    let port = request.uri().port_u16().unwrap_or(80);
    let addresses = (host, port).to_socket_addrs().map_err(|_| unreachable())?;
    let deadline = Instant::now() + CONNECT_LIMIT;
    let stream = addresses
        .filter_map(|a| {
            let left = deadline.checked_duration_since(Instant::now())?;
            TcpStream::connect_timeout(&a, left.max(Duration::from_millis(1))).ok()
        })
        .next()
        .ok_or_else(unreachable)?;
    let io = |e: std::io::Error| format!("{url}: {e}");
    stream.set_read_timeout(Some(CONNECT_LIMIT)).map_err(io)?;
    stream.set_write_timeout(Some(CONNECT_LIMIT)).map_err(io)?;
    let config = WebSocketConfig::default()
        .max_message_size(Some(MAX_MESSAGE))
        .max_frame_size(Some(MAX_MESSAGE));
    let (socket, _) = client_with_config(request, stream, Some(config)).map_err(|e| match e {
        HandshakeError::Failure(WsError::Http(r)) if r.status().as_u16() == 401 => {
            tr("goose refused the secret (401). Run system/install-agent.sh again as root.")
                .to_string()
        }
        _ => unreachable(),
    })?;
    socket
        .get_ref()
        .set_read_timeout(Some(READ_SLICE))
        .map_err(io)?;
    Ok(socket)
}

#[cfg(test)]
mod tests {
    use std::net::TcpListener;
    use std::thread::JoinHandle;

    use serde_json::json;
    use tungstenite::handshake::server::{ErrorResponse, Request, Response};

    use super::*;

    const SECRET: &str = "s3cret";
    const WAIT: Duration = Duration::from_secs(10);

    type Server = WebSocket<TcpStream>;

    /// A goose that serves one connection with `script`.
    fn fake_goose(script: impl FnOnce(Server) + Send + 'static) -> (String, JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("ws://{}/acp", listener.local_addr().unwrap());
        let thread = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            stream.set_read_timeout(Some(WAIT)).unwrap();
            #[allow(clippy::result_large_err)]
            let check = |request: &Request, response: Response| {
                assert_eq!(request.uri().path(), "/acp");
                if request.headers().get("X-Secret-Key").unwrap() == SECRET {
                    Ok(response)
                } else {
                    let mut refused = ErrorResponse::new(None);
                    *refused.status_mut() = tungstenite::http::StatusCode::UNAUTHORIZED;
                    Err(refused)
                }
            };
            if let Ok(socket) = tungstenite::accept_hdr(stream, check) {
                script(socket);
            }
        });
        (url, thread)
    }

    fn read(socket: &mut Server) -> Value {
        loop {
            if let Message::Text(t) = socket.read().unwrap() {
                return serde_json::from_str(t.as_str()).unwrap();
            }
        }
    }

    fn write(socket: &mut Server, value: Value) {
        socket.write(Message::text(value.to_string())).unwrap();
    }

    fn open_session(socket: &mut Server) {
        assert_eq!(read(socket)["method"], "initialize");
        write(socket, json!({"id": 1, "result": {}}));
        socket.flush().unwrap();
        assert_eq!(read(socket)["method"], "session/new");
        write(socket, json!({"id": 2, "result": {"sessionId": "s"}}));
        socket.flush().unwrap();
    }

    fn link(url: String, secret: &str) -> (Link, Receiver<Event>) {
        let (tx, rx) = mpsc::channel();
        let link = Link::connect(url, secret.into(), None, move |e| {
            let _ = tx.send(e);
        });
        (link, rx)
    }

    fn next(events: &Receiver<Event>) -> Event {
        events.recv_timeout(WAIT).unwrap()
    }

    #[test]
    fn a_conversation() {
        let (url, server) = fake_goose(|mut socket| {
            open_session(&mut socket);
            assert_eq!(read(&mut socket)["method"], "session/prompt");
            // Several frames in one go.
            for i in 0..50 {
                write(
                    &mut socket,
                    json!({"method": "session/update", "params": {"sessionId": "s",
                    "update": {"sessionUpdate": "agent_message_chunk",
                               "content": {"type": "text", "text": format!("{i} ")}}}}),
                );
            }
            write(
                &mut socket,
                json!({"id": 90, "method": "session/request_permission",
                "params": {"sessionId": "s", "toolCall": {"title": "restart"},
                           "options": [{"optionId": "no", "kind": "reject_once"}]}}),
            );
            socket.write(Message::Ping(Vec::new().into())).unwrap();
            socket.flush().unwrap();
            assert_eq!(read(&mut socket)["result"]["outcome"]["optionId"], "no");
            assert_eq!(read(&mut socket)["method"], "session/cancel");
            write(
                &mut socket,
                json!({"id": 3, "result": {"stopReason": "cancelled"}}),
            );
            socket.close(None).unwrap();
            while socket.read().is_ok() {}
        });
        let (link, events) = link(url, SECRET);
        assert!(matches!(next(&events), Event::Open));
        link.send(Command::Prompt {
            text: "hi".into(),
            browser: None,
        });
        for i in 0..50 {
            assert!(matches!(next(&events), Event::Text(t) if t == format!("{i} ")));
        }
        let Event::Permission(permission) = next(&events) else {
            panic!("no permission");
        };
        link.send(Command::Answer {
            permission,
            allow: false,
        });
        link.send(Command::Cancel);
        assert!(matches!(next(&events), Event::Ended { stopped: true }));
        assert!(matches!(next(&events), Event::Lost(r) if r.contains("closed")));
        // Lost is the last event: the callback is gone with the thread.
        assert!(events.recv_timeout(WAIT).is_err());
        server.join().unwrap();
    }

    #[test]
    fn a_wrong_secret() {
        let (url, server) = fake_goose(|_| {});
        let (_link, events) = link(url, "wrong");
        assert!(matches!(next(&events), Event::Lost(r) if r.contains("401")));
        server.join().unwrap();
    }

    #[test]
    fn nobody_there_and_a_bad_secret() {
        // A port that was free a moment ago.
        let port = TcpListener::bind("127.0.0.1:0")
            .and_then(|l| l.local_addr())
            .unwrap()
            .port();
        let url = format!("ws://127.0.0.1:{port}/acp");
        let (_link, events) = link(url.clone(), SECRET);
        assert!(matches!(next(&events), Event::Lost(r) if r.contains("ai-goose.service")));
        let (_link, events) = link(url, "two\nlines");
        assert!(matches!(next(&events), Event::Lost(r) if !r.contains("two")));
    }

    #[test]
    fn dropping_closes_the_socket() {
        let (closed, seen) = mpsc::channel();
        let (url, server) = fake_goose(move |mut socket| {
            open_session(&mut socket);
            // Until the client closes; a read timeout would not be that.
            let end = loop {
                match socket.read() {
                    Ok(Message::Close(_)) | Err(WsError::ConnectionClosed) => break true,
                    Ok(_) => {}
                    Err(_) => break false,
                }
            };
            closed.send(end).unwrap();
        });
        let (link, events) = link(url, SECRET);
        assert!(matches!(next(&events), Event::Open));
        drop(link);
        assert!(seen.recv_timeout(WAIT).unwrap());
        assert!(events.recv_timeout(WAIT).is_err());
        server.join().unwrap();
    }
}
