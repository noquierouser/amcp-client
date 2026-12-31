//! Commands about the server itself and its channels: outputs, settings,
//! logs, locks and shutdown.

use super::data::non_empty_lines;
use super::info::{Node, parse_xml};
use super::playback::no_data;
use super::{Command, CustomParams, CustomValue, Line, channel_layer, quote, token};
use crate::protocol::RawResponse;
use crate::types::Version;

/// `SWAP`: exchanges two layers, or everything two channels hold.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Swap {
    pub channel: u16,
    pub layer: Option<u16>,
    pub channel2: u16,
    pub layer2: Option<u16>,
    /// Exchange the `MIXER` settings too (`TRANSFORMS`).
    /// `casparcg-connection` accepts the option and never sends it.
    pub transforms: bool,
}

impl Swap {
    /// Exchanges two layers.
    pub fn layers(channel: u16, layer: u16, channel2: u16, layer2: u16) -> Self {
        Swap {
            channel,
            layer: Some(layer),
            channel2,
            layer2: Some(layer2),
            transforms: false,
        }
    }

    /// Exchanges every layer of two channels.
    pub fn channels(channel: u16, channel2: u16) -> Self {
        Swap {
            channel,
            layer: None,
            channel2,
            layer2: None,
            transforms: false,
        }
    }

    pub fn transforms(mut self, transforms: bool) -> Self {
        self.transforms = transforms;
        self
    }
}

impl Command for Swap {
    type Output = ();

    fn to_amcp(&self, _version: Version) -> String {
        let mut line = Line::new("SWAP");
        match (self.layer, self.layer2) {
            (Some(layer), Some(layer2)) => {
                line.push(channel_layer(self.channel, layer));
                line.push(channel_layer(self.channel2, layer2));
            }
            _ => {
                line.push(self.channel.to_string());
                line.push(self.channel2.to_string());
            }
        }
        if self.transforms {
            line.push("TRANSFORMS");
        }
        line.finish()
    }

    fn parse_response(&self, response: &RawResponse) -> Result<(), String> {
        no_data(response)
    }
}

/// `ADD`: adds an output (a consumer) to a channel.
///
/// ```
/// use amcp_client::command::{Add, Command};
/// # use amcp_client::Version;
///
/// let record = Add::new(1, "FILE").arg("out.mp4").arg("-codec:v").arg("libx264");
/// assert_eq!(record.to_amcp(Version::V23), "ADD 1 FILE out.mp4 -codec:v libx264");
/// ```
#[derive(Debug, Clone, PartialEq)]
pub struct Add {
    pub channel: u16,
    /// Number to remove the output with later. Without it CasparCG gives it
    /// one that depends on the type of output.
    pub index: Option<u16>,
    /// The output and, if wanted, its parameters, as they go in the command:
    /// `DECKLINK 1`, `SCREEN`, `FILE`.
    pub consumer: String,
    /// More parameters. Each one is quoted if it needs it.
    pub args: Vec<String>,
    pub custom: CustomParams,
}

impl Add {
    pub fn new(channel: u16, consumer: impl Into<String>) -> Self {
        Add {
            channel,
            index: None,
            consumer: consumer.into(),
            args: Vec::new(),
            custom: CustomParams::default(),
        }
    }

    pub fn index(mut self, index: u16) -> Self {
        self.index = Some(index);
        self
    }

    /// Adds a parameter, quoted if it has spaces.
    pub fn arg(mut self, value: impl ToString) -> Self {
        self.args.push(value.to_string());
        self
    }

    /// Adds an extra parameter at the end of the command.
    pub fn param(mut self, key: impl Into<String>, value: impl Into<CustomValue>) -> Self {
        self.custom.push(key, value);
        self
    }
}

impl Command for Add {
    type Output = ();

    fn to_amcp(&self, _version: Version) -> String {
        let mut line = Line::new("ADD");
        line.push(match self.index {
            Some(index) => channel_layer(self.channel, index),
            None => self.channel.to_string(),
        });
        line.push(self.consumer.trim());
        for arg in &self.args {
            line.push(token(arg));
        }
        self.custom.write(&mut line);
        line.finish()
    }

    fn parse_response(&self, response: &RawResponse) -> Result<(), String> {
        no_data(response)
    }
}

/// `REMOVE`: removes an output from a channel, by its number or by the same
/// description it was added with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Remove {
    pub channel: u16,
    pub index: Option<u16>,
    pub consumer: Option<String>,
}

