//! Query commands and the others the core needs: `INFO`, `CINF`, `CLS`,
//! `VERSION`, `OSC SUBSCRIBE` and the custom command.

use super::info::{ChannelInfo, parse_channel_info};
use super::{Command, CustomParams, CustomValue, Line, channel_layer, quote};
use crate::protocol::RawResponse;
use crate::types::{Version, VersionInfo};

/// `VERSION`: the server version.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct GetVersion;

impl Command for GetVersion {
    type Output = VersionInfo;

    fn to_amcp(&self, _version: Version) -> String {
        "VERSION".to_owned()
    }

    fn parse_response(&self, response: &RawResponse) -> Result<VersionInfo, String> {
        let full = response
            .data
            .first()
            .ok_or("the response does not carry the version")?
            .trim()
            .to_owned();
        let detected = Version::detect(&full);
        Ok(VersionInfo {
            version: detected.unwrap_or(Version::DEFAULT),
            full_version: full,
            detected: detected.is_some(),
        })
    }
}

/// One line of the `INFO` response: a channel of the server.
#[derive(Debug, Clone, PartialEq)]
pub struct InfoEntry {
    /// Channel number, from 1.
    pub channel: u32,
    /// Name of the video format, for example `1080i5000`.
    pub format: String,
    /// The number in the format name divided by 100: 50 for `720p5000` and
    /// also for `1080i5000`, where it counts fields. `None` if the name has none.
    pub channel_rate: Option<f64>,
    /// Same as `channel_rate`. `casparcg-connection` gives both with the same value.
    pub frame_rate: Option<f64>,
    /// Whether the format is interlaced. `None` if the name does not say.
    pub interlaced: Option<bool>,
    /// Status reported by the server. CasparCG 2.5 always says `PLAYING`.
    pub status: String,
}

fn parse_info_entry(line: &str) -> Option<InfoEntry> {
    let mut words = line.split_whitespace();
    let channel = words.next()?.parse().ok()?;
    let format = words.next()?.to_owned();
    let status = words.collect::<Vec<_>>().join(" ");
    let (interlaced, rate) = format_rate(&format);
    Some(InfoEntry {
        channel,
        format,
        channel_rate: rate,
        frame_rate: rate,
        interlaced,
        status,
    })
}

/// Reads from a format name whether it is interlaced and its frame or field count.
fn format_rate(format: &str) -> (Option<bool>, Option<f64>) {
    match format.to_ascii_uppercase().as_str() {
        "PAL" => return (Some(true), Some(50.0)),
        "NTSC" => return (Some(true), Some(59.94)),
        _ => {}
    }
    // Shapes like `720p5000`, `1080i5994` or `dci1080p2400`: a letter `p` or `i`
    // followed only by digits up to the end.
    let Some(pos) = format.rfind(['p', 'i']) else {
        return (None, None);
    };
    let digits = &format[pos + 1..];
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return (None, None);
    }
    let interlaced = format.as_bytes()[pos] == b'i';
    (Some(interlaced), digits.parse::<f64>().ok().map(|n| n / 100.0))
}

/// `INFO`: lists the channels of the server.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Info;

impl Command for Info {
    type Output = Vec<InfoEntry>;

    fn to_amcp(&self, _version: Version) -> String {
        "INFO".to_owned()
    }

    fn parse_response(&self, response: &RawResponse) -> Result<Vec<InfoEntry>, String> {
        Ok(response.data.iter().filter_map(|line| parse_info_entry(line)).collect())
    }
}

/// `INFO <channel>`: state of a channel and all its layers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InfoChannel {
    pub channel: u16,
}

impl InfoChannel {
    pub fn new(channel: u16) -> Self {
        InfoChannel { channel }
    }
}

impl Command for InfoChannel {
    type Output = ChannelInfo;

    fn to_amcp(&self, _version: Version) -> String {
        format!("INFO {}", self.channel)
    }

