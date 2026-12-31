//! Typed AMCP commands.
//!
//! Each command is a struct that knows two things: how it is written as AMCP
//! text and how its response is parsed. Neither needs the network, so both
//! are tested by comparing text.

mod cg;
mod data;
mod info;
mod mixer;
mod playback;
mod producer;
mod query;
mod system;

pub use cg::{CgAdd, CgClear, CgInfo, CgInvoke, CgNext, CgPlay, CgRemove, CgStop, CgUpdate};
pub use data::{
    DataList, DataRemove, DataRetrieve, DataStore, ThumbnailGenerate, ThumbnailGenerateAll, ThumbnailInfo,
    ThumbnailList, ThumbnailRetrieve,
};
pub use info::{ChannelInfo, LayerInfo, Node, ProducerInfo};
pub use mixer::{
    Anchor, BlendMode, ChannelGrid, Chroma, ClipRect, Crop, Fill, Levels, MixerAnchor, MixerBlend, MixerBrightness,
    MixerChroma, MixerClear, MixerClip, MixerCommit, MixerContrast, MixerCrop, MixerFill, MixerGet, MixerGrid,
    MixerInvert, MixerKeyer, MixerLevels, MixerMastervolume, MixerMipmap, MixerOpacity, MixerPerspective,
    MixerRotation, MixerSaturation, MixerStraightAlphaOutput, MixerTween, MixerValue, MixerVolume, Perspective,
};
pub use playback::{Call, Callbg, Clear, ClearAll, ClipOptions, Load, Loadbg, Pause, Play, Resume, Stop};
pub use producer::{
    LoadbgDecklink, LoadbgHtml, LoadbgRoute, PlayDecklink, PlayHtml, PlayRoute, ProducerOptions, RouteMode,
};
pub use query::{
    Cinf, ClipDateTime, ClipInfo, ClipType, Cls, Custom, GetVersion, Info, InfoChannel, InfoEntry, InfoLayer,
    OscSubscribe, OscUnsubscribe,
};
pub use system::{
    Add, Bye, ChannelConfig, ConfigInfo, ConsumerConfig, Diag, Fls, GetLogLevel, GlGc, GlInfo, InfoConfig, InfoDelay,
    InfoPaths, InfoQueues, InfoServer, InfoSystem, InfoTemplate, InfoThreads, Kill, Lock, LockAction, LogCategory,
    LogCategoryKind, LogLevel, PathsInfo, Print, Remove, Restart, Set, SetLogLevel, Swap, Tls, VideoModeConfig,
};

use crate::protocol::RawResponse;
use crate::types::Version;

/// An AMCP command.
pub trait Command {
    /// What the command returns when CasparCG answers successfully.
    type Output;

    /// The command text, without the `REQ` prefix or the line ending.
    ///
    /// `version` is the server family, for commands that are written
    /// differently depending on the version.
    fn to_amcp(&self, version: Version) -> String;

    /// Parses a successful response (code below 400).
    fn parse_response(&self, response: &RawResponse) -> Result<Self::Output, String>;
}

impl<C: Command + ?Sized> Command for &C {
    type Output = C::Output;

    fn to_amcp(&self, version: Version) -> String {
        (**self).to_amcp(version)
    }

    fn parse_response(&self, response: &RawResponse) -> Result<Self::Output, String> {
        (**self).parse_response(response)
    }
}

/// Value of an extra parameter.
#[derive(Debug, Clone, PartialEq)]
pub enum CustomValue {
    /// Just the name, with no value: `LOOP`.
    Flag,
    /// Text. Sent in quotes.
    Text(String),
    Int(i64),
    Float(f64),
    Bool(bool),
}

