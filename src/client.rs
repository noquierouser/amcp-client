//! The client: the connection to CasparCG and the sending of commands.
//!
//! A single task owns the socket. [`Client`] values are light handles that send
//! it requests over a channel, so they can be cloned and used from several
//! tasks at once without locks.

use std::collections::HashMap;
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::net::tcp::OwnedWriteHalf;
use tokio::sync::{broadcast, mpsc, oneshot, watch};
use tokio::time::{Instant, Interval, MissedTickBehavior};

use crate::command::{Command, GetVersion};
use crate::error::{CommandError, Error};
use crate::protocol::{Decoder, Incoming, RawResponse};
use crate::types::{Version, VersionInfo};

/// Client configuration. The defaults are those of `casparcg-connection`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Options {
    /// Name or address of the machine running CasparCG. Defaults to `127.0.0.1`.
    pub host: String,
    /// AMCP port. Defaults to 5250.
    pub port: u16,
    /// Connect when the client is created. If `false`, call [`Client::connect`].
    pub auto_connect: bool,
    /// Maximum time to wait for a response. Defaults to 5 seconds.
    pub request_timeout: Duration,
    /// How often `PING` is sent to watch the connection. Defaults to 30 seconds.
    /// With `None` there is no watchdog: useful for servers that do not answer `PING`.
    pub ping_interval: Option<Duration>,
    /// Wait before retrying the connection. Defaults to 5 seconds.
    pub reconnect_delay: Duration,
    /// Maximum time to establish the connection. Defaults to 5 seconds.
    pub connect_timeout: Duration,
    /// Forces the version family commands are built for. With `None` the one
    /// the server reports on connecting is used.
    pub version: Option<Version>,
    /// UDP port to subscribe to the OSC state on, every time the connection becomes
    /// ready. Defaults to `None`: nothing is requested.
    ///
    /// CasparCG drops an OSC subscription when the AMCP connection that asked for it
    /// closes. With a port here the client sends `OSC SUBSCRIBE <port>` as the last
    /// step of connecting, so the state keeps flowing after a reconnection without the
    /// caller doing anything. The connection is reported as ready only after CasparCG
    /// answered; if it refuses or does not answer, an [`Event::Warning`] is emitted and
    /// the connection is still usable.
    pub osc_subscribe: Option<u16>,
}

impl Default for Options {
    fn default() -> Self {
        Options {
            host: "127.0.0.1".to_owned(),
            port: 5250,
            auto_connect: true,
            request_timeout: Duration::from_secs(5),
            ping_interval: Some(Duration::from_secs(30)),
            reconnect_delay: Duration::from_secs(5),
            connect_timeout: Duration::from_secs(5),
            version: None,
            osc_subscribe: None,
        }
    }
}

impl Options {
    pub fn new(host: impl Into<String>, port: u16) -> Self {
        Options {
            host: host.into(),
            port,
            ..Options::default()
        }
    }
}

/// Connection state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConnectionState {
    /// Not connected and not trying to connect.
    Disconnected,
    /// Trying to connect, or waiting to retry.
    Connecting,
    /// Connected and ready to take commands.
    Connected(VersionInfo),
}

/// Why the connection was lost.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DisconnectReason {
    /// Requested with [`Client::disconnect`] or by switching servers.
    Requested,
    /// CasparCG closed the connection.
    ClosedByServer,
    /// CasparCG stopped answering `PING`.
    PingTimeout,
    /// Reading or writing failed.
    Io(String),
}

/// Notice of something that happened on the connection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// The connection became ready.
    Connected(VersionInfo),
    /// A ready connection was lost.
    Disconnected(DisconnectReason),
    /// A connection attempt failed. It will be retried.
    ConnectFailed(String),
    /// A response arrived that matches no pending request, for example
    /// the one for a command that had already timed out.
    Unmatched(RawResponse),
    /// A line arrived that is not a response.
    Unrecognized(String),
    /// Something did not go as expected, but the connection carries on.
    Warning(String),
}

/// The response to a command, with its data already parsed.
#[derive(Debug, Clone, PartialEq)]
pub struct Response<T> {
    /// The command's data.
    pub data: T,
    /// The response as it arrived.
    pub raw: RawResponse,
}

