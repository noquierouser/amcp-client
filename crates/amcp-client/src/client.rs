//! El cliente: la conexión con CasparCG y el envío de comandos.
//!
//! Una sola tarea es dueña del socket. Los [`Client`] son manijas livianas que le
//! mandan pedidos por un canal, así que se pueden clonar y usar desde varias
//! tareas a la vez sin candados.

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

/// Configuración del cliente. Los valores por defecto son los de `casparcg-connection`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Options {
    /// Nombre o dirección del equipo donde corre CasparCG. Por defecto `127.0.0.1`.
    pub host: String,
    /// Puerto AMCP. Por defecto 5250.
    pub port: u16,
    /// Conectar al crear el cliente. Si es `false`, hay que llamar a [`Client::connect`].
    pub auto_connect: bool,
    /// Tiempo máximo de espera de una respuesta. Por defecto 5 segundos.
    pub request_timeout: Duration,
    /// Cada cuánto se manda `PING` para vigilar la conexión. Por defecto 30 segundos.
    /// Con `None` no se vigila: sirve para servidores que no responden `PING`.
    pub ping_interval: Option<Duration>,
    /// Espera antes de reintentar la conexión. Por defecto 5 segundos.
    pub reconnect_delay: Duration,
    /// Tiempo máximo para establecer la conexión. Por defecto 5 segundos.
    pub connect_timeout: Duration,
    /// Fuerza la familia de versión con que se arman los comandos. Con `None` se
    /// usa la que informa el servidor al conectar.
    pub version: Option<Version>,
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

/// Estado de la conexión.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConnectionState {
    /// Sin conexión y sin intentar conectar.
    Disconnected,
    /// Intentando conectar, o esperando para reintentar.
    Connecting,
    /// Conectado y listo para recibir comandos.
    Connected(VersionInfo),
}

/// Por qué se perdió la conexión.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DisconnectReason {
    /// Se pidió con [`Client::disconnect`] o cambiando de servidor.
    Requested,
    /// CasparCG cerró la conexión.
    ClosedByServer,
    /// CasparCG dejó de responder `PING`.
    PingTimeout,
    /// Falló la lectura o la escritura.
    Io(String),
}

/// Aviso de algo que pasó en la conexión.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// La conexión quedó lista.
    Connected(VersionInfo),
    /// Se perdió una conexión que estaba lista.
    Disconnected(DisconnectReason),
    /// Falló un intento de conexión. Se va a reintentar.
    ConnectFailed(String),
    /// Llegó una respuesta que no corresponde a ningún pedido en espera, por
    /// ejemplo la de un comando que ya se había dado por vencido.
    Unmatched(RawResponse),
    /// Llegó una línea que no es una respuesta.
    Unrecognized(String),
    /// Algo no salió como se esperaba, pero la conexión sigue.
    Warning(String),
}

/// La respuesta a un comando, con sus datos ya interpretados.
#[derive(Debug, Clone, PartialEq)]
pub struct Response<T> {
    /// Los datos del comando.
    pub data: T,
    /// La respuesta tal como llegó.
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

/// Cliente AMCP.
///
/// Se crea dentro de un runtime de Tokio. Clonarlo es barato y todos los clones
/// comparten la misma conexión. La conexión se cierra cuando se suelta el último.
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

/// Un comando ya enviado, a la espera de su respuesta.
#[must_use = "la respuesta se pierde si no se espera"]
pub struct Pending<C: Command> {
    command: C,
    line: String,
    reply: oneshot::Receiver<Result<RawResponse, Error>>,
}

impl<C: Command> Pending<C> {
    /// El texto que se mandó, sin el prefijo `REQ`.
    pub fn line(&self) -> &str {
        &self.line
    }

    /// Espera la respuesta de CasparCG.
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
    /// Crea el cliente y, salvo que `auto_connect` sea `false`, empieza a conectar.
    ///
    /// No espera a que la conexión esté lista: para eso está [`Client::wait_connected`].
    /// Debe llamarse dentro de un runtime de Tokio.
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

    /// Empieza a conectar, si no lo estaba haciendo.
    pub fn connect(&self) {
        let _ = self.tx.send(Msg::Connect { target: None });
    }

    /// Cambia de servidor y conecta. Si había una conexión, la cierra.
    pub fn connect_to(&self, host: impl Into<String>, port: u16) {
        let _ = self.tx.send(Msg::Connect {
            target: Some((host.into(), port)),
        });
    }

    /// Cierra la conexión y deja de reintentar. Los comandos que esperaban
    /// respuesta fallan con [`Error::Disconnected`].
    pub fn disconnect(&self) {
        let _ = self.tx.send(Msg::Disconnect);
    }