impl From<&str> for CustomValue {
    fn from(value: &str) -> Self {
        if value.is_empty() {
            CustomValue::Flag
        } else {
            CustomValue::Text(value.to_owned())
        }
    }
}
impl From<String> for CustomValue {
    fn from(value: String) -> Self {
        if value.is_empty() {
            CustomValue::Flag
        } else {
            CustomValue::Text(value)
        }
    }
}
impl From<i64> for CustomValue {
    fn from(value: i64) -> Self {
        CustomValue::Int(value)
    }
}
impl From<i32> for CustomValue {
    fn from(value: i32) -> Self {
        CustomValue::Int(value.into())
    }
}
impl From<u32> for CustomValue {
    fn from(value: u32) -> Self {
        CustomValue::Int(value.into())
    }
}
impl From<f64> for CustomValue {
    fn from(value: f64) -> Self {
        CustomValue::Float(value)
    }
}
impl From<bool> for CustomValue {
    fn from(value: bool) -> Self {
        CustomValue::Bool(value)
    }
}

/// Extra parameters appended to the end of a command, in the order they were
/// added. They cover what the library does not yet model with types.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CustomParams(Vec<(String, CustomValue)>);

impl CustomParams {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn push(&mut self, key: impl Into<String>, value: impl Into<CustomValue>) {
        self.0.push((key.into(), value.into()));
    }

    pub fn push_flag(&mut self, key: impl Into<String>) {
        self.0.push((key.into(), CustomValue::Flag));
    }

    pub(crate) fn write(&self, line: &mut Line) {
        for (key, value) in &self.0 {
            line.push(key);
            match value {
                CustomValue::Flag => {}
                CustomValue::Text(text) => line.push(quote(text)),
                CustomValue::Int(n) => line.push(n.to_string()),
                CustomValue::Float(n) => line.push(n.to_string()),
                CustomValue::Bool(b) => line.push(b.to_string()),
            }
        }
    }
}

/// Quotes a text so that CasparCG reads it as a single parameter.
///
/// CasparCG treats `\` as the start of an escape sequence and `"` as the end of
/// the text, so both are escaped. A line break is sent as `\n`.
/// `casparcg-connection` escapes nothing: there a path with `\` arrives altered.
pub fn quote(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('"');
    for c in value.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => {}
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Leaves a parameter as it is if CasparCG reads it as a single word, and
/// quotes it otherwise.
pub fn token(value: &str) -> String {
    let needs_quotes = value.is_empty()
        || value
            .chars()
            .any(|c| c.is_whitespace() || matches!(c, '"' | '\\' | '(' | ')'));
    if needs_quotes { quote(value) } else { value.to_owned() }
}

/// Builds the text of a command by joining parts with a space.
pub(crate) struct Line(String);

impl Line {
    pub(crate) fn new(command: &str) -> Self {
        Line(command.to_owned())
    }

    /// Adds a part. Empty parts are skipped.
    pub(crate) fn push(&mut self, part: impl AsRef<str>) {
        let part = part.as_ref();
        if part.is_empty() {
            return;
        }
        if !self.0.is_empty() {
            self.0.push(' ');
        }
        self.0.push_str(part);
    }

    pub(crate) fn finish(self) -> String {
        self.0
    }
}

pub(crate) fn channel_layer(channel: u16, layer: u16) -> String {
    format!("{channel}-{layer}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quotes_and_escapes() {
        assert_eq!(quote("AMB"), "\"AMB\"");
        assert_eq!(quote("with space"), "\"with space\"");
        assert_eq!(quote(r"carpeta\clip"), r#""carpeta\\clip""#);
        assert_eq!(quote(r#"says "hello""#), r#""says \"hello\"""#);
        assert_eq!(quote("two\r\nlines"), r#""two\nlines""#);
        assert_eq!(quote(""), "\"\"");
    }

    #[test]
    fn word_or_quotes() {
        assert_eq!(token("SEEK"), "SEEK");
        assert_eq!(token("50"), "50");
        assert_eq!(token("two words"), "\"two words\"");
        assert_eq!(token(""), "\"\"");
        assert_eq!(token("a(b)"), "\"a(b)\"");
    }
}