enum Msg {
    Request {
        line: String,
        sent: oneshot::Sender<Result<(), Error>>,
        reply: oneshot::Sender<Result<RawResponse, Error>>,
    },
    Ping {
        reply: oneshot::Sender<Result<Duration, Error>>,
    },
    Connect {
        target: Option<(String, u16)>,
    },
    Disconnect,
}

/// AMCP client.
///
/// It is created inside a Tokio runtime. Cloning is cheap and all clones
/// share the same connection. The connection closes when the last one is dropped.
#[derive(Clone)]
pub struct Client {
    tx: mpsc::UnboundedSender<Msg>,
    state: watch::Receiver<ConnectionState>,
    events: broadcast::Sender<Event>,
}

impl std::fmt::Debug for Client {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Client").field("state", &*self.state.borrow()).finish()
    }
}

/// A command already sent, waiting for its response.
#[must_use = "the response is lost unless it is awaited"]
pub struct Pending<C: Command> {
    command: C,
    line: String,
    reply: oneshot::Receiver<Result<RawResponse, Error>>,
}

impl<C: Command> Pending<C> {
    /// The text that was sent, without the `REQ` prefix.
    pub fn line(&self) -> &str {
        &self.line
    }

    /// Waits for the response from CasparCG.
    pub async fn response(self) -> Result<Response<C::Output>, Error> {
        let raw = self.reply.await.map_err(|_| Error::Disconnected)??;
        if raw.code >= 400 {
            return Err(Error::Command(CommandError {
                command: self.line,
                response: raw,
            }));
        }
        match self.command.parse_response(&raw) {
            Ok(data) => Ok(Response { data, raw }),
            Err(message) => Err(Error::Parse { message, response: raw }),
        }
    }
}

impl Client {
    /// Creates the client and, unless `auto_connect` is `false`, starts connecting.
    ///
    /// It does not wait for the connection to be ready: that is what [`Client::wait_connected`] is for.
    /// Must be called inside a Tokio runtime.
    pub fn new(options: Options) -> Client {
        let (tx, rx) = mpsc::unbounded_channel();
        let (state_tx, state_rx) = watch::channel(ConnectionState::Disconnected);
        let (events, _) = broadcast::channel(256);
        let actor = Actor {
            should_connect: options.auto_connect,
            options,
            rx,
            state: state_tx,
            events: events.clone(),
            next_id: 0,
        };
        tokio::spawn(actor.run());
        Client {
            tx,
            state: state_rx,
            events,
        }
    }

    /// Starts connecting, if it was not already.
    pub fn connect(&self) {
        let _ = self.tx.send(Msg::Connect { target: None });
    }

    /// Switches servers and connects. If there was a connection, it is closed.
    pub fn connect_to(&self, host: impl Into<String>, port: u16) {
        let _ = self.tx.send(Msg::Connect {
            target: Some((host.into(), port)),
        });
    }

    /// Closes the connection and stops retrying. Commands waiting for a
    /// response fail with [`Error::Disconnected`].
    pub fn disconnect(&self) {
        let _ = self.tx.send(Msg::Disconnect);
    }

    pub fn state(&self) -> ConnectionState {
        self.state.borrow().clone()
    }

    pub fn is_connected(&self) -> bool {
        matches!(*self.state.borrow(), ConnectionState::Connected(_))
    }

    /// The server version, if connected.
    pub fn server_version(&self) -> Option<VersionInfo> {
        match &*self.state.borrow() {
            ConnectionState::Connected(info) => Some(info.clone()),
            _ => None,
        }
    }

    /// A receiver that learns of every state change.
    pub fn watch_state(&self) -> watch::Receiver<ConnectionState> {
        self.state.clone()
    }

    /// A receiver of notices. It only gets what happens after it is requested.
    pub fn events(&self) -> broadcast::Receiver<Event> {
        self.events.subscribe()
    }

    /// Waits until the connection is ready, or fails with [`Error::Timeout`].
    pub async fn wait_connected(&self, timeout: Duration) -> Result<VersionInfo, Error> {
        let mut state = self.state.clone();
        let wait = async {
            loop {
                if let ConnectionState::Connected(info) = &*state.borrow_and_update() {
                    return Ok(info.clone());
                }
                if state.changed().await.is_err() {
                    return Err(Error::Closed);
                }
            }
        };
        tokio::time::timeout(timeout, wait).await.unwrap_or(Err(Error::Timeout))
    }

