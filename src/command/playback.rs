//! Playback commands: load, play, pause, stop and clear.

use super::{Command, CustomParams, CustomValue, Line, channel_layer, quote, token};
use crate::protocol::RawResponse;
use crate::types::{ScaleMode, Transition, Version};

/// Options shared by `PLAY`, `LOADBG` and `LOAD`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ClipOptions {
    /// Clip name, relative to the media folder and without extension.
    pub clip: Option<String>,
    /// Repeat when it ends (`LOOP`).
    pub looping: bool,
    /// Frame where the clip starts, also when looping (`IN`).
    pub in_point: Option<u32>,
    /// Frame to start from this time (`SEEK`).
    pub seek: Option<u32>,
    /// Number of frames to play (`LENGTH`).
    pub length: Option<u32>,
    /// Last frame (`OUT`). Exists in CasparCG 2.5 and not in `casparcg-connection`.
    pub out_point: Option<u32>,
    /// Value of `SEEKABLE`. Exists in CasparCG 2.5 and not in `casparcg-connection`.
    /// The server takes a number and defaults to 2.
    pub seekable: Option<u8>,
    /// If the file does not exist, leave the layer black instead of what was there
    /// (`CLEAR_ON_404`). The command still answers 404.
    pub clear_on_404: bool,
    /// FFmpeg video filter. Sent as `VF`, and as `FILTER` on 2.1.
    pub v_filter: Option<String>,
    /// FFmpeg audio filter (`AF`). Does not exist on 2.1.
    pub a_filter: Option<String>,
    /// Audio channel layout (`CHANNEL_LAYOUT`). 2.1 only.
    pub channel_layout: Option<String>,
    /// Fit to the channel size (`SCALE_MODE`). Since 2.5.0.
    pub scale_mode: Option<ScaleMode>,
    pub transition: Option<Transition>,
    /// Extra parameters, at the end of the command.
    pub custom: CustomParams,
}

impl ClipOptions {
    fn write_clip(&self, line: &mut Line) {
        if let Some(clip) = self.clip.as_deref().filter(|clip| !clip.is_empty()) {
            line.push(quote(clip));
        }
        if self.looping {
            line.push("LOOP");
        }
        if let Some(n) = self.in_point {
            line.push(format!("IN {n}"));
        }
        if let Some(n) = self.seek {
            line.push(format!("SEEK {n}"));
        }
        if let Some(n) = self.length {
            line.push(format!("LENGTH {n}"));
        }
        if let Some(n) = self.out_point {
            line.push(format!("OUT {n}"));
        }
        if let Some(n) = self.seekable {
            line.push(format!("SEEKABLE {n}"));
        }
        if self.clear_on_404 {
            line.push("CLEAR_ON_404");
        }
    }

    fn write_producer(&self, line: &mut Line, version: Version) {
        if version <= Version::V21 {
            // On 2.1 the values go unquoted, as in `casparcg-connection`.
            if let Some(filter) = self.v_filter.as_deref().filter(|f| !f.is_empty()) {
                line.push(format!("FILTER {filter}"));
            }
            if let Some(layout) = self.channel_layout.as_deref().filter(|l| !l.is_empty()) {
                line.push(format!("CHANNEL_LAYOUT {layout}"));
            }
            return;
        }
        if let Some(filter) = self.v_filter.as_deref().filter(|f| !f.is_empty()) {
            line.push(format!("VF {}", quote(filter)));
        }
        if let Some(filter) = self.a_filter.as_deref().filter(|f| !f.is_empty()) {
            line.push(format!("AF {}", quote(filter)));
        }
        if let Some(mode) = self.scale_mode {
            line.push(format!("SCALE_MODE {mode}"));
        }
    }

    fn write_tail(&self, line: &mut Line) {
        if let Some(transition) = &self.transition {
            line.push(transition_text(transition));
        }
        self.custom.write(line);
    }
}

