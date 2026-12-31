//! The client: the connection to CasparCG and the sending of commands.
//!
//! A single task owns the socket. [`Client`] values are light handles that send
//! it requests over a channel, so they can be cloned and used from several
//! tasks at once without locks.

use std::collections::HashMap;
use std::sync::Arc;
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
    Batch {
        lines: Vec<String>,
        sent: oneshot::Sender<Result<(), Error>>,
        replies: Vec<oneshot::Sender<Result<RawResponse, Error>>>,
        commit: oneshot::Sender<Result<RawResponse, Error>>,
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

type LineWriter = Arc<dyn Fn(Version) -> String + Send + Sync>;

/// Several commands that CasparCG executes together, on the same frame
/// (`BEGIN` … `COMMIT`).
///
/// ```no_run
/// use amcp_client::command::{MixerOpacity, Play};
/// use amcp_client::{Batch, Client};
///
/// # async fn demo(client: Client) -> Result<(), amcp_client::Error> {
/// let mut batch = Batch::new();
/// batch.add(Play::new(1, 10).clip("AMB"));
/// batch.add(MixerOpacity::new(1, 20, 0.0).duration(25));
/// client.execute_batch(batch).await?.ok()?;
/// # Ok(())
/// # }
/// ```
#[derive(Clone, Default)]
pub struct Batch {
    items: Vec<LineWriter>,
}

impl std::fmt::Debug for Batch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Batch").field("len", &self.items.len()).finish()
    }
}

/// A command added to a [`Batch`]. It gives access to its result in
/// [`BatchResult::get`].
#[derive(Debug)]
pub struct BatchItem<C> {
    index: usize,
    command: Arc<C>,
}

impl<C> Clone for BatchItem<C> {
    fn clone(&self) -> Self {
        BatchItem {
            index: self.index,
            command: self.command.clone(),
        }
    }
}

impl<C> BatchItem<C> {
    /// Position of the command in the batch, from 0.
    pub fn index(&self) -> usize {
        self.index
    }
}

impl Batch {
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds a command at the end of the batch.
    pub fn add<C>(&mut self, command: C) -> BatchItem<C>
    where
        C: Command + Send + Sync + 'static,
    {
        let command = Arc::new(command);
        let writer = command.clone();
        self.items.push(Arc::new(move |version| writer.to_amcp(version)));
        BatchItem {
            index: self.items.len() - 1,
            command,
        }
    }

    pub fn len(&self) -> usize {
        self.items.len()
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }
}

/// What CasparCG answered to each command of a [`Batch`].
#[derive(Debug, Clone, PartialEq)]
pub struct BatchResult {
    lines: Vec<String>,
    responses: Vec<Result<RawResponse, Error>>,
    commit: Option<RawResponse>,
}

impl BatchResult {
    /// Number of commands of the batch.
    pub fn len(&self) -> usize {
        self.responses.len()
    }

    pub fn is_empty(&self) -> bool {
        self.responses.is_empty()
    }

    /// The response to `COMMIT`. CasparCG only sends it when the batch holds
    /// two or more commands it accepted.
    pub fn commit(&self) -> Option<&RawResponse> {
        self.commit.as_ref()
    }

    /// `true` if CasparCG reports that some command of the batch failed
    /// (`COMMIT PARTIAL`).
    pub fn is_partial(&self) -> bool {
        self.commit
            .as_ref()
            .is_some_and(|commit| commit.text.contains("PARTIAL"))
    }

    /// The text of each command, in order, without the `REQ` prefix.
    pub fn lines(&self) -> &[String] {
        &self.lines
    }

    /// The unparsed response to the command at that position. An error
    /// response from CasparCG is here an `Ok` with its code.
    pub fn response(&self, index: usize) -> Option<&Result<RawResponse, Error>> {
        self.responses.get(index)
    }

    fn checked(&self, index: usize) -> Result<&RawResponse, Error> {
        match self.responses.get(index) {
            None => Err(Error::InvalidCommand(
                "the command is not part of this batch".to_owned(),
            )),
            Some(Err(error)) => Err(error.clone()),
            Some(Ok(raw)) if raw.code >= 400 => Err(Error::Command(CommandError {
                command: self.lines[index].clone(),
                response: raw.clone(),
            })),
            Some(Ok(raw)) => Ok(raw),
        }
    }