    /// Sends a command and returns as soon as it is written to the connection, without
    /// waiting for the response. Useful for sending several commands in a row and awaiting
    /// the responses afterwards.
    pub async fn send<C: Command>(&self, command: C) -> Result<Pending<C>, Error> {
        let version = match &*self.state.borrow() {
            ConnectionState::Connected(info) => info.version,
            _ => return Err(Error::NotConnected),
        };
        let line = command.to_amcp(version);
        if line.trim().is_empty() {
            return Err(Error::InvalidCommand("the command is empty".to_owned()));
        }
        if line.contains(['\r', '\n']) {
            return Err(Error::InvalidCommand("the command contains a line break".to_owned()));
        }
        let (sent_tx, sent_rx) = oneshot::channel();
        let (reply_tx, reply_rx) = oneshot::channel();
        self.tx
            .send(Msg::Request {
                line: line.clone(),
                sent: sent_tx,
                reply: reply_tx,
            })
            .map_err(|_| Error::Closed)?;
        sent_rx.await.map_err(|_| Error::Closed)??;
        Ok(Pending {
            command,
            line,
            reply: reply_rx,
        })
    }

    /// Sends a command and waits for its response.
    ///
    /// An error response from CasparCG (4xx or 5xx) is an [`Error::Command`].
    pub async fn execute<C: Command>(&self, command: C) -> Result<C::Output, Error> {
        Ok(self.send(command).await?.response().await?.data)
    }

    /// Sends `PING` and returns how long the response took.
    pub async fn ping(&self) -> Result<Duration, Error> {
        let (reply_tx, reply_rx) = oneshot::channel();
        self.tx.send(Msg::Ping { reply: reply_tx }).map_err(|_| Error::Closed)?;
        reply_rx.await.map_err(|_| Error::Disconnected)?
    }
}

/// How a session with the server ended.
enum SessionEnd {
    /// All clients were dropped: the task ends.
    Shutdown,
    /// Disconnecting or switching servers was requested: go back to the start without waiting.
    Restart,
    /// The connection was lost: wait before retrying.
    Lost,
}

enum Stage {
    AwaitingPong,
    AwaitingVersion { id: String },
    AwaitingOsc { id: String, version: Option<VersionInfo> },
    Ready,
}

struct PendingRequest {
    reply: oneshot::Sender<Result<RawResponse, Error>>,
    deadline: Instant,
}

struct PendingPing {
    reply: oneshot::Sender<Result<Duration, Error>>,
    sent_at: Instant,
    deadline: Instant,
}

struct Actor {
    options: Options,
    rx: mpsc::UnboundedReceiver<Msg>,
    state: watch::Sender<ConnectionState>,
    events: broadcast::Sender<Event>,
    should_connect: bool,
    next_id: u64,
}

impl Actor {
    fn emit(&self, event: Event) {
        let _ = self.events.send(event);
    }

    fn set_state(&self, state: ConnectionState) {
        self.state.send_if_modified(|current| {
            if *current == state {
                false
            } else {
                *current = state;
                true
            }
        });
    }

    fn new_id(&mut self) -> String {
        self.next_id += 1;
        format!("{:x}", self.next_id)
    }

    /// Handles a message while not connected. Returns `true` if what has to be
    /// done changed (connect, disconnect or switch servers).
    fn handle_offline(&mut self, msg: Msg) -> bool {
        match msg {
            Msg::Request { sent, .. } => {
                let _ = sent.send(Err(Error::NotConnected));
                false
            }
            Msg::Ping { reply } => {
                let _ = reply.send(Err(Error::NotConnected));
                false
            }
            Msg::Connect { target } => {
                let mut changed = !self.should_connect;
                self.should_connect = true;
                if let Some((host, port)) = target {
                    changed |= host != self.options.host || port != self.options.port;
                    self.options.host = host;
                    self.options.port = port;
                }
                changed
            }
            Msg::Disconnect => {
                let changed = self.should_connect;
                self.should_connect = false;
                changed
            }
        }
    }