pub(super) fn transition_text(transition: &Transition) -> String {
    match transition {
        Transition::Basic {
            kind,
            duration,
            tween,
            direction,
        } => {
            let mut line = Line::new(kind.as_str());
            line.push(duration.to_string());
            if let Some(tween) = tween {
                line.push(tween.as_str());
            }
            if let Some(direction) = direction {
                line.push(direction.as_str());
            }
            line.finish()
        }
        Transition::Sting(sting) => {
            let mut args = Line::new("");
            args.push(format!("MASK={}", token(&sting.mask_file)));
            if let Some(overlay) = &sting.overlay_file {
                args.push(format!("OVERLAY={}", token(overlay)));
            }
            if let Some(n) = sting.delay {
                args.push(format!("TRIGGER_POINT={n}"));
            }
            if let Some(n) = sting.audio_fade_start {
                args.push(format!("AUDIO_FADE_START={n}"));
            }
            if let Some(n) = sting.audio_fade_duration {
                args.push(format!("AUDIO_FADE_DURATION={n}"));
            }
            format!("STING ({})", args.finish())
        }
    }
}

pub(super) fn no_data(_: &RawResponse) -> Result<(), String> {
    Ok(())
}

macro_rules! clip_builders {
    ($name:ident) => {
        impl $name {
            /// Clip name, relative to the media folder and without extension.
            pub fn clip(mut self, clip: impl Into<String>) -> Self {
                self.options.clip = Some(clip.into());
                self
            }
            pub fn looping(mut self, looping: bool) -> Self {
                self.options.looping = looping;
                self
            }
            pub fn in_point(mut self, frame: u32) -> Self {
                self.options.in_point = Some(frame);
                self
            }
            pub fn seek(mut self, frame: u32) -> Self {
                self.options.seek = Some(frame);
                self
            }
            pub fn length(mut self, frames: u32) -> Self {
                self.options.length = Some(frames);
                self
            }
            pub fn out_point(mut self, frame: u32) -> Self {
                self.options.out_point = Some(frame);
                self
            }
            pub fn seekable(mut self, value: u8) -> Self {
                self.options.seekable = Some(value);
                self
            }
            pub fn clear_on_404(mut self, clear: bool) -> Self {
                self.options.clear_on_404 = clear;
                self
            }
            pub fn v_filter(mut self, filter: impl Into<String>) -> Self {
                self.options.v_filter = Some(filter.into());
                self
            }
            pub fn a_filter(mut self, filter: impl Into<String>) -> Self {
                self.options.a_filter = Some(filter.into());
                self
            }
            pub fn channel_layout(mut self, layout: impl Into<String>) -> Self {
                self.options.channel_layout = Some(layout.into());
                self
            }
            pub fn scale_mode(mut self, mode: ScaleMode) -> Self {
                self.options.scale_mode = Some(mode);
                self
            }
            pub fn transition(mut self, transition: Transition) -> Self {
                self.options.transition = Some(transition);
                self
            }
            /// Adds an extra parameter at the end of the command.
            pub fn param(mut self, key: impl Into<String>, value: impl Into<CustomValue>) -> Self {
                self.options.custom.push(key, value);
                self
            }
            /// Adds an extra parameter with no value.
            pub fn flag(mut self, key: impl Into<String>) -> Self {
                self.options.custom.push_flag(key);
                self
            }
        }
    };
}

/// `PLAY`: plays a clip on a layer. With no clip, it takes to air whatever was
/// loaded in the background with [`Loadbg`].
#[derive(Debug, Clone, PartialEq)]
pub struct Play {
    pub channel: u16,
    pub layer: u16,
    pub options: ClipOptions,
}

impl Play {
    pub fn new(channel: u16, layer: u16) -> Self {
        Play {
            channel,
            layer,
            options: ClipOptions::default(),
        }
    }
}
clip_builders!(Play);

impl Command for Play {
    type Output = ();