    /// The result of one command, parsed as if it had been sent alone.
    pub fn get<C: Command>(&self, item: &BatchItem<C>) -> Result<C::Output, Error> {
        let raw = self.checked(item.index)?;
        item.command.parse_response(raw).map_err(|message| Error::Parse {
            message,
            response: raw.clone(),
        })
    }

    /// Fails with the first error of the batch, if there is one.
    pub fn ok(&self) -> Result<(), Error> {
        (0..self.responses.len()).try_for_each(|index| self.checked(index).map(|_| ()))
    }
}

/// `true` if CasparCG refused the command when reading it, before adding it to
/// the batch. Those do not count for the response to `COMMIT`.
fn refused_on_arrival(response: &RawResponse) -> bool {
    let text = response.text.trim();
    response.code >= 400
        && (text.ends_with("ERROR") || text == "FAILED" || (response.code == 503 && !text.starts_with("LOCK")))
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

    /// Sends several commands for CasparCG to execute together, on the same
    /// frame, and waits for all the responses.
    ///
    /// It only fails as a whole when the batch could not be sent or CasparCG
    /// refused it whole. The outcome of each command is in the [`BatchResult`]:
    /// check it with [`BatchResult::ok`] or [`BatchResult::get`].
    ///
    /// A batch of one command is sent as a plain command, and an empty one
    /// sends nothing: CasparCG answers neither with a `COMMIT`.
    ///
    /// CasparCG has batches since 2.4. To an older server the commands are sent
    /// one after the other, in order, and each one takes effect on its own:
    /// [`BatchResult::commit`] is `None` and the result still says which failed.
    pub async fn execute_batch(&self, batch: Batch) -> Result<BatchResult, Error> {
        let (version, has_batches) = match &*self.state.borrow() {
            ConnectionState::Connected(info) => (info.version, info.has_batches()),
            _ => return Err(Error::NotConnected),
        };
        let lines: Vec<String> = batch.items.iter().map(|item| item(version)).collect();
        for line in &lines {
            if line.trim().is_empty() {
                return Err(Error::InvalidCommand("the command is empty".to_owned()));
            }
            if line.contains(['\r', '\n']) {
                return Err(Error::InvalidCommand("the command contains a line break".to_owned()));
            }
        }
        if lines.is_empty() {
            return Ok(BatchResult {
                lines,
                responses: Vec::new(),
                commit: None,
            });
        }

        let (sent_tx, sent_rx) = oneshot::channel();
        if lines.len() == 1 {
            let (reply_tx, reply_rx) = oneshot::channel();
            self.tx
                .send(Msg::Request {
                    line: lines[0].clone(),
                    sent: sent_tx,
                    reply: reply_tx,
                })
                .map_err(|_| Error::Closed)?;
            sent_rx.await.map_err(|_| Error::Closed)??;
            let response = reply_rx.await.unwrap_or(Err(Error::Disconnected));
            return Ok(BatchResult {
                lines,
                responses: vec![response],
                commit: None,
            });
        }

        if !has_batches {
            // Before 2.4 CasparCG has no `BEGIN` and `COMMIT`: the commands go one
            // after the other, in order, and each one takes effect on its own.
            let mut waiting = Vec::with_capacity(lines.len());
            for line in &lines {
                let (sent_tx, sent_rx) = oneshot::channel();
                let (reply_tx, reply_rx) = oneshot::channel();
                self.tx
                    .send(Msg::Request {
                        line: line.clone(),
                        sent: sent_tx,
                        reply: reply_tx,
                    })
                    .map_err(|_| Error::Closed)?;
                waiting.push((sent_rx, reply_rx));
            }
            let mut responses = Vec::with_capacity(waiting.len());
            for (sent, reply) in waiting {
                responses.push(match sent.await {
                    Ok(Ok(())) => reply.await.unwrap_or(Err(Error::Disconnected)),
                    Ok(Err(error)) => Err(error),
                    Err(_) => Err(Error::Closed),
                });
            }
            return Ok(BatchResult {
                lines,
                responses,
                commit: None,
            });
        }

        let (reply_txs, reply_rxs): (Vec<_>, Vec<_>) = lines.iter().map(|_| oneshot::channel()).unzip();
        let (commit_tx, mut commit_rx) = oneshot::channel();
        self.tx
            .send(Msg::Batch {
                lines: lines.clone(),
                sent: sent_tx,
                replies: reply_txs,
                commit: commit_tx,
            })
            .map_err(|_| Error::Closed)?;
        sent_rx.await.map_err(|_| Error::Closed)??;

        let all = async {
            let mut responses = Vec::with_capacity(reply_rxs.len());
            for reply in reply_rxs {
                responses.push(reply.await.unwrap_or(Err(Error::Disconnected)));
            }
            responses
        };
        tokio::pin!(all);
        let mut commit: Option<Result<RawResponse, Error>> = None;
        let responses = loop {
            tokio::select! {
                biased;
                responses = &mut all => break responses,
                reply = &mut commit_rx, if commit.is_none() => {
                    let reply = reply.unwrap_or(Err(Error::Disconnected));
                    if let Ok(raw) = &reply {
                        // CasparCG refused the whole batch, for example with a full queue.
                        if raw.code >= 400 {
                            return Err(Error::Command(CommandError {
                                command: "BEGIN ... COMMIT".to_owned(),
                                response: raw.clone(),
                            }));
                        }
                    }
                    commit = Some(reply);
                }
            }
        };

        let accepted = responses
            .iter()
            .filter(|response| matches!(response, Ok(raw) if !refused_on_arrival(raw)))
            .count();
        let commit = match commit {
            Some(reply) => reply.ok(),
            // With fewer than two accepted commands CasparCG sends no `COMMIT` response.
            None if accepted >= 2 => commit_rx.await.ok().and_then(Result::ok),
            None => None,
        };
        Ok(BatchResult {
            lines,
            responses,
            commit,
        })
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
            Msg::Batch { sent, .. } => {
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
                        Some(Msg::Batch { lines, sent, replies, commit }) => {
                            if !matches!(stage, Stage::Ready) {
                                let _ = sent.send(Err(Error::NotConnected));
                                continue;
                            }
                            // `BEGIN` is never answered: CasparCG keeps its
                            // identifier for the response to `COMMIT`. Everything goes
                            // in one write, so no other command gets in the middle.
                            let batch_id = self.new_id();
                            let mut text = format!("REQ {batch_id} BEGIN\r\n");
                            let mut ids = Vec::with_capacity(lines.len());
                            for line in &lines {
                                let id = self.new_id();
                                text.push_str(&format!("REQ {id} {line}\r\n"));
                                ids.push(id);
                            }
                            text.push_str(&format!("REQ {batch_id} COMMIT\r\n"));
                            match self.write(&mut writer, text).await {
                                Ok(()) => {
                                    let deadline = Instant::now() + request_timeout;
                                    for (id, reply) in ids.into_iter().zip(replies) {
                                        requests.insert(id, PendingRequest { reply, deadline });
                                    }
                                    requests.insert(batch_id, PendingRequest { reply: commit, deadline });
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
                                    // CasparCG 2.1 has no `PING`: it answers `400 ERROR` with the line it
                                    // did not understand. There the watchdog is left off for the session.
                                    if response.req_id.is_none() && response.code == 400 {
                                        let echoed = response.data.first().map(|line| line.trim()).unwrap_or_default();
                                        let token = echoed
                                            .strip_prefix("PING")
                                            .filter(|rest| rest.is_empty() || rest.starts_with(' '))
                                            .map(str::trim);
                                        if let Some(token) = token {
                                            unanswered_ping = None;
                                            ping_timer = None;
                                            if let Some(ping) = pings.remove(token) {
                                                let _ = ping.reply.send(Err(Error::Command(CommandError {
                                                    command: echoed.to_owned(),
                                                    response: response.clone(),
                                                })));
                                            }
                                            if matches!(stage, Stage::AwaitingPong) {
                                                self.emit(Event::Warning(
                                                    "CasparCG does not know PING: the connection is not watched".to_owned(),
                                                ));
                                                let id = self.new_id();
                                                if let Err(error) = self.write(&mut writer, format!("REQ {id} VERSION\r\n")).await {
                                                    break 'session (SessionEnd::Lost, DisconnectReason::Io(error));
                                                }
                                                stage = Stage::AwaitingVersion { id };
                                                handshake_deadline = Some(Instant::now() + request_timeout);
                                            }
                                            continue;
                                        }
                                    }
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