    async fn run(mut self) {
        loop {
            if !self.should_connect {
                self.set_state(ConnectionState::Disconnected);
                match self.rx.recv().await {
                    None => return,
                    Some(msg) => {
                        self.handle_offline(msg);
                        continue;
                    }
                }
            }

            self.set_state(ConnectionState::Connecting);
            let address = (self.options.host.clone(), self.options.port);
            let connect = tokio::time::timeout(self.options.connect_timeout, TcpStream::connect(address));
            tokio::pin!(connect);
            let outcome = loop {
                tokio::select! {
                    result = &mut connect => break Some(result),
                    msg = self.rx.recv() => match msg {
                        None => return,
                        Some(msg) => if self.handle_offline(msg) { break None },
                    },
                }
            };

            let failure = match outcome {
                None => continue,
                Some(Ok(Ok(stream))) => match self.session(stream).await {
                    SessionEnd::Shutdown => return,
                    SessionEnd::Restart => continue,
                    SessionEnd::Lost => None,
                },
                Some(Ok(Err(error))) => Some(error.to_string()),
                Some(Err(_)) => Some("timed out while connecting".to_owned()),
            };
            if let Some(failure) = failure {
                self.emit(Event::ConnectFailed(failure));
            }

            // Wait before retrying, while still handling messages.
            let wait = tokio::time::sleep(self.options.reconnect_delay);
            tokio::pin!(wait);
            loop {
                tokio::select! {
                    _ = &mut wait => break,
                    msg = self.rx.recv() => match msg {
                        None => return,
                        Some(msg) => if self.handle_offline(msg) { break },
                    },
                }
            }
        }
    }

    async fn write(&self, writer: &mut OwnedWriteHalf, text: String) -> Result<(), String> {
        match tokio::time::timeout(self.options.request_timeout, writer.write_all(text.as_bytes())).await {
            Ok(Ok(())) => Ok(()),
            Ok(Err(error)) => Err(error.to_string()),
            Err(_) => Err("timed out writing to the connection".to_owned()),
        }
    }

    fn ready(&self, stage: &mut Stage, version: Option<VersionInfo>) {
        let mut info = version.unwrap_or(VersionInfo {
            version: Version::DEFAULT,
            full_version: String::new(),
            detected: false,
        });
        if let Some(forced) = self.options.version {
            info.version = forced;
        }
        *stage = Stage::Ready;
        self.set_state(ConnectionState::Connected(info.clone()));
        self.emit(Event::Connected(info));
    }