impl Remove {
    /// Removes the output with that number.
    pub fn index(channel: u16, index: u16) -> Self {
        Remove {
            channel,
            index: Some(index),
            consumer: None,
        }
    }

    /// Removes the output that matches the description, for example `DECKLINK 1`.
    pub fn consumer(channel: u16, consumer: impl Into<String>) -> Self {
        Remove {
            channel,
            index: None,
            consumer: Some(consumer.into()),
        }
    }
}

impl Command for Remove {
    type Output = ();

    fn to_amcp(&self, _version: Version) -> String {
        let mut line = Line::new("REMOVE");
        line.push(match self.index {
            Some(index) => channel_layer(self.channel, index),
            None => self.channel.to_string(),
        });
        if let Some(consumer) = &self.consumer {
            line.push(consumer.trim());
        }
        line.finish()
    }

    fn parse_response(&self, response: &RawResponse) -> Result<(), String> {
        no_data(response)
    }
}

/// `PRINT`: saves the current frame of a channel as an image in the media folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Print {
    pub channel: u16,
    /// File name, without extension. Without it CasparCG uses the date.
    pub name: Option<String>,
}

impl Print {
    pub fn new(channel: u16) -> Self {
        Print { channel, name: None }
    }

    pub fn name(mut self, name: impl Into<String>) -> Self {
        self.name = Some(name.into());
        self
    }
}

impl Command for Print {
    type Output = ();

    fn to_amcp(&self, _version: Version) -> String {
        match self.name.as_deref().filter(|name| !name.is_empty()) {
            Some(name) => format!("PRINT {} {}", self.channel, quote(name)),
            None => format!("PRINT {}", self.channel),
        }
    }

    fn parse_response(&self, response: &RawResponse) -> Result<(), String> {
        no_data(response)
    }
}

/// How much the server writes to its log.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum LogLevel {
    Trace,
    Debug,
    Info,
    Warning,
    Error,
    Fatal,
}

impl LogLevel {
    /// All the variants.
    pub const ALL: &'static [LogLevel] = &[
        LogLevel::Trace,
        LogLevel::Debug,
        LogLevel::Info,
        LogLevel::Warning,
        LogLevel::Error,
        LogLevel::Fatal,
    ];

    pub fn as_str(&self) -> &'static str {
        match self {
            LogLevel::Trace => "trace",
            LogLevel::Debug => "debug",
            LogLevel::Info => "info",
            LogLevel::Warning => "warning",
            LogLevel::Error => "error",
            LogLevel::Fatal => "fatal",
        }
    }

    /// Reads a level name, in any case.
    pub fn parse(text: &str) -> Option<LogLevel> {
        let text = text.trim();
        LogLevel::ALL
            .iter()
            .copied()
            .find(|level| level.as_str().eq_ignore_ascii_case(text))
    }
}

/// `LOG LEVEL`: changes how much the server writes to its log.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SetLogLevel {
    pub level: LogLevel,
}

impl SetLogLevel {
    pub fn new(level: LogLevel) -> Self {
        SetLogLevel { level }
    }
}

impl Command for SetLogLevel {
    type Output = ();

    fn to_amcp(&self, _version: Version) -> String {
        format!("LOG LEVEL {}", self.level.as_str())
    }

    fn parse_response(&self, response: &RawResponse) -> Result<(), String> {
        no_data(response)
    }
}

/// `LOG LEVEL` with no value: the current level.
///
/// Exists in CasparCG 2.5 and not in `casparcg-connection`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct GetLogLevel;

impl Command for GetLogLevel {
    type Output = LogLevel;

    fn to_amcp(&self, _version: Version) -> String {
        "LOG LEVEL".to_owned()
    }

    fn parse_response(&self, response: &RawResponse) -> Result<LogLevel, String> {
        let line = response.data.first().ok_or("the response carries no data")?;
        LogLevel::parse(line).ok_or_else(|| format!("unknown log level `{}`", line.trim()))
    }
}

/// A kind of log message that can be turned on and off with [`LogCategory`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LogCategoryKind {
    Calltrace,
    Communication,
}

impl LogCategoryKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            LogCategoryKind::Calltrace => "calltrace",
            LogCategoryKind::Communication => "communication",
        }
    }
}