    fn parse_response(&self, response: &RawResponse) -> Result<ChannelInfo, String> {
        parse_channel_info(response.data.first().ok_or("the response carries no data")?)
    }
}

/// `INFO <channel>-<layer>`: state of a layer.
///
/// CasparCG answers in the same shape as for the whole channel, limited to
/// that layer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InfoLayer {
    pub channel: u16,
    pub layer: u16,
}

impl InfoLayer {
    pub fn new(channel: u16, layer: u16) -> Self {
        InfoLayer { channel, layer }
    }
}

impl Command for InfoLayer {
    type Output = ChannelInfo;

    fn to_amcp(&self, _version: Version) -> String {
        format!("INFO {}", channel_layer(self.channel, self.layer))
    }

    fn parse_response(&self, response: &RawResponse) -> Result<ChannelInfo, String> {
        parse_channel_info(response.data.first().ok_or("the response carries no data")?)
    }
}

/// Type of a media file according to the media scanner.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ClipType {
    Movie,
    Still,
    Audio,
}

/// Modification date of a media file, as the scanner reports it: with no time zone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ClipDateTime {
    pub year: u16,
    pub month: u8,
    pub day: u8,
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
}

impl ClipDateTime {
    /// Reads the form `20230609071314`.
    pub fn parse(text: &str) -> Option<Self> {
        if text.len() != 14 || !text.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let num = |range: std::ops::Range<usize>| text[range].parse::<u16>().ok();
        let value = ClipDateTime {
            year: num(0..4)?,
            month: num(4..6)? as u8,
            day: num(6..8)? as u8,
            hour: num(8..10)? as u8,
            minute: num(10..12)? as u8,
            second: num(12..14)? as u8,
        };
        let valid = (1..=12).contains(&value.month)
            && (1..=31).contains(&value.day)
            && value.hour < 24
            && value.minute < 60
            && value.second < 61;
        valid.then_some(value)
    }
}

/// A file in the media folder, as reported by `CINF` and `CLS`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClipInfo {
    /// Name the clip is requested by, without extension.
    pub clip: String,
    pub kind: ClipType,
    /// File size in bytes.
    pub size: u64,
    pub datetime: Option<ClipDateTime>,
    /// Duration in frames. Zero for stills.
    pub frames: u64,
    /// Duration of one frame as a fraction of a second: `(1, 25)` for 25 frames
    /// per second. `None` if missing or `0/1`, as in stills.
    pub time_base: Option<(u32, u32)>,
}

impl ClipInfo {
    /// Frames per second.
    pub fn frame_rate(&self) -> Option<f64> {
        let (num, den) = self.time_base?;
        Some(f64::from(den) / f64::from(num))
    }

    /// Duration in seconds.
    pub fn duration_seconds(&self) -> Option<f64> {
        let (num, den) = self.time_base?;
        Some(self.frames as f64 * f64::from(num) / f64::from(den))
    }
}

fn parse_clip_info(line: &str) -> Option<ClipInfo> {
    // `"NAME"  MOVIE  size date frames 1/25`. The name may contain spaces.
    let rest = line.trim_start().strip_prefix('"')?;
    let end = rest.rfind('"')?;
    let clip = rest[..end].to_owned();
    let mut words = rest[end + 1..].split_whitespace();
    let kind = match words.next()?.to_ascii_uppercase().as_str() {
        "MOVIE" => ClipType::Movie,
        "STILL" => ClipType::Still,
        "AUDIO" => ClipType::Audio,
        _ => return None,
    };
    let size = words.next().and_then(|w| w.parse().ok()).unwrap_or(0);
    let datetime = words.next().and_then(ClipDateTime::parse);
    let frames = words.next().and_then(|w| w.parse().ok()).unwrap_or(0);
    let time_base = words.next().and_then(|w| {
        let (num, den) = w.split_once('/')?;
        let (num, den): (u32, u32) = (num.parse().ok()?, den.parse().ok()?);
        (num > 0 && den > 0).then_some((num, den))
    });
    Some(ClipInfo {
        clip,
        kind,
        size,
        datetime,
        frames,
        time_base,
    })
}