    pub fn state(&self) -> ConnectionState {
        self.state.borrow().clone()
    }

    pub fn is_connected(&self) -> bool {
        matches!(*self.state.borrow(), ConnectionState::Connected(_))
    }

    /// La versión del servidor, si hay conexión.
    pub fn server_version(&self) -> Option<VersionInfo> {
        match &*self.state.borrow() {
            ConnectionState::Connected(info) => Some(info.clone()),
            _ => None,
        }
    }

    /// Un receptor que se entera de cada cambio de estado.
    pub fn watch_state(&self) -> watch::Receiver<ConnectionState> {
        self.state.clone()
    }

    /// Un receptor de avisos. Solo recibe lo que pase después de pedirlo.
    pub fn events(&self) -> broadcast::Receiver<Event> {
        self.events.subscribe()
    }

    /// Espera hasta que la conexión esté lista, o falla con [`Error::Timeout`].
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

    /// Manda un comando y devuelve apenas quedó escrito en la conexión, sin
    /// esperar la respuesta. Sirve para mandar varios comandos seguidos y esperar
    /// las respuestas después.
    pub async fn send<C: Command>(&self, command: C) -> Result<Pending<C>, Error> {
        let version = match &*self.state.borrow() {
            ConnectionState::Connected(info) => info.version,
            _ => return Err(Error::NotConnected),
        };
        let line = command.to_amcp(version);
        if line.trim().is_empty() {
            return Err(Error::InvalidCommand("el comando está vacío".to_owned()));
        }
        if line.contains(['\r', '\n']) {
            return Err(Error::InvalidCommand(
                "el comando contiene un salto de línea".to_owned(),
            ));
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

    /// Manda un comando y espera su respuesta.
    ///
    /// Una respuesta de error de CasparCG (4xx o 5xx) es un [`Error::Command`].
    pub async fn execute<C: Command>(&self, command: C) -> Result<C::Output, Error> {
        Ok(self.send(command).await?.response().await?.data)
    }

    /// Manda `PING` y devuelve cuánto tardó la respuesta.
    pub async fn ping(&self) -> Result<Duration, Error> {
        let (reply_tx, reply_rx) = oneshot::channel();
        self.tx.send(Msg::Ping { reply: reply_tx }).map_err(|_| Error::Closed)?;
        reply_rx.await.map_err(|_| Error::Disconnected)?
    }
}

/// Cómo terminó una sesión con el servidor.
enum SessionEnd {
    /// Se soltaron todos los clientes: la tarea termina.
    Shutdown,
    /// Se pidió desconectar o cambiar de servidor: se vuelve al inicio sin esperar.
    Restart,
    /// Se perdió la conexión: se espera antes de reintentar.
    Lost,
}

enum Stage {
    AwaitingPong,
    AwaitingVersion { id: String },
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

    /// Atiende un mensaje cuando no hay conexión. Devuelve `true` si cambió lo
    /// que hay que hacer (conectar, desconectar o cambiar de servidor).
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
                Some(Err(_)) => Some("se agotó el tiempo para conectar".to_owned()),
            };
            if let Some(failure) = failure {
                self.emit(Event::ConnectFailed(failure));
            }

            // Espera antes de reintentar, sin dejar de atender mensajes.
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
            Err(_) => Err("se agotó el tiempo al escribir en la conexión".to_owned()),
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
        // Momento en que se mandó el PING más antiguo que sigue sin respuesta.
        let mut unanswered_ping: Option<Instant> = None;

        // Saludo: con vigilancia, la conexión se da por buena cuando llega el
        // primer PONG, y recién entonces se pregunta la versión.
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
                                                    "versión de CasparCG no soportada: {}", info.full_version
                                                ))),
                                                None => self.emit(Event::Warning(format!(
                                                    "CasparCG no informó su versión: {} {}", response.code, response.text
                                                ))),
                                                _ => {}
                                            }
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
                                // Nunca llegó el primer PONG: el servidor no está respondiendo.
                                Stage::AwaitingPong => break 'session (SessionEnd::Lost, DisconnectReason::PingTimeout),
                                // Responde PING pero no VERSION: se sigue con la versión por defecto.
                                Stage::AwaitingVersion { .. } => {
                                    self.emit(Event::Warning("CasparCG no respondió VERSION a tiempo".to_owned()));
                                    self.ready(&mut stage, None);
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
                DisconnectReason::PingTimeout => "CasparCG no respondió PING".to_owned(),
                DisconnectReason::ClosedByServer => "CasparCG cerró la conexión".to_owned(),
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