    async fn session(&mut self, stream: TcpStream) -> SessionEnd {
        let _ = stream.set_nodelay(true);
        let (mut reader, mut writer) = stream.into_split();
        let mut decoder = Decoder::new();
        let mut buffer = vec![0u8; 16 * 1024];
        let mut requests: HashMap<String, PendingRequest> = HashMap::new();
        let mut pings: HashMap<String, PendingPing> = HashMap::new();
        let request_timeout = self.options.request_timeout;

        let ping_interval = self.options.ping_interval.filter(|interval| !interval.is_zero());
        let mut ping_timer: Option<Interval> = ping_interval.map(|interval| {
            let mut timer = tokio::time::interval_at(Instant::now() + interval, interval);
            timer.set_missed_tick_behavior(MissedTickBehavior::Delay);
            timer
        });
        // When the oldest still-unanswered PING was sent.
        let mut unanswered_ping: Option<Instant> = None;

        // Handshake: with the watchdog on, the connection is considered good when the
        // first PONG arrives, and only then is the version requested.
        let mut handshake_deadline = Some(Instant::now() + request_timeout);
        let mut stage = Stage::AwaitingPong;
        let first = if ping_interval.is_some() {
            unanswered_ping = Some(Instant::now());
            "PING\r\n".to_owned()
        } else {
            let id = self.new_id();
            let text = format!("REQ {id} VERSION\r\n");
            stage = Stage::AwaitingVersion { id };
            text
        };

        let (end, reason) = 'session: {
            if let Err(error) = self.write(&mut writer, first).await {
                break 'session (SessionEnd::Lost, DisconnectReason::Io(error));
            }

            loop {
                let next_deadline = requests
                    .values()
                    .map(|r| r.deadline)
                    .chain(pings.values().map(|p| p.deadline))
                    .chain(handshake_deadline)
                    .min();

                tokio::select! {
                    msg = self.rx.recv() => match msg {
                        None => break 'session (SessionEnd::Shutdown, DisconnectReason::Requested),
                        Some(Msg::Request { line, sent, reply }) => {
                            if !matches!(stage, Stage::Ready) {
                                let _ = sent.send(Err(Error::NotConnected));
                                continue;
                            }
                            let id = self.new_id();
                            match self.write(&mut writer, format!("REQ {id} {line}\r\n")).await {
                                Ok(()) => {
                                    requests.insert(id, PendingRequest { reply, deadline: Instant::now() + request_timeout });
                                    let _ = sent.send(Ok(()));
                                }
                                Err(error) => {
                                    let _ = sent.send(Err(Error::Io(error.clone())));
                                    break 'session (SessionEnd::Lost, DisconnectReason::Io(error));
                                }
                            }
                        }
                        Some(Msg::Ping { reply }) => {
                            if !matches!(stage, Stage::Ready) {
                                let _ = reply.send(Err(Error::NotConnected));
                                continue;
                            }
                            let token = format!("p{}", self.new_id());
                            match self.write(&mut writer, format!("PING {token}\r\n")).await {
                                Ok(()) => {
                                    let now = Instant::now();
                                    pings.insert(token, PendingPing { reply, sent_at: now, deadline: now + request_timeout });
                                }
                                Err(error) => {
                                    let _ = reply.send(Err(Error::Io(error.clone())));
                                    break 'session (SessionEnd::Lost, DisconnectReason::Io(error));
                                }
                            }
                        }
                        Some(Msg::Connect { target }) => {
                            if let Some((host, port)) = target {
                                if host != self.options.host || port != self.options.port {
                                    self.options.host = host;
                                    self.options.port = port;
                                    break 'session (SessionEnd::Restart, DisconnectReason::Requested);
                                }
                            }
                        }
                        Some(Msg::Disconnect) => {
                            self.should_connect = false;
                            break 'session (SessionEnd::Restart, DisconnectReason::Requested);
                        }
                    },

                    read = reader.read(&mut buffer) => {
                        let count = match read {
                            Ok(0) => break 'session (SessionEnd::Lost, DisconnectReason::ClosedByServer),
                            Ok(count) => count,
                            Err(error) => break 'session (SessionEnd::Lost, DisconnectReason::Io(error.to_string())),
                        };
                        for incoming in decoder.feed(&buffer[..count]) {
                            match incoming {
                                Incoming::Pong(text) => {
                                    unanswered_ping = None;
                                    if let Some(ping) = pings.remove(text.trim()) {
                                        let _ = ping.reply.send(Ok(ping.sent_at.elapsed()));
                                    }
                                    if matches!(stage, Stage::AwaitingPong) {
                                        let id = self.new_id();
                                        if let Err(error) = self.write(&mut writer, format!("REQ {id} VERSION\r\n")).await {
                                            break 'session (SessionEnd::Lost, DisconnectReason::Io(error));
                                        }
                                        stage = Stage::AwaitingVersion { id };
                                        handshake_deadline = Some(Instant::now() + request_timeout);
                                    }
                                }
                                Incoming::Response(response) => {
                                    if let Stage::AwaitingVersion { id } = &stage {
                                        if response.req_id.as_deref() == Some(id.as_str()) {
                                            let version = if response.code < 400 {
                                                GetVersion.parse_response(&response).ok()
                                            } else {
                                                None
                                            };
                                            match &version {
                                                Some(info) if !info.detected => self.emit(Event::Warning(format!(
                                                    "unsupported CasparCG version: {}", info.full_version
                                                ))),
                                                None => self.emit(Event::Warning(format!(
                                                    "CasparCG did not report its version: {} {}", response.code, response.text
                                                ))),
                                                _ => {}
                                            }
                                            handshake_deadline = None;
                                            match self.options.osc_subscribe {
                                                Some(port) => {
                                                    let id = self.new_id();
                                                    if let Err(error) = self.write(&mut writer, format!("REQ {id} OSC SUBSCRIBE {port}\r\n")).await {
                                                        break 'session (SessionEnd::Lost, DisconnectReason::Io(error));
                                                    }
                                                    stage = Stage::AwaitingOsc { id, version };
                                                    handshake_deadline = Some(Instant::now() + request_timeout);
                                                }
                                                None => self.ready(&mut stage, version),
                                            }
                                            continue;
                                        }
                                    }
                                    if let Stage::AwaitingOsc { id, version } = &stage {
                                        if response.req_id.as_deref() == Some(id.as_str()) {
                                            if response.code >= 400 {
                                                self.emit(Event::Warning(format!(
                                                    "CasparCG refused the OSC subscription: {} {}", response.code, response.text
                                                )));
                                            }
                                            let version = version.clone();
                                            handshake_deadline = None;
                                            self.ready(&mut stage, version);
                                            continue;
                                        }
                                    }
                                    let waiting = response.req_id.as_deref().and_then(|id| requests.remove(id));
                                    match waiting {
                                        Some(request) => {
                                            let _ = request.reply.send(Ok(response));
                                        }
                                        None => self.emit(Event::Unmatched(response)),
                                    }
                                }
                                Incoming::Unrecognized(line) => self.emit(Event::Unrecognized(line)),
                            }
                        }
                    },

                    _ = tick(&mut ping_timer) => {
                        let interval = ping_interval.unwrap_or_default();
                        if unanswered_ping.is_some_and(|since| since.elapsed() >= interval * 2) {
                            break 'session (SessionEnd::Lost, DisconnectReason::PingTimeout);
                        }
                        if let Err(error) = self.write(&mut writer, "PING\r\n".to_owned()).await {
                            break 'session (SessionEnd::Lost, DisconnectReason::Io(error));
                        }
                        unanswered_ping.get_or_insert_with(Instant::now);
                    },

                    _ = sleep_until(next_deadline) => {
                        let now = Instant::now();
                        let expired: Vec<String> =
                            requests.iter().filter(|(_, r)| r.deadline <= now).map(|(id, _)| id.clone()).collect();
                        for id in expired {
                            if let Some(request) = requests.remove(&id) {
                                let _ = request.reply.send(Err(Error::Timeout));
                            }
                        }
                        let expired: Vec<String> =
                            pings.iter().filter(|(_, p)| p.deadline <= now).map(|(id, _)| id.clone()).collect();
                        for id in expired {
                            if let Some(ping) = pings.remove(&id) {
                                let _ = ping.reply.send(Err(Error::Timeout));
                            }
                        }
                        if handshake_deadline.is_some_and(|deadline| deadline <= now) {
                            handshake_deadline = None;
                            match stage {
                                // The first PONG never arrived: the server is not answering.
                                Stage::AwaitingPong => break 'session (SessionEnd::Lost, DisconnectReason::PingTimeout),
                                // It answers PING but not VERSION: carry on with the default version.
                                Stage::AwaitingVersion { .. } => {
                                    self.emit(Event::Warning("CasparCG did not answer VERSION in time".to_owned()));
                                    match self.options.osc_subscribe {
                                        Some(port) => {
                                            let id = self.new_id();
                                            if let Err(error) = self.write(&mut writer, format!("REQ {id} OSC SUBSCRIBE {port}\r\n")).await {
                                                break 'session (SessionEnd::Lost, DisconnectReason::Io(error));
                                            }
                                            stage = Stage::AwaitingOsc { id, version: None };
                                            handshake_deadline = Some(now + request_timeout);
                                        }
                                        None => self.ready(&mut stage, None),
                                    }
                                }
                                // It did not answer the OSC subscription: carry on without it.
                                Stage::AwaitingOsc { ref version, .. } => {
                                    self.emit(Event::Warning("CasparCG did not answer OSC SUBSCRIBE in time".to_owned()));
                                    let version = version.clone();
                                    self.ready(&mut stage, version);
                                }
                                Stage::Ready => {}
                            }
                        }
                    },
                }
            }
        };