/// `CINF`: information about a media file.
///
/// CasparCG does not answer this by itself: it asks the media scanner. With
/// CasparCG 2.5.1 and scanner 1.4.0, a missing file answers `501`, the same
/// as when the scanner is not running.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cinf {
    pub clip: String,
}

impl Cinf {
    pub fn new(clip: impl Into<String>) -> Self {
        Cinf { clip: clip.into() }
    }
}

impl Command for Cinf {
    type Output = ClipInfo;

    fn to_amcp(&self, _version: Version) -> String {
        format!("CINF {}", quote(&self.clip))
    }

    fn parse_response(&self, response: &RawResponse) -> Result<ClipInfo, String> {
        let line = response.data.first().ok_or("the response carries no data")?;
        parse_clip_info(line).ok_or_else(|| format!("cannot understand the line `{line}`"))
    }
}

/// `CLS`: lists the media, of the whole folder or of a subfolder.
///
/// Like [`Cinf`], it depends on the media scanner.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Cls {
    pub sub_directory: Option<String>,
}

impl Cls {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn sub_directory(mut self, sub_directory: impl Into<String>) -> Self {
        self.sub_directory = Some(sub_directory.into());
        self
    }
}

impl Command for Cls {
    type Output = Vec<ClipInfo>;

    fn to_amcp(&self, _version: Version) -> String {
        match self.sub_directory.as_deref().filter(|dir| !dir.is_empty()) {
            Some(dir) => format!("CLS {}", quote(dir)),
            None => "CLS".to_owned(),
        }
    }

    fn parse_response(&self, response: &RawResponse) -> Result<Vec<ClipInfo>, String> {
        Ok(response.data.iter().filter_map(|line| parse_clip_info(line)).collect())
    }
}

/// `OSC SUBSCRIBE`: asks CasparCG to send its state over OSC to this client's
/// address, on the given UDP port. The subscription lasts as long as the AMCP
/// connection: after reconnecting it has to be requested again, which
/// [`Options::osc_subscribe`](crate::Options::osc_subscribe) does automatically.
///
/// Exists in CasparCG 2.5 and not in `casparcg-connection`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OscSubscribe {
    pub port: u16,
}

impl OscSubscribe {
    pub fn new(port: u16) -> Self {
        OscSubscribe { port }
    }
}

impl Command for OscSubscribe {
    type Output = ();

    fn to_amcp(&self, _version: Version) -> String {
        format!("OSC SUBSCRIBE {}", self.port)
    }

    fn parse_response(&self, _response: &RawResponse) -> Result<(), String> {
        Ok(())
    }
}

/// `OSC UNSUBSCRIBE`: ends a subscription made with [`OscSubscribe`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OscUnsubscribe {
    pub port: u16,
}

impl OscUnsubscribe {
    pub fn new(port: u16) -> Self {
        OscUnsubscribe { port }
    }
}

impl Command for OscUnsubscribe {
    type Output = ();

    fn to_amcp(&self, _version: Version) -> String {
        format!("OSC UNSUBSCRIBE {}", self.port)
    }

    fn parse_response(&self, _response: &RawResponse) -> Result<(), String> {
        Ok(())
    }
}

/// Custom command: sends the text as it is and returns the unparsed response.
/// It is the way out for what the library does not cover yet.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Custom {
    pub command: String,
    pub custom: CustomParams,
}

impl Custom {
    pub fn new(command: impl Into<String>) -> Self {
        Custom {
            command: command.into(),
            custom: CustomParams::default(),
        }
    }

    pub fn param(mut self, key: impl Into<String>, value: impl Into<CustomValue>) -> Self {
        self.custom.push(key, value);
        self
    }

