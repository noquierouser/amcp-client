//! A simulated AMCP server, for testing without a real CasparCG.
//!
//! It imitates what a CasparCG 2.5.1 does at protocol level: it answers `PING`,
//! echoes the `REQ` identifier in the response and answers the most common
//! commands. It plays nothing. Its default responses can be changed with
//! [`MockServer::on`], and it can also be told to drop the connection, to stop
//! answering or to send arbitrary text.

use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::tcp::OwnedWriteHalf;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::broadcast;
use tokio::task::JoinHandle;

/// What the simulated server answers to a command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reply {
    /// Response text without the `RES` prefix, with its line endings.
    /// `None` means do not answer.
    text: Option<String>,
    delay: Duration,
}

impl Reply {
    /// One-line response, such as `202 PLAY OK`.
    pub fn status(status: &str) -> Reply {
        Reply {
            text: Some(format!("{status}\r\n")),
            delay: Duration::ZERO,
        }
    }

    /// Response with one data line, like the `201` ones.
    pub fn data(status: &str, data: &str) -> Reply {
        Reply {
            text: Some(format!("{status}\r\n{data}\r\n")),
            delay: Duration::ZERO,
        }
    }

    /// Response with several data lines, like the `200` ones.
    pub fn list<S: AsRef<str>>(status: &str, lines: &[S]) -> Reply {
        let mut text = format!("{status}\r\n");
        for line in lines {
            text.push_str(line.as_ref());
            text.push_str("\r\n");
        }
        text.push_str("\r\n");
        Reply {
            text: Some(text),
            delay: Duration::ZERO,
        }
    }

    /// Never answer.
    pub fn none() -> Reply {
        Reply {
            text: None,
            delay: Duration::ZERO,
        }
    }

    /// Answer after a delay. Responses to other commands may go out
    /// first, as in CasparCG.
    pub fn after(mut self, delay: Duration) -> Reply {
        self.delay = delay;
        self
    }
}

#[derive(Clone)]
enum Control {
    Kick,
    Push(Vec<u8>),
}

struct State {
    rules: Vec<(String, Reply)>,
    received: Vec<String>,
    answer_ping: bool,
    chunk_size: usize,
    version: String,
    connections: usize,
    total_connections: usize,
}

struct Shared {
    state: Mutex<State>,
    control: broadcast::Sender<Control>,
}

/// Simulated AMCP server. It stops when dropped.
pub struct MockServer {
    addr: SocketAddr,
    shared: Arc<Shared>,
    accept: JoinHandle<()>,
}

impl MockServer {
    /// Starts on a free port of `127.0.0.1`.
    pub async fn start() -> MockServer {
        Self::start_on(0).await.expect("could not open a local port")
    }

    /// Starts on a given port. Useful for bringing the server back up on the
    /// same port after [`MockServer::stop`].
    pub async fn start_on(port: u16) -> std::io::Result<MockServer> {
        let listener = TcpListener::bind(("127.0.0.1", port)).await?;
        let addr = listener.local_addr()?;
        let (control, _) = broadcast::channel(64);
        let shared = Arc::new(Shared {
            state: Mutex::new(State {
                rules: Vec::new(),
                received: Vec::new(),
                answer_ping: true,
                chunk_size: 0,
                version: "2.5.1 N/A Stable".to_owned(),
                connections: 0,
                total_connections: 0,
            }),
            control,
        });
        let accept = tokio::spawn(accept_loop(listener, shared.clone()));
        Ok(MockServer { addr, shared, accept })
    }

    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    pub fn port(&self) -> u16 {
        self.addr.port()
    }

    /// Sets the response for commands starting with `prefix`,
    /// case-insensitively. The most recent rule wins.
    pub fn on(&self, prefix: &str, reply: Reply) {
        self.shared
            .state
            .lock()
            .unwrap()
            .rules
            .push((prefix.to_ascii_uppercase(), reply));
    }