/// `LOG CATEGORY`: turns a kind of log message on or off.
///
/// CasparCG 2.5 does not have it: it answers `400`. It is here for the
/// versions that do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LogCategory {
    pub category: LogCategoryKind,
    pub enable: bool,
}

impl LogCategory {
    pub fn new(category: LogCategoryKind, enable: bool) -> Self {
        LogCategory { category, enable }
    }
}

impl Command for LogCategory {
    type Output = ();

    fn to_amcp(&self, _version: Version) -> String {
        // `casparcg-connection` glues the name to the value (`calltrace1`).
        format!("LOG CATEGORY {} {}", self.category.as_str(), u8::from(self.enable))
    }

    fn parse_response(&self, response: &RawResponse) -> Result<(), String> {
        no_data(response)
    }
}

/// `SET`: changes a setting of a channel. CasparCG 2.5 only has `MODE`, the
/// video format.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Set {
    pub channel: u16,
    pub variable: String,
    pub value: String,
}

impl Set {
    pub fn new(channel: u16, variable: impl Into<String>, value: impl Into<String>) -> Self {
        Set {
            channel,
            variable: variable.into(),
            value: value.into(),
        }
    }

    /// Changes the video format of the channel, for example to `1080i5000`.
    pub fn mode(channel: u16, format: impl Into<String>) -> Self {
        Set::new(channel, "MODE", format)
    }

    /// Changes the audio channel layout. Only before CasparCG 2.2.
    pub fn channel_layout(channel: u16, layout: impl Into<String>) -> Self {
        Set::new(channel, "CHANNEL_LAYOUT", layout)
    }
}

impl Command for Set {
    type Output = ();

    fn to_amcp(&self, _version: Version) -> String {
        format!("SET {} {} {}", self.channel, token(&self.variable), token(&self.value))
    }

    fn parse_response(&self, response: &RawResponse) -> Result<(), String> {
        no_data(response)
    }
}

/// What a [`Lock`] does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LockAction {
    /// Take the channel for this connection.
    Acquire,
    /// Give back the channel.
    Release,
    /// Remove the locks of every connection. Needs the phrase from the server configuration.
    Clear,
}

impl LockAction {
    pub fn as_str(&self) -> &'static str {
        match self {
            LockAction::Acquire => "ACQUIRE",
            LockAction::Release => "RELEASE",
            LockAction::Clear => "CLEAR",
        }
    }
}

/// `LOCK`: reserves a channel for this connection. While it is taken, the
/// other connections get `503` on that channel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Lock {
    pub channel: u16,
    pub action: LockAction,
    pub secret: Option<String>,
}

impl Lock {
    /// Takes the channel. Another connection can share it with the same phrase.
    pub fn acquire(channel: u16, secret: impl Into<String>) -> Self {
        Lock {
            channel,
            action: LockAction::Acquire,
            secret: Some(secret.into()),
        }
    }

    /// Gives back the channel.
    pub fn release(channel: u16) -> Self {
        Lock {
            channel,
            action: LockAction::Release,
            secret: None,
        }
    }

    /// Removes every lock of the channel, with the phrase from the server
    /// configuration (`lock-clear-phrase`).
    pub fn clear(channel: u16, phrase: impl Into<String>) -> Self {
        Lock {
            channel,
            action: LockAction::Clear,
            secret: Some(phrase.into()),
        }
    }
}

impl Command for Lock {
    type Output = ();

    fn to_amcp(&self, _version: Version) -> String {
        let mut line = Line::new("LOCK");
        line.push(self.channel.to_string());
        line.push(self.action.as_str());
        if let Some(secret) = self.secret.as_deref().filter(|secret| !secret.is_empty()) {
            line.push(quote(secret));
        }
        line.finish()
    }

    fn parse_response(&self, response: &RawResponse) -> Result<(), String> {
        no_data(response)
    }
}