        let _ = writer.shutdown().await;
        for (_, request) in requests.drain() {
            let _ = request.reply.send(Err(Error::Disconnected));
        }
        for (_, ping) in pings.drain() {
            let _ = ping.reply.send(Err(Error::Disconnected));
        }
        let was_ready = matches!(stage, Stage::Ready);
        self.set_state(if self.should_connect {
            ConnectionState::Connecting
        } else {
            ConnectionState::Disconnected
        });
        if was_ready {
            self.emit(Event::Disconnected(reason));
        } else if matches!(end, SessionEnd::Lost) {
            self.emit(Event::ConnectFailed(match reason {
                DisconnectReason::PingTimeout => "CasparCG did not answer PING".to_owned(),
                DisconnectReason::ClosedByServer => "CasparCG closed the connection".to_owned(),
                DisconnectReason::Io(error) => error,
                DisconnectReason::Requested => String::new(),
            }));
        }
        end
    }
}

async fn tick(timer: &mut Option<Interval>) {
    match timer {
        Some(timer) => {
            timer.tick().await;
        }
        None => std::future::pending().await,
    }
}

async fn sleep_until(deadline: Option<Instant>) {
    match deadline {
        Some(deadline) => tokio::time::sleep_until(deadline).await,
        None => std::future::pending().await,
    }
}