    /// The commands received so far, without the `REQ` prefix and without the `PING`s.
    pub fn received(&self) -> Vec<String> {
        self.shared.state.lock().unwrap().received.clone()
    }

    pub fn clear_received(&self) {
        self.shared.state.lock().unwrap().received.clear();
    }

    /// With `false`, it stops answering `PING`, like a hung server.
    pub fn set_answer_ping(&self, answer: bool) {
        self.shared.state.lock().unwrap().answer_ping = answer;
    }

    /// Splits each response into chunks of `size` bytes, to test the reading of
    /// fragmented responses. With 0 they are sent whole.
    pub fn set_chunk_size(&self, size: usize) {
        self.shared.state.lock().unwrap().chunk_size = size;
    }

    /// Changes the text answered to `VERSION`.
    pub fn set_version(&self, version: &str) {
        self.shared.state.lock().unwrap().version = version.to_owned();
    }

    /// Connections open right now.
    pub fn connection_count(&self) -> usize {
        self.shared.state.lock().unwrap().connections
    }

    /// Connections accepted since it started.
    pub fn total_connections(&self) -> usize {
        self.shared.state.lock().unwrap().total_connections
    }

    /// Drops all open connections. The server keeps accepting new ones.
    pub fn disconnect_clients(&self) {
        let _ = self.shared.control.send(Control::Kick);
    }

    /// Sends bytes as they are to every connected client.
    pub fn push(&self, bytes: impl Into<Vec<u8>>) {
        let _ = self.shared.control.send(Control::Push(bytes.into()));
    }

    /// Stops the server and drops the connections. Returns the port it was using.
    pub async fn stop(mut self) -> u16 {
        let port = self.addr.port();
        self.accept.abort();
        let _ = self.shared.control.send(Control::Kick);
        let _ = (&mut self.accept).await;
        port
    }
}

impl Drop for MockServer {
    fn drop(&mut self) {
        self.accept.abort();
        let _ = self.shared.control.send(Control::Kick);
    }
}

async fn accept_loop(listener: TcpListener, shared: Arc<Shared>) {
    loop {
        let Ok((stream, _)) = listener.accept().await else {
            return;
        };
        {
            let mut state = shared.state.lock().unwrap();
            state.connections += 1;
            state.total_connections += 1;
        }
        let shared = shared.clone();
        let control = shared.control.subscribe();
        tokio::spawn(async move {
            connection(stream, &shared, control).await;
            shared.state.lock().unwrap().connections -= 1;
        });
    }
}

async fn connection(stream: TcpStream, shared: &Arc<Shared>, mut control: broadcast::Receiver<Control>) {
    let _ = stream.set_nodelay(true);
    let (mut reader, writer) = stream.into_split();
    let writer = Arc::new(tokio::sync::Mutex::new(writer));
    let mut pending: Vec<u8> = Vec::new();
    let mut buffer = [0u8; 4096];

    loop {
        tokio::select! {
            read = reader.read(&mut buffer) => {
                let count = match read {
                    Ok(0) | Err(_) => return,
                    Ok(count) => count,
                };
                pending.extend_from_slice(&buffer[..count]);
                while let Some(pos) = pending.windows(2).position(|pair| pair == b"\r\n") {
                    let line = String::from_utf8_lossy(&pending[..pos]).into_owned();
                    pending.drain(..pos + 2);
                    handle_line(&line, shared, &writer).await;
                }
            }
            message = control.recv() => match message {
                Ok(Control::Kick) | Err(broadcast::error::RecvError::Closed) => return,
                Ok(Control::Push(bytes)) => {
                    let _ = writer.lock().await.write_all(&bytes).await;
                }
                Err(broadcast::error::RecvError::Lagged(_)) => {}
            },
        }
    }
}