    fn to_amcp(&self, version: Version) -> String {
        let mut line = Line::new("PLAY");
        line.push(channel_layer(self.channel, self.layer));
        self.options.write_clip(&mut line);
        self.options.write_producer(&mut line, version);
        self.options.write_tail(&mut line);
        line.finish()
    }

    fn parse_response(&self, response: &RawResponse) -> Result<(), String> {
        no_data(response)
    }
}

/// `LOADBG`: loads a clip in the background, behind the one on air.
#[derive(Debug, Clone, PartialEq)]
pub struct Loadbg {
    pub channel: u16,
    pub layer: u16,
    /// Take to air by itself when the current clip ends (`AUTO`).
    pub auto: bool,
    pub options: ClipOptions,
}

impl Loadbg {
    pub fn new(channel: u16, layer: u16, clip: impl Into<String>) -> Self {
        Loadbg {
            channel,
            layer,
            auto: false,
            options: ClipOptions {
                clip: Some(clip.into()),
                ..ClipOptions::default()
            },
        }
    }

    /// Take to air by itself when the current clip ends.
    pub fn auto(mut self, auto: bool) -> Self {
        self.auto = auto;
        self
    }
}
clip_builders!(Loadbg);

impl Command for Loadbg {
    type Output = ();

    fn to_amcp(&self, version: Version) -> String {
        let mut line = Line::new("LOADBG");
        line.push(channel_layer(self.channel, self.layer));
        self.options.write_clip(&mut line);
        if self.auto {
            line.push("AUTO");
        }
        self.options.write_producer(&mut line, version);
        self.options.write_tail(&mut line);
        line.finish()
    }

    fn parse_response(&self, response: &RawResponse) -> Result<(), String> {
        no_data(response)
    }
}

/// `LOAD`: loads a clip and leaves it paused on its first frame.
#[derive(Debug, Clone, PartialEq)]
pub struct Load {
    pub channel: u16,
    pub layer: u16,
    pub options: ClipOptions,
}

impl Load {
    pub fn new(channel: u16, layer: u16) -> Self {
        Load {
            channel,
            layer,
            options: ClipOptions::default(),
        }
    }
}
clip_builders!(Load);

impl Command for Load {
    type Output = ();

    fn to_amcp(&self, version: Version) -> String {
        let mut line = Line::new("LOAD");
        line.push(channel_layer(self.channel, self.layer));
        self.options.write_clip(&mut line);
        self.options.write_producer(&mut line, version);
        self.options.write_tail(&mut line);
        line.finish()
    }

    fn parse_response(&self, response: &RawResponse) -> Result<(), String> {
        no_data(response)
    }
}

macro_rules! layer_command {
    ($(#[$meta:meta])* $name:ident, $verb:literal) => {
        $(#[$meta])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub struct $name {
            pub channel: u16,
            pub layer: u16,
        }

        impl $name {
            pub fn new(channel: u16, layer: u16) -> Self {
                $name { channel, layer }
            }
        }

        impl Command for $name {
            type Output = ();

            fn to_amcp(&self, _version: Version) -> String {
                format!(concat!($verb, " {}"), channel_layer(self.channel, self.layer))
            }

            fn parse_response(&self, response: &RawResponse) -> Result<(), String> {
                no_data(response)
            }
        }
    };
}

layer_command!(
    /// `PAUSE`: freezes the layer on the current frame.
    Pause,
    "PAUSE"
);
layer_command!(
    /// `RESUME`: continues a paused layer.
    Resume,
    "RESUME"
);
layer_command!(
    /// `STOP`: takes off air what is on the layer. What is loaded in the background is kept.
    Stop,
    "STOP"
);

/// `CLEAR`: empties a layer, or the whole channel if no layer is given.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Clear {
    pub channel: u16,
    pub layer: Option<u16>,
}

impl Clear {
    pub fn channel(channel: u16) -> Self {
        Clear { channel, layer: None }
    }