    pub fn flag(mut self, key: impl Into<String>) -> Self {
        self.custom.push_flag(key);
        self
    }
}

impl Command for Custom {
    type Output = RawResponse;

    fn to_amcp(&self, _version: Version) -> String {
        let mut line = Line::new(self.command.trim());
        self.custom.write(&mut line);
        line.finish()
    }

    fn parse_response(&self, response: &RawResponse) -> Result<RawResponse, String> {
        Ok(response.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const V: Version = Version::V23;

    fn ok(code: u16, text: &str, data: &[&str]) -> RawResponse {
        RawResponse {
            req_id: None,
            code,
            text: text.into(),
            data: data.iter().map(|s| (*s).to_owned()).collect(),
        }
    }

    #[test]
    fn command_text() {
        assert_eq!(GetVersion.to_amcp(V), "VERSION");
        assert_eq!(Info.to_amcp(V), "INFO");
        assert_eq!(InfoChannel::new(1).to_amcp(V), "INFO 1");
        assert_eq!(InfoLayer::new(1, 10).to_amcp(V), "INFO 1-10");
        assert_eq!(Cinf::new("AMB").to_amcp(V), r#"CINF "AMB""#);
        assert_eq!(Cinf::new("with space").to_amcp(V), r#"CINF "with space""#);
        assert_eq!(Cls::new().to_amcp(V), "CLS");
        assert_eq!(Cls::new().sub_directory("02 SPOTS").to_amcp(V), r#"CLS "02 SPOTS""#);
        assert_eq!(OscSubscribe::new(6251).to_amcp(V), "OSC SUBSCRIBE 6251");
        assert_eq!(OscUnsubscribe::new(6251).to_amcp(V), "OSC UNSUBSCRIBE 6251");
    }

    #[test]
    fn custom_command_original() {
        let cmd = Custom::new("MYCOMMAND")
            .param("channel", 1)
            .param("layer", 10)
            .param("name", "test")
            .param("enabled", true)
            .flag("loop")
            .flag("optional");
        assert_eq!(
            cmd.to_amcp(V),
            r#"MYCOMMAND channel 1 layer 10 name "test" enabled true loop optional"#
        );
        assert_eq!(
            Custom::new("MIXER 1-10 VOLUME 0.5 25").to_amcp(V),
            "MIXER 1-10 VOLUME 0.5 25"
        );
    }

    #[test]
    fn version() {
        let info = GetVersion
            .parse_response(&ok(201, "VERSION OK", &["2.5.1 N/A Stable"]))
            .unwrap();
        assert_eq!(
            info,
            VersionInfo {
                version: Version::V23,
                full_version: "2.5.1 N/A Stable".into(),
                detected: true
            }
        );
        let info = GetVersion
            .parse_response(&ok(201, "VERSION OK", &["2.1.0.f207a33 STABLE"]))
            .unwrap();
        assert_eq!(info.version, Version::V21);
        let info = GetVersion
            .parse_response(&ok(201, "VERSION OK", &["2.0.7.e9fc25a Stable"]))
            .unwrap();
        assert!(!info.detected);
        assert_eq!(info.version, Version::V23);
        assert!(GetVersion.parse_response(&ok(202, "VERSION OK", &[])).is_err());
    }

    #[test]
    fn info_original() {
        let got = Info
            .parse_response(&ok(200, "INFO OK", &["1 720p5000 PLAYING", "2 1080i5000 PLAYING"]))
            .unwrap();
        assert_eq!(
            got,
            vec![
                InfoEntry {
                    channel: 1,
                    format: "720p5000".into(),
                    channel_rate: Some(50.0),
                    frame_rate: Some(50.0),
                    interlaced: Some(false),
                    status: "PLAYING".into(),
                },
                InfoEntry {
                    channel: 2,
                    format: "1080i5000".into(),
                    channel_rate: Some(50.0),
                    frame_rate: Some(50.0),
                    interlaced: Some(true),
                    status: "PLAYING".into(),
                },
            ]
        );
    }

    #[test]
    fn info_with_formats_the_original_does_not_understand() {
        let got = Info
            .parse_response(&ok(
                200,
                "INFO OK",
                &[
                    "1 PAL PLAYING",
                    "10 1080p2997 PLAYING",
                    "11 dci1080p2400 PLAYING",
                    "12 NTSC PLAYING",
                    "x y z",
                ],
            ))
            .unwrap();
        assert_eq!(got.len(), 4);
        assert_eq!((got[0].interlaced, got[0].frame_rate), (Some(true), Some(50.0)));
        assert_eq!((got[1].channel, got[1].frame_rate), (10, Some(29.97)));
        assert_eq!((got[2].interlaced, got[2].frame_rate), (Some(false), Some(24.0)));
        assert_eq!(got[3].frame_rate, Some(59.94));
    }

    #[test]
    fn cinf_original() {
        let got = Cinf::new("AMB")
            .parse_response(&ok(201, "CINF OK", &[r#""AMB" MOVIE 1234 20230609070542 12 1/25"#]))
            .unwrap();
        assert_eq!(
            got,
            ClipInfo {
                clip: "AMB".into(),
                kind: ClipType::Movie,
                size: 1234,
                datetime: Some(ClipDateTime {
                    year: 2023,
                    month: 6,
                    day: 9,
                    hour: 7,
                    minute: 5,
                    second: 42
                }),
                frames: 12,
                time_base: Some((1, 25)),
            }
        );
        assert_eq!(got.frame_rate(), Some(25.0));
        assert_eq!(got.duration_seconds(), Some(0.48));
    }

    #[test]
    fn cls_original() {
        let got = Cls::new()
            .parse_response(&ok(
                200,
                "CLS OK",
                &[
                    r#""AMB" MOVIE 1234 20230609070542 19876 1/50"#,
                    r#""AMB2" MOVIE 2345 20230609070543 29876 1/60"#,
                ],
            ))
            .unwrap();
        assert_eq!(got.len(), 2);
        assert_eq!(
            (got[0].clip.as_str(), got[0].frames, got[0].frame_rate()),
            ("AMB", 19876, Some(50.0))
        );
        assert_eq!(
            (got[1].clip.as_str(), got[1].size, got[1].frame_rate()),
            ("AMB2", 2345, Some(60.0))
        );
    }

    #[test]
    fn cls_with_real_lines_from_casparcg_2_5_1() {
        // Copied from a CasparCG 2.5.1 with scanner 1.4.0: two spaces between fields.
        let got = Cls::new()
            .parse_response(&ok(
                200,
                "CLS OK",
                &[
                    r#""AMCP TEST 3S"  MOVIE  34483 20261223055213 75 1/25"#,
                    r#""AMCP_TEST_STILL"  STILL  4352 20261223055213 0 0/1"#,
                    r#""FOLDER/SEÑAL "ÑUBLE""  AUDIO  10 20261223055213 100 1001/30000"#,
                    "this is not a clip",
                ],
            ))
            .unwrap();
        assert_eq!(got.len(), 3);
        assert_eq!(got[0].clip, "AMCP TEST 3S");
        assert_eq!(got[0].duration_seconds(), Some(3.0));
        assert_eq!(
            (got[1].kind, got[1].frames, got[1].time_base),
            (ClipType::Still, 0, None)
        );
        assert_eq!(got[1].frame_rate(), None);
        assert_eq!(got[2].clip, r#"FOLDER/SEÑAL "ÑUBLE""#);
        assert!((got[2].frame_rate().unwrap() - 29.97).abs() < 0.001);
    }

    #[test]
    fn invalid_date_is_left_empty() {
        assert_eq!(ClipDateTime::parse("20231340000000"), None);
        assert_eq!(ClipDateTime::parse("2023"), None);
        assert_eq!(ClipDateTime::parse("N/A"), None);
    }
}