macro_rules! bare_command {
    ($(#[$meta:meta])* $name:ident, $text:literal, $output:ty, $parse:expr) => {
        $(#[$meta])*
        #[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
        pub struct $name;

        impl Command for $name {
            type Output = $output;

            fn to_amcp(&self, _version: Version) -> String {
                $text.to_owned()
            }

            fn parse_response(&self, response: &RawResponse) -> Result<$output, String> {
                $parse(response)
            }
        }
    };
}

fn text(response: &RawResponse) -> Result<String, String> {
    Ok(response.data.join("\n"))
}

fn lines(response: &RawResponse) -> Result<Vec<String>, String> {
    Ok(non_empty_lines(response))
}

bare_command!(
    /// `FLS`: the fonts the media scanner knows, one per line as it sends them.
    Fls,
    "FLS",
    Vec<String>,
    lines
);
bare_command!(
    /// `DIAG`: opens the diagnostics window on the server.
    Diag,
    "DIAG",
    (),
    no_data
);
bare_command!(
    /// `GL INFO`: state of the graphics memory, as the XML the server sends.
    GlInfo,
    "GL INFO",
    String,
    text
);
bare_command!(
    /// `GL GC`: frees the graphics memory that is not in use.
    GlGc,
    "GL GC",
    (),
    no_data
);
bare_command!(
    /// `BYE`: asks the server to close this connection.
    ///
    /// CasparCG closes without answering, so the command ends with
    /// [`Error::Disconnected`](crate::Error::Disconnected), and the client then
    /// connects again. To close for good use [`Client::disconnect`](crate::Client::disconnect).
    Bye,
    "BYE",
    (),
    no_data
);
bare_command!(
    /// `KILL`: shuts the server down.
    Kill,
    "KILL",
    (),
    no_data
);
bare_command!(
    /// `RESTART`: shuts the server down with the exit code that asks whoever
    /// started it to start it again.
    Restart,
    "RESTART",
    (),
    no_data
);
bare_command!(
    /// `INFO SYSTEM`: description of the machine, as text.
    ///
    /// CasparCG 2.5 does not have it and answers as to a plain `INFO`. It is
    /// here for the versions that do.
    InfoSystem,
    "INFO SYSTEM",
    String,
    text
);
bare_command!(
    /// `INFO SERVER`: state of every channel, as text.
    ///
    /// CasparCG 2.5 does not have it and answers as to a plain `INFO`. It is
    /// here for the versions that do.
    InfoServer,
    "INFO SERVER",
    String,
    text
);
bare_command!(
    /// `INFO QUEUES`: state of the command queues, as text.
    ///
    /// CasparCG 2.5 does not have it and answers as to a plain `INFO`. It is
    /// here for the versions that do.
    InfoQueues,
    "INFO QUEUES",
    String,
    text
);
bare_command!(
    /// `INFO THREADS`: the threads of the server, as text.
    ///
    /// CasparCG 2.5 does not have it and answers as to a plain `INFO`. It is
    /// here for the versions that do.
    InfoThreads,
    "INFO THREADS",
    String,
    text
);

/// `TLS`: the templates the media scanner knows, one per line as it sends them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Tls {
    /// CasparCG 2.5 ignores it and lists everything.
    pub sub_directory: Option<String>,
}

impl Tls {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn sub_directory(mut self, sub_directory: impl Into<String>) -> Self {
        self.sub_directory = Some(sub_directory.into());
        self
    }
}

impl Command for Tls {
    type Output = Vec<String>;

    fn to_amcp(&self, _version: Version) -> String {
        match self.sub_directory.as_deref().filter(|dir| !dir.is_empty()) {
            Some(dir) => format!("TLS {}", quote(dir)),
            None => "TLS".to_owned(),
        }
    }

    fn parse_response(&self, response: &RawResponse) -> Result<Vec<String>, String> {
        lines(response)
    }
}

/// `INFO TEMPLATE`: description of a template, as text.
///
/// CasparCG 2.5 does not have it and answers as to a plain `INFO`. It is
/// here for the versions that do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InfoTemplate {
    pub template: String,
}

impl InfoTemplate {
    pub fn new(template: impl Into<String>) -> Self {
        InfoTemplate {
            template: template.into(),
        }
    }
}

impl Command for InfoTemplate {
    type Output = String;

    fn to_amcp(&self, _version: Version) -> String {
        format!("INFO TEMPLATE {}", quote(&self.template))
    }

    fn parse_response(&self, response: &RawResponse) -> Result<String, String> {
        text(response)
    }
}

/// `INFO DELAY`: the delay of a channel or a layer, as text.
///
/// CasparCG 2.5 does not have it and answers as to a plain `INFO`. It is
/// here for the versions that do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InfoDelay {
    pub channel: u16,
    pub layer: Option<u16>,
}

impl InfoDelay {
    pub fn channel(channel: u16) -> Self {
        InfoDelay { channel, layer: None }
    }

