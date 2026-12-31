//! `PLAY` and `LOADBG` for sources that are not files: a DeckLink input, a web
//! page and the output of another channel or layer.

use super::playback::{no_data, transition_text};
use super::{Command, CustomParams, CustomValue, Line, channel_layer, quote, token};
use crate::protocol::RawResponse;
use crate::types::{ScaleMode, Transition, Version};

/// Options shared by the sources of this module.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ProducerOptions {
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

impl ProducerOptions {
    fn write(&self, line: &mut Line, version: Version) {
        if version <= Version::V21 {
            if let Some(filter) = self.v_filter.as_deref().filter(|f| !f.is_empty()) {
                line.push(format!("FILTER {filter}"));
            }
            if let Some(layout) = self.channel_layout.as_deref().filter(|l| !l.is_empty()) {
                line.push(format!("CHANNEL_LAYOUT {layout}"));
            }
        } else {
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
        if let Some(transition) = &self.transition {
            line.push(transition_text(transition));
        }
        self.custom.write(line);
    }
}

/// How a route takes the picture of a layer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RouteMode {
    /// What is loaded in the background of the layer.
    Background,
    /// The background if there is one, and the foreground otherwise.
    Next,
}

impl RouteMode {
    pub fn as_str(&self) -> &'static str {
        match self {
            RouteMode::Background => "BACKGROUND",
            RouteMode::Next => "NEXT",
        }
    }
}