    pub fn layer(channel: u16, layer: u16) -> Self {
        Clear {
            channel,
            layer: Some(layer),
        }
    }
}

impl Command for Clear {
    type Output = ();

    fn to_amcp(&self, _version: Version) -> String {
        match self.layer {
            Some(layer) => format!("CLEAR {}", channel_layer(self.channel, layer)),
            None => format!("CLEAR {}", self.channel),
        }
    }

    fn parse_response(&self, response: &RawResponse) -> Result<(), String> {
        no_data(response)
    }
}

/// `CALL`: calls a function of the clip on air, for example `SEEK 50`
/// or `LOOP 1`. If the function returns a value, it is the result of the command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Call {
    pub channel: u16,
    pub layer: u16,
    pub function: String,
    pub args: Vec<String>,
}

impl Call {
    pub fn new(channel: u16, layer: u16, function: impl Into<String>) -> Self {
        Call {
            channel,
            layer,
            function: function.into(),
            args: Vec::new(),
        }
    }

    pub fn arg(mut self, value: impl ToString) -> Self {
        self.args.push(value.to_string());
        self
    }
}

impl Command for Call {
    type Output = Option<String>;

    fn to_amcp(&self, _version: Version) -> String {
        let mut line = Line::new("CALL");
        line.push(channel_layer(self.channel, self.layer));
        line.push(token(&self.function));
        for arg in &self.args {
            line.push(token(arg));
        }
        line.finish()
    }

    fn parse_response(&self, response: &RawResponse) -> Result<Option<String>, String> {
        Ok(response.data.first().cloned())
    }
}

/// `CALLBG`: like [`Call`], for the clip loaded in the background.
///
/// Exists in CasparCG 2.5 and not in `casparcg-connection`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Callbg {
    pub channel: u16,
    pub layer: u16,
    pub function: String,
    pub args: Vec<String>,
}

impl Callbg {
    pub fn new(channel: u16, layer: u16, function: impl Into<String>) -> Self {
        Callbg {
            channel,
            layer,
            function: function.into(),
            args: Vec::new(),
        }
    }

    pub fn arg(mut self, value: impl ToString) -> Self {
        self.args.push(value.to_string());
        self
    }
}

impl Command for Callbg {
    type Output = Option<String>;

    fn to_amcp(&self, _version: Version) -> String {
        let mut line = Line::new("CALLBG");
        line.push(channel_layer(self.channel, self.layer));
        line.push(token(&self.function));
        for arg in &self.args {
            line.push(token(arg));
        }
        line.finish()
    }

    fn parse_response(&self, response: &RawResponse) -> Result<Option<String>, String> {
        Ok(response.data.first().cloned())
    }
}

/// `CLEAR ALL`: empties every layer of every channel.
///
/// Exists in CasparCG 2.5 and not in `casparcg-connection`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ClearAll;

impl Command for ClearAll {
    type Output = ();

    fn to_amcp(&self, _version: Version) -> String {
        "CLEAR ALL".to_owned()
    }