    pub fn layer(channel: u16, layer: u16) -> Self {
        InfoDelay {
            channel,
            layer: Some(layer),
        }
    }
}

impl Command for InfoDelay {
    type Output = String;

    fn to_amcp(&self, _version: Version) -> String {
        // The channel goes before the word `DELAY`: that is how the servers
        // that have the command read it. `casparcg-connection` puts it after.
        match self.layer {
            Some(layer) => format!("INFO {} DELAY", channel_layer(self.channel, layer)),
            None => format!("INFO {} DELAY", self.channel),
        }
    }

    fn parse_response(&self, response: &RawResponse) -> Result<String, String> {
        text(response)
    }
}

/// The folders of the server: the answer of [`InfoPaths`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PathsInfo {
    pub media: Option<String>,
    pub log: Option<String>,
    pub data: Option<String>,
    pub template: Option<String>,
    /// The folder the server was started from.
    pub initial: Option<String>,
    /// The whole `<paths>` element.
    pub root: Node,
}

bare_command!(
    /// `INFO PATHS`: the folders of the server.
    InfoPaths,
    "INFO PATHS",
    PathsInfo,
    parse_paths
);

fn parse_paths(response: &RawResponse) -> Result<PathsInfo, String> {
    let root = parse_xml(&response.data.join("\n"))?;
    if root.name != "paths" {
        return Err(format!("expected <paths> and got <{}>", root.name));
    }
    let get = |name: &str| root.text_at(name).map(str::to_owned);
    Ok(PathsInfo {
        media: get("media-path"),
        log: get("log-path"),
        data: get("data-path"),
        template: get("template-path"),
        initial: get("initial-path"),
        root,
    })
}

/// An output declared in the configuration of a channel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConsumerConfig {
    /// The element name: `decklink`, `screen`, `system-audio`, `ffmpeg`, `ndi`…
    pub kind: String,
    /// The element with all its settings, for example `device` or `embedded-audio`.
    pub settings: Node,
}

impl ConsumerConfig {
    /// The text of a setting.
    pub fn get(&self, name: &str) -> Option<&str> {
        self.settings.text_at(name)
    }

    /// A setting as a number.
    pub fn number(&self, name: &str) -> Option<f64> {
        self.get(name)?.trim().parse().ok()
    }

    /// A setting as true or false.
    pub fn flag(&self, name: &str) -> Option<bool> {
        match self.get(name)?.trim() {
            "true" => Some(true),
            "false" => Some(false),
            _ => None,
        }
    }
}

/// A channel in the configuration.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ChannelConfig {
    pub video_mode: Option<String>,
    pub consumers: Vec<ConsumerConfig>,
    /// The producers the channel starts with: layer number and command text.
    pub producers: Vec<(u32, String)>,
}

/// A video format declared in the configuration.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct VideoModeConfig {
    pub id: Option<String>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub time_scale: Option<u32>,
    pub duration: Option<u32>,
    pub cadence: Option<String>,
}

/// The configuration of the server: the answer of [`InfoConfig`].
///
/// The fields read what is used most. Everything else is in
/// [`ConfigInfo::root`], and the text as it arrived in [`ConfigInfo::xml`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ConfigInfo {
    pub log_level: Option<LogLevel>,
    pub media_path: Option<String>,
    pub log_path: Option<String>,
    pub data_path: Option<String>,
    pub template_path: Option<String>,
    pub lock_clear_phrase: Option<String>,
    pub channels: Vec<ChannelConfig>,
    /// Ports of the AMCP controllers, with their protocol.
    pub controllers: Vec<(u16, String)>,
    /// Address of the media scanner: host and port.
    pub media_server: Option<(String, u16)>,
    pub osc_default_port: Option<u16>,
    pub osc_disable_send_to_amcp_clients: Option<bool>,
    /// Addresses the server always sends OSC to: address and port.
    pub osc_predefined_clients: Vec<(String, u16)>,
    pub video_modes: Vec<VideoModeConfig>,
    /// The whole `<configuration>` element.
    pub root: Node,
    /// The XML as it arrived.
    pub xml: String,
}

bare_command!(
    /// `INFO CONFIG`: the configuration the server is running with.
    InfoConfig,
    "INFO CONFIG",
    ConfigInfo,
    parse_config
);

fn number<T: std::str::FromStr>(node: &Node, name: &str) -> Option<T> {
    node.text_at(name).and_then(|text| text.trim().parse().ok())
}