macro_rules! option_builders {
    ($name:ident) => {
        impl $name {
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

macro_rules! decklink_command {
    ($(#[$meta:meta])* $name:ident, $verb:literal, $auto:tt) => {
        $(#[$meta])*
        #[derive(Debug, Clone, PartialEq)]
        pub struct $name {
            pub channel: u16,
            pub layer: u16,
            /// DeckLink device number, from 1.
            pub device: u16,
            /// Video format of the input, for example `1080i5000` (`FORMAT`).
            pub format: Option<String>,
            /// Take to air by itself when the current clip ends (`AUTO`). Only for `LOADBG`.
            pub auto: bool,
            pub options: ProducerOptions,
        }

        impl $name {
            pub fn new(channel: u16, layer: u16, device: u16) -> Self {
                $name { channel, layer, device, format: None, auto: false, options: ProducerOptions::default() }
            }

            /// Video format of the input, for example `1080i5000`.
            pub fn format(mut self, format: impl Into<String>) -> Self {
                self.format = Some(format.into());
                self
            }

            auto_builder!($auto);
        }
        option_builders!($name);

        impl Command for $name {
            type Output = ();

            fn to_amcp(&self, version: Version) -> String {
                let mut line = Line::new($verb);
                line.push(channel_layer(self.channel, self.layer));
                line.push(format!("DECKLINK {}", self.device));
                if let Some(format) = self.format.as_deref().filter(|f| !f.is_empty()) {
                    line.push(format!("FORMAT {}", token(format)));
                }
                if self.auto {
                    line.push("AUTO");
                }
                self.options.write(&mut line, version);
                line.finish()
            }

            fn parse_response(&self, response: &RawResponse) -> Result<(), String> {
                no_data(response)
            }
        }
    };
}

macro_rules! auto_builder {
    (with_auto) => {
        /// Take to air by itself when the current clip ends.
        pub fn auto(mut self, auto: bool) -> Self {
            self.auto = auto;
            self
        }
    };
    (without_auto) => {};
}

decklink_command!(
    /// `PLAY ... DECKLINK`: puts a DeckLink input on air.
    PlayDecklink,
    "PLAY",
    without_auto
);
decklink_command!(
    /// `LOADBG ... DECKLINK`: loads a DeckLink input in the background.
    LoadbgDecklink,
    "LOADBG",
    with_auto
);

macro_rules! html_command {
    ($(#[$meta:meta])* $name:ident, $verb:literal, $auto:tt) => {
        $(#[$meta])*
        #[derive(Debug, Clone, PartialEq)]
        pub struct $name {
            pub channel: u16,
            pub layer: u16,
            /// Address of the page, or the name of an HTML template.
            pub url: String,
            /// Take to air by itself when the current clip ends (`AUTO`). Only for `LOADBG`.
            pub auto: bool,
            pub options: ProducerOptions,
        }

        impl $name {
            pub fn new(channel: u16, layer: u16, url: impl Into<String>) -> Self {
                $name { channel, layer, url: url.into(), auto: false, options: ProducerOptions::default() }
            }

            auto_builder!($auto);
        }
        option_builders!($name);

        impl Command for $name {
            type Output = ();

            fn to_amcp(&self, version: Version) -> String {
                let mut line = Line::new($verb);
                line.push(channel_layer(self.channel, self.layer));
                // `casparcg-connection` sends the address unquoted, so one with
                // a space is cut. Here it always goes quoted.
                line.push(format!("[HTML] {}", quote(&self.url)));
                if self.auto {
                    line.push("AUTO");
                }
                self.options.write(&mut line, version);
                line.finish()
            }

            fn parse_response(&self, response: &RawResponse) -> Result<(), String> {
                no_data(response)
            }
        }
    };
}

html_command!(
    /// `PLAY ... [HTML]`: puts a web page on air.
    PlayHtml,
    "PLAY",
    without_auto
);
html_command!(
    /// `LOADBG ... [HTML]`: loads a web page in the background.
    LoadbgHtml,
    "LOADBG",
    with_auto
);

macro_rules! route_command {
    ($(#[$meta:meta])* $name:ident, $verb:literal, $auto:tt) => {
        $(#[$meta])*
        #[derive(Debug, Clone, PartialEq)]
        pub struct $name {
            pub channel: u16,
            pub layer: u16,
            /// Channel the picture is taken from.
            pub source_channel: u16,
            /// Layer the picture is taken from. Without it, the whole channel.
            pub source_layer: Option<u16>,
            /// What to take from the layer. Only with a source layer.
            pub mode: Option<RouteMode>,
            /// Frames of delay (`BUFFER`).
            pub frames_delay: Option<u32>,
            /// Take to air by itself when the current clip ends (`AUTO`). Only for `LOADBG`.
            pub auto: bool,
            pub options: ProducerOptions,
        }

        impl $name {
            /// Takes the picture of a whole channel.
            pub fn channel(channel: u16, layer: u16, source_channel: u16) -> Self {
                $name {
                    channel,
                    layer,
                    source_channel,
                    source_layer: None,
                    mode: None,
                    frames_delay: None,
                    auto: false,
                    options: ProducerOptions::default(),
                }
            }

            /// Takes the picture of one layer of a channel.
            pub fn layer(channel: u16, layer: u16, source_channel: u16, source_layer: u16) -> Self {
                $name { source_layer: Some(source_layer), ..Self::channel(channel, layer, source_channel) }
            }

            pub fn mode(mut self, mode: RouteMode) -> Self {
                self.mode = Some(mode);
                self
            }

            pub fn frames_delay(mut self, frames: u32) -> Self {
                self.frames_delay = Some(frames);
                self
            }

            auto_builder!($auto);
        }
        option_builders!($name);

        impl Command for $name {
            type Output = ();

            fn to_amcp(&self, version: Version) -> String {
                let mut line = Line::new($verb);
                line.push(channel_layer(self.channel, self.layer));
                line.push(match self.source_layer {
                    Some(layer) => format!("route://{}-{layer}", self.source_channel),
                    None => format!("route://{}", self.source_channel),
                });
                // `casparcg-connection` glues these two parameters to each other
                // and to the address, and CasparCG does not read them.
                if let Some(mode) = self.mode {
                    line.push(mode.as_str());
                }
                if let Some(frames) = self.frames_delay {
                    line.push(format!("BUFFER {frames}"));
                }
                if self.auto {
                    line.push("AUTO");
                }
                self.options.write(&mut line, version);
                line.finish()
            }

            fn parse_response(&self, response: &RawResponse) -> Result<(), String> {
                no_data(response)
            }
        }
    };
}

route_command!(
    /// `PLAY ... route://`: puts on air the picture of another channel or layer.
    PlayRoute,
    "PLAY",
    without_auto
);
route_command!(
    /// `LOADBG ... route://`: loads in the background the picture of another channel or layer.
    LoadbgRoute,
    "LOADBG",
    with_auto
);

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::Tween;

    const V: Version = Version::V23;

    #[test]
    fn decklink() {
        assert_eq!(PlayDecklink::new(1, 10, 2).to_amcp(V), "PLAY 1-10 DECKLINK 2");
        assert_eq!(
            PlayDecklink::new(1, 10, 2).format("1080i5000").to_amcp(V),
            "PLAY 1-10 DECKLINK 2 FORMAT 1080i5000"
        );
        assert_eq!(
            LoadbgDecklink::new(1, 10, 1)
                .auto(true)
                .v_filter("yadif")
                .transition(Transition::mix(25).tween(Tween::InSine))
                .to_amcp(V),
            r#"LOADBG 1-10 DECKLINK 1 AUTO VF "yadif" MIX 25 EASEINSINE"#
        );
        assert_eq!(
            PlayDecklink::new(1, 10, 1).v_filter("yadif").to_amcp(Version::V21),
            "PLAY 1-10 DECKLINK 1 FILTER yadif"
        );
    }

    #[test]
    fn html() {
        assert_eq!(
            PlayHtml::new(1, 10, "http://example.com/a b").to_amcp(V),
            r#"PLAY 1-10 [HTML] "http://example.com/a b""#
        );
        assert_eq!(
            LoadbgHtml::new(1, 10, "http://example.com")
                .transition(Transition::cut())
                .to_amcp(V),
            r#"LOADBG 1-10 [HTML] "http://example.com" CUT 0"#
        );
    }

    #[test]
    fn route() {
        assert_eq!(PlayRoute::channel(1, 10, 2).to_amcp(V), "PLAY 1-10 route://2");
        assert_eq!(PlayRoute::layer(1, 10, 2, 20).to_amcp(V), "PLAY 1-10 route://2-20");
        assert_eq!(
            LoadbgRoute::layer(1, 10, 2, 20)
                .mode(RouteMode::Background)
                .frames_delay(2)
                .to_amcp(V),
            "LOADBG 1-10 route://2-20 BACKGROUND BUFFER 2"
        );
        assert_eq!(
            PlayRoute::channel(1, 10, 2).param("X", 1).flag("Y").to_amcp(V),
            "PLAY 1-10 route://2 X 1 Y"
        );
    }
}