    fn parse_response(&self, response: &RawResponse) -> Result<(), String> {
        no_data(response)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{Direction, Sting, TransitionType, Tween};

    const V: Version = Version::V23;

    // The cases marked "original" are the ones from the casparcg-connection 7.0.0 tests.

    #[test]
    fn play_original() {
        assert_eq!(Play::new(1, 10).clip("AMB").to_amcp(V), r#"PLAY 1-10 "AMB""#);
    }

    #[test]
    fn play_with_filters_original() {
        let cmd = Play::new(1, 10).clip("AMB").v_filter("A B C").a_filter("D E F");
        assert_eq!(cmd.to_amcp(V), r#"PLAY 1-10 "AMB" VF "A B C" AF "D E F""#);
    }

    #[test]
    fn play_with_transition_original() {
        let cmd = Play::new(1, 10).clip("AMB").transition(Transition::mix(10));
        assert_eq!(cmd.to_amcp(V), r#"PLAY 1-10 "AMB" MIX 10"#);
    }

    #[test]
    fn play_with_scale_mode_original() {
        for mode in ScaleMode::ALL {
            let cmd = Play::new(1, 10).clip("AMB").scale_mode(*mode);
            assert_eq!(cmd.to_amcp(V), format!(r#"PLAY 1-10 "AMB" SCALE_MODE {mode}"#));
        }
        let cmd = Play::new(1, 10)
            .clip("AMB")
            .v_filter("scale=1920:1080")
            .scale_mode(ScaleMode::Fit);
        assert_eq!(cmd.to_amcp(V), r#"PLAY 1-10 "AMB" VF "scale=1920:1080" SCALE_MODE FIT"#);
        let cmd = Play::new(1, 10)
            .clip("AMB")
            .v_filter("scale=1920:1080")
            .a_filter("volume=0.5")
            .scale_mode(ScaleMode::Fill);
        assert_eq!(
            cmd.to_amcp(V),
            r#"PLAY 1-10 "AMB" VF "scale=1920:1080" AF "volume=0.5" SCALE_MODE FILL"#
        );
    }

    #[test]
    fn play_with_extra_parameters_original() {
        let cmd = Play::new(1, 10)
            .clip("test")
            .flag("loop")
            .param("seek", 1000)
            .param("length", 5000)
            .param("note", "test clip")
            .flag("optional");
        assert_eq!(
            cmd.to_amcp(V),
            r#"PLAY 1-10 "test" loop seek 1000 length 5000 note "test clip" optional"#
        );
    }

    #[test]
    fn play_without_clip_takes_the_background_to_air() {
        assert_eq!(Play::new(1, 10).to_amcp(V), "PLAY 1-10");
        assert_eq!(Play::new(2, 0).clip("").to_amcp(V), "PLAY 2-0");
    }

    #[test]
    fn play_with_every_clip_option() {
        let cmd = Play::new(1, 10)
            .clip("folder/clip with space")
            .looping(true)
            .in_point(10)
            .seek(25)
            .length(100)
            .out_point(200)
            .seekable(1)
            .clear_on_404(true);
        assert_eq!(
            cmd.to_amcp(V),
            r#"PLAY 1-10 "folder/clip with space" LOOP IN 10 SEEK 25 LENGTH 100 OUT 200 SEEKABLE 1 CLEAR_ON_404"#
        );
    }

    #[test]
    fn the_clip_name_is_escaped() {
        assert_eq!(
            Play::new(1, 10).clip(r#"a\b "c""#).to_amcp(V),
            r#"PLAY 1-10 "a\\b \"c\"""#
        );
    }

    #[test]
    fn loadbg_with_auto_and_transition() {
        let cmd = Loadbg::new(1, 10, "AMB").auto(true).transition(
            Transition::new(TransitionType::Push, 25)
                .tween(Tween::InOutQuad)
                .direction(Direction::Left),
        );
        assert_eq!(cmd.to_amcp(V), r#"LOADBG 1-10 "AMB" AUTO PUSH 25 EASEINOUTQUAD LEFT"#);
    }

    #[test]
    fn loadbg_order_of_the_parts() {
        let cmd = Loadbg::new(1, 10, "AMB")
            .looping(true)
            .seek(5)
            .auto(true)
            .v_filter("yadif")
            .transition(Transition::mix(12))
            .flag("EXTRA");
        assert_eq!(
            cmd.to_amcp(V),
            r#"LOADBG 1-10 "AMB" LOOP SEEK 5 AUTO VF "yadif" MIX 12 EXTRA"#
        );
    }

    #[test]
    fn sting() {
        let cmd = Play::new(1, 10).clip("AMB").transition(Transition::Sting(Sting {
            mask_file: "mask".into(),
            overlay_file: Some("over lay".into()),
            delay: Some(10),
            audio_fade_start: Some(2),
            audio_fade_duration: Some(8),
        }));
        assert_eq!(
            cmd.to_amcp(V),
            r#"PLAY 1-10 "AMB" STING (MASK=mask OVERLAY="over lay" TRIGGER_POINT=10 AUDIO_FADE_START=2 AUDIO_FADE_DURATION=8)"#
        );
        let cmd = Play::new(1, 10).clip("AMB").transition(Transition::sting("mask"));
        assert_eq!(cmd.to_amcp(V), r#"PLAY 1-10 "AMB" STING (MASK=mask)"#);
    }

    #[test]
    fn load() {
        assert_eq!(
            Load::new(1, 10).clip("AMB").seek(50).to_amcp(V),
            r#"LOAD 1-10 "AMB" SEEK 50"#
        );
        assert_eq!(Load::new(1, 10).to_amcp(V), "LOAD 1-10");
    }

    #[test]
    fn version_2_1_uses_filter_and_channel_layout() {
        let cmd = Play::new(1, 10)
            .clip("AMB")
            .v_filter("yadif")
            .a_filter("volume=0.5")
            .channel_layout("stereo")
            .scale_mode(ScaleMode::Fit);
        assert_eq!(
            cmd.to_amcp(Version::V21),
            r#"PLAY 1-10 "AMB" FILTER yadif CHANNEL_LAYOUT stereo"#
        );
        assert_eq!(
            cmd.to_amcp(Version::V22),
            r#"PLAY 1-10 "AMB" VF "yadif" AF "volume=0.5" SCALE_MODE FIT"#
        );
        let cmd = Loadbg::new(1, 10, "AMB").auto(true).v_filter("yadif");
        assert_eq!(cmd.to_amcp(Version::V21), r#"LOADBG 1-10 "AMB" AUTO FILTER yadif"#);
    }

    #[test]
    fn layer_commands() {
        assert_eq!(Pause::new(1, 10).to_amcp(V), "PAUSE 1-10");
        assert_eq!(Resume::new(1, 10).to_amcp(V), "RESUME 1-10");
        assert_eq!(Stop::new(2, 20).to_amcp(V), "STOP 2-20");
    }

    #[test]
    fn clear() {
        assert_eq!(Clear::channel(1).to_amcp(V), "CLEAR 1");
        assert_eq!(Clear::layer(1, 10).to_amcp(V), "CLEAR 1-10");
        assert_eq!(Clear::layer(1, 0).to_amcp(V), "CLEAR 1-0");
    }

    #[test]
    fn call() {
        assert_eq!(Call::new(1, 10, "SEEK").arg(50).to_amcp(V), "CALL 1-10 SEEK 50");
        assert_eq!(Call::new(1, 10, "LOOP").to_amcp(V), "CALL 1-10 LOOP");
        assert_eq!(
            Call::new(1, 10, "FN").arg("two words").to_amcp(V),
            r#"CALL 1-10 FN "two words""#
        );
    }

    #[test]
    fn call_returns_the_data_if_there_is_any() {
        let with = RawResponse {
            req_id: None,
            code: 201,
            text: "CALL OK".into(),
            data: vec!["50".into()],
        };
        let without = RawResponse {
            req_id: None,
            code: 202,
            text: "CALL OK".into(),
            data: vec![],
        };
        let cmd = Call::new(1, 10, "SEEK").arg(50);
        assert_eq!(cmd.parse_response(&with), Ok(Some("50".into())));
        assert_eq!(cmd.parse_response(&without), Ok(None));
    }

    #[test]
    fn callbg_and_clear_all() {
        assert_eq!(Callbg::new(1, 10, "SEEK").arg(50).to_amcp(V), "CALLBG 1-10 SEEK 50");
        assert_eq!(ClearAll.to_amcp(V), "CLEAR ALL");
    }
}