fn parse_config(response: &RawResponse) -> Result<ConfigInfo, String> {
    let xml = response.data.join("\n");
    let root = parse_xml(&xml)?;
    if root.name != "configuration" {
        return Err(format!("expected <configuration> and got <{}>", root.name));
    }
    let get = |path: &str| {
        root.text_at(path)
            .map(|text| text.trim().to_owned())
            .filter(|t| !t.is_empty())
    };

    let channels = root
        .find("channels")
        .map(|channels| {
            channels
                .children
                .iter()
                .filter(|child| child.name == "channel")
                .map(|channel| ChannelConfig {
                    video_mode: channel.text_at("video-mode").map(|text| text.trim().to_owned()),
                    consumers: channel
                        .find("consumers")
                        .map(|consumers| {
                            consumers
                                .children
                                .iter()
                                .map(|consumer| ConsumerConfig {
                                    kind: consumer.name.clone(),
                                    settings: consumer.clone(),
                                })
                                .collect()
                        })
                        .unwrap_or_default(),
                    producers: channel
                        .find("producers")
                        .map(|producers| {
                            producers
                                .children
                                .iter()
                                .filter(|child| child.name == "producer")
                                .map(|producer| (0, producer.text.trim().to_owned()))
                                .collect()
                        })
                        .unwrap_or_default(),
                })
                .collect()
        })
        .unwrap_or_default();

    let mut channels: Vec<ChannelConfig> = channels;
    // The layer of each producer is an attribute, which `Node` does not keep.
    if let Ok(document) = roxmltree::Document::parse(xml.trim()) {
        let ids = document
            .descendants()
            .filter(|node| node.has_tag_name("channel"))
            .map(|channel| {
                channel
                    .descendants()
                    .filter(|node| node.has_tag_name("producer"))
                    .map(|producer| {
                        producer
                            .attribute("id")
                            .and_then(|id| id.trim().parse().ok())
                            .unwrap_or(0)
                    })
                    .collect::<Vec<u32>>()
            });
        for (channel, ids) in channels.iter_mut().zip(ids) {
            for (producer, id) in channel.producers.iter_mut().zip(ids) {
                producer.0 = id;
            }
        }
    }

    let controllers = root
        .find("controllers")
        .map(|controllers| {
            controllers
                .children
                .iter()
                .filter(|child| child.name == "tcp")
                .filter_map(|tcp| {
                    let port = number(tcp, "port")?;
                    Some((port, tcp.text_at("protocol").unwrap_or_default().trim().to_owned()))
                })
                .collect()
        })
        .unwrap_or_default();

    let media_server = root.find("amcp/media-server").and_then(|server| {
        let host = server.text_at("host")?.trim().to_owned();
        Some((host, number(server, "port")?))
    });

    let osc_predefined_clients = root
        .find("osc/predefined-clients")
        .map(|clients| {
            clients
                .children
                .iter()
                .filter(|child| child.name == "predefined-client")
                .filter_map(|client| {
                    let address = client.text_at("address")?.trim().to_owned();
                    Some((address, number(client, "port")?))
                })
                .collect()
        })
        .unwrap_or_default();

    let video_modes = root
        .find("video-modes")
        .map(|modes| {
            modes
                .children
                .iter()
                .filter(|child| child.name == "video-mode")
                .map(|mode| VideoModeConfig {
                    id: mode.text_at("id").map(|text| text.trim().to_owned()),
                    width: number(mode, "width"),
                    height: number(mode, "height"),
                    time_scale: number(mode, "time-scale"),
                    duration: number(mode, "duration"),
                    cadence: mode.text_at("cadence").map(|text| text.trim().to_owned()),
                })
                .collect()
        })
        .unwrap_or_default();

    Ok(ConfigInfo {
        log_level: get("log-level").and_then(|level| LogLevel::parse(&level)),
        media_path: get("paths/media-path"),
        log_path: get("paths/log-path"),
        data_path: get("paths/data-path"),
        template_path: get("paths/template-path"),
        lock_clear_phrase: get("lock-clear-phrase"),
        channels,
        controllers,
        media_server,
        osc_default_port: root.find("osc").and_then(|osc| number(osc, "default-port")),
        osc_disable_send_to_amcp_clients: root
            .text_at("osc/disable-send-to-amcp-clients")
            .and_then(|text| match text.trim() {
                "true" => Some(true),
                "false" => Some(false),
                _ => None,
            }),
        osc_predefined_clients,
        video_modes,
        root,
        xml,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const V: Version = Version::V23;

    fn response(code: u16, data: &[&str]) -> RawResponse {
        RawResponse {
            req_id: None,
            code,
            text: "OK".into(),
            data: data.iter().map(|line| (*line).to_owned()).collect(),
        }
    }

    #[test]
    fn swap() {
        assert_eq!(Swap::layers(1, 10, 2, 20).to_amcp(V), "SWAP 1-10 2-20");
        assert_eq!(Swap::channels(1, 2).transforms(true).to_amcp(V), "SWAP 1 2 TRANSFORMS");
    }

    #[test]
    fn add_and_remove() {
        assert_eq!(Add::new(1, "DECKLINK 1").to_amcp(V), "ADD 1 DECKLINK 1");
        assert_eq!(
            Add::new(1, "FILE")
                .index(99)
                .arg("my file.mp4")
                .arg("-codec:v")
                .arg("libx264")
                .to_amcp(V),
            r#"ADD 1-99 FILE "my file.mp4" -codec:v libx264"#
        );
        assert_eq!(Remove::index(1, 99).to_amcp(V), "REMOVE 1-99");
        assert_eq!(Remove::consumer(1, "DECKLINK 1").to_amcp(V), "REMOVE 1 DECKLINK 1");
    }

    #[test]
    fn print_log_set_lock() {
        assert_eq!(Print::new(1).to_amcp(V), "PRINT 1");
        assert_eq!(Print::new(1).name("still 1").to_amcp(V), r#"PRINT 1 "still 1""#);
        assert_eq!(SetLogLevel::new(LogLevel::Debug).to_amcp(V), "LOG LEVEL debug");
        assert_eq!(GetLogLevel.to_amcp(V), "LOG LEVEL");
        assert_eq!(
            GetLogLevel.parse_response(&response(201, &["INFO"])).unwrap(),
            LogLevel::Info
        );
        assert_eq!(
            LogCategory::new(LogCategoryKind::Calltrace, true).to_amcp(V),
            "LOG CATEGORY calltrace 1"
        );
        assert_eq!(Set::mode(1, "1080i5000").to_amcp(V), "SET 1 MODE 1080i5000");
        assert_eq!(
            Set::channel_layout(1, "stereo").to_amcp(V),
            "SET 1 CHANNEL_LAYOUT stereo"
        );
        assert_eq!(
            Lock::acquire(1, "my secret").to_amcp(V),
            r#"LOCK 1 ACQUIRE "my secret""#
        );
        assert_eq!(Lock::release(1).to_amcp(V), "LOCK 1 RELEASE");
        assert_eq!(Lock::clear(1, "phrase").to_amcp(V), r#"LOCK 1 CLEAR "phrase""#);
    }

    #[test]
    fn bare_commands() {
        assert_eq!(Fls.to_amcp(V), "FLS");
        assert_eq!(Tls::new().to_amcp(V), "TLS");
        assert_eq!(Tls::new().sub_directory("sub").to_amcp(V), r#"TLS "sub""#);
        assert_eq!(Diag.to_amcp(V), "DIAG");
        assert_eq!(GlInfo.to_amcp(V), "GL INFO");
        assert_eq!(GlGc.to_amcp(V), "GL GC");
        assert_eq!(Bye.to_amcp(V), "BYE");
        assert_eq!(Kill.to_amcp(V), "KILL");
        assert_eq!(Restart.to_amcp(V), "RESTART");
        assert_eq!(InfoConfig.to_amcp(V), "INFO CONFIG");
        assert_eq!(InfoPaths.to_amcp(V), "INFO PATHS");
        assert_eq!(InfoSystem.to_amcp(V), "INFO SYSTEM");
        assert_eq!(InfoServer.to_amcp(V), "INFO SERVER");
        assert_eq!(InfoQueues.to_amcp(V), "INFO QUEUES");
        assert_eq!(InfoThreads.to_amcp(V), "INFO THREADS");
        assert_eq!(
            InfoTemplate::new("my template").to_amcp(V),
            r#"INFO TEMPLATE "my template""#
        );
        assert_eq!(InfoDelay::channel(1).to_amcp(V), "INFO 1 DELAY");
        assert_eq!(InfoDelay::layer(1, 10).to_amcp(V), "INFO 1-10 DELAY");
    }

    #[test]
    fn paths() {
        let xml = "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<paths>\n   <media-path>media/</media-path>\n   \
                   <log-path>log/</log-path>\n   <data-path>data/</data-path>\n   \
                   <template-path>template/</template-path>\n   <initial-path>/opt/casparcg/</initial-path>\n</paths>";
        let paths = InfoPaths.parse_response(&response(201, &[xml])).unwrap();
        assert_eq!(paths.media.as_deref(), Some("media/"));
        assert_eq!(paths.log.as_deref(), Some("log/"));
        assert_eq!(paths.data.as_deref(), Some("data/"));
        assert_eq!(paths.template.as_deref(), Some("template/"));
        assert_eq!(paths.initial.as_deref(), Some("/opt/casparcg/"));
        assert!(InfoPaths.parse_response(&response(201, &["<other/>"])).is_err());
    }

    #[test]
    fn config() {
        let xml = r#"<?xml version="1.0" encoding="utf-8"?>
<configuration>
   <log-level>info</log-level>
   <paths>
      <media-path>media/</media-path>
      <log-path disable="false">log/</log-path>
      <data-path>data/</data-path>
      <template-path>template/</template-path>
   </paths>
   <lock-clear-phrase>secret</lock-clear-phrase>
   <channels>
      <channel>
         <video-mode>1080i5000</video-mode>
         <consumers>
            <decklink>
               <device>1</device>
               <embedded-audio>true</embedded-audio>
            </decklink>
            <system-audio/>
         </consumers>
         <producers>
            <producer id="10">AMB LOOP</producer>
         </producers>
      </channel>
      <channel>
         <video-mode>720p5000</video-mode>
         <consumers/>
      </channel>
   </channels>
   <controllers>
      <tcp>
         <port>5250</port>
         <protocol>AMCP</protocol>
      </tcp>
   </controllers>
   <amcp>
      <media-server>
         <host>localhost</host>
         <port>8000</port>
      </media-server>
   </amcp>
   <osc>
      <default-port>6250</default-port>
      <disable-send-to-amcp-clients>false</disable-send-to-amcp-clients>
      <predefined-clients>
         <predefined-client>
            <address>127.0.0.1</address>
            <port>5253</port>
         </predefined-client>
      </predefined-clients>
   </osc>
   <video-modes>
      <video-mode>
         <id>1920x1080p2997</id>
         <width>1920</width>
         <height>1080</height>
         <time-scale>30000</time-scale>
         <duration>1001</duration>
         <cadence>1602,1601,1602,1601,1602</cadence>
      </video-mode>
   </video-modes>
</configuration>"#;
        let config = InfoConfig.parse_response(&response(201, &[xml])).unwrap();
        assert_eq!(config.log_level, Some(LogLevel::Info));
        assert_eq!(config.media_path.as_deref(), Some("media/"));
        assert_eq!(config.lock_clear_phrase.as_deref(), Some("secret"));
        assert_eq!(config.channels.len(), 2);
        assert_eq!(config.channels[0].video_mode.as_deref(), Some("1080i5000"));
        assert_eq!(config.channels[0].consumers.len(), 2);
        assert_eq!(config.channels[0].consumers[0].kind, "decklink");
        assert_eq!(config.channels[0].consumers[0].number("device"), Some(1.0));
        assert_eq!(config.channels[0].consumers[0].flag("embedded-audio"), Some(true));
        assert_eq!(config.channels[0].consumers[1].kind, "system-audio");
        assert_eq!(config.channels[0].producers, vec![(10, "AMB LOOP".to_owned())]);
        assert!(config.channels[1].consumers.is_empty());
        assert_eq!(config.controllers, vec![(5250, "AMCP".to_owned())]);
        assert_eq!(config.media_server, Some(("localhost".to_owned(), 8000)));
        assert_eq!(config.osc_default_port, Some(6250));
        assert_eq!(config.osc_disable_send_to_amcp_clients, Some(false));
        assert_eq!(config.osc_predefined_clients, vec![("127.0.0.1".to_owned(), 5253)]);
        assert_eq!(config.video_modes[0].time_scale, Some(30000));
        assert_eq!(
            config.video_modes[0].cadence.as_deref(),
            Some("1602,1601,1602,1601,1602")
        );
        assert_eq!(config.xml, xml);
        assert!(InfoConfig.parse_response(&response(201, &["not xml"])).is_err());
    }
}