async fn handle_line(line: &str, shared: &Arc<Shared>, writer: &Arc<tokio::sync::Mutex<OwnedWriteHalf>>) {
    let line = line.trim();
    if line.is_empty() {
        return;
    }

    let mut words = line.split_whitespace();
    let first = words.next().unwrap_or_default();
    if first.eq_ignore_ascii_case("PING") {
        if shared.state.lock().unwrap().answer_ping {
            let rest: Vec<&str> = words.collect();
            let text = if rest.is_empty() {
                "PONG\r\n".to_owned()
            } else {
                format!("PONG {}\r\n", rest.join(" "))
            };
            let _ = writer.lock().await.write_all(text.as_bytes()).await;
        }
        return;
    }

    let (req_id, command) = if first.eq_ignore_ascii_case("REQ") {
        let id = words.next().map(str::to_owned);
        let rest = line
            .splitn(3, char::is_whitespace)
            .nth(2)
            .unwrap_or_default()
            .trim()
            .to_owned();
        (id, rest)
    } else {
        (None, line.to_owned())
    };

    let (reply, chunk_size) = {
        let mut state = shared.state.lock().unwrap();
        state.received.push(command.clone());
        let upper = command.to_ascii_uppercase();
        let reply = state
            .rules
            .iter()
            .rev()
            .find(|(prefix, _)| upper.starts_with(prefix.as_str()))
            .map(|(_, reply)| reply.clone())
            .unwrap_or_else(|| default_reply(&command, line, &state.version));
        (reply, state.chunk_size)
    };

    let Some(text) = reply.text else {
        return;
    };
    let text = match &req_id {
        Some(id) => format!("RES {id} {text}"),
        None => text,
    };
    if reply.delay.is_zero() {
        write_chunked(writer, text.as_bytes(), chunk_size).await;
    } else {
        let writer = writer.clone();
        tokio::spawn(async move {
            tokio::time::sleep(reply.delay).await;
            write_chunked(&writer, text.as_bytes(), chunk_size).await;
        });
    }
}

async fn write_chunked(writer: &Arc<tokio::sync::Mutex<OwnedWriteHalf>>, bytes: &[u8], chunk_size: usize) {
    let mut writer = writer.lock().await;
    if chunk_size == 0 {
        let _ = writer.write_all(bytes).await;
        return;
    }
    for chunk in bytes.chunks(chunk_size) {
        if writer.write_all(chunk).await.is_err() {
            return;
        }
        let _ = writer.flush().await;
        // Gives each chunk time to go out in its own packet.
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
}

/// Default responses, in the shape they have on a CasparCG 2.5.1.
fn default_reply(command: &str, original_line: &str, version: &str) -> Reply {
    let upper = command.to_ascii_uppercase();
    let mut words = upper.split_whitespace();
    let verb = words.next().unwrap_or_default();
    let second = words.next();
    match verb {
        "VERSION" => Reply::data("201 VERSION OK", version),
        "INFO" => match second {
            None => Reply::list("200 INFO OK", &["1 720p2500 PLAYING", "2 720p2500 PLAYING"]),
            Some(_) => Reply::data(
                "201 INFO OK",
                "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<channel>\n   <format>720p2500</format>\n   <framerate>25</framerate>\n   <framerate>1</framerate>\n</channel>\n",
            ),
        },
        "CLS" => Reply::list::<&str>("200 CLS OK", &[]),
        "CINF" => Reply::status("501 CINF FAILED"),
        "OSC" => match second {
            Some(sub @ ("SUBSCRIBE" | "UNSUBSCRIBE")) => Reply::status(&format!("202 OSC {sub} OK")),
            _ => Reply::data("400 ERROR", original_line),
        },
        "PLAY" | "LOADBG" | "LOAD" | "PAUSE" | "RESUME" | "STOP" | "CLEAR" | "CALL" => {
            Reply::status(&format!("202 {verb} OK"))
        }
        _ => Reply::data("400 ERROR", original_line),
    }
}
