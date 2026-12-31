//! `MIXER` commands: how each layer is drawn and heard.
//!
//! Every setting has a command to change it and, through its `get` function,
//! a query that returns the current value:
//!
//! ```
//! use amcp_client::Tween;
//! use amcp_client::command::{Command, MixerOpacity};
//! # use amcp_client::Version;
//!
//! let fade = MixerOpacity::new(1, 10, 0.5).tween(25, Tween::InOutSine);
//! assert_eq!(fade.to_amcp(Version::V23), "MIXER 1-10 OPACITY 0.5 25 EASEINOUTSINE");
//!
//! let query = MixerOpacity::get(1, 10);
//! assert_eq!(query.to_amcp(Version::V23), "MIXER 1-10 OPACITY");
//! ```
//!
//! `casparcg-connection` only writes the changes, and it never sends `DEFER`
//! even though it accepts the option.

use std::fmt;
use std::marker::PhantomData;

use super::playback::no_data;
use super::{Command, CustomParams, CustomValue, Line, channel_layer};
use crate::protocol::RawResponse;
use crate::types::{Tween, Version};

/// A value a `MIXER` command writes and its query reads.
pub trait MixerValue: Sized {
    /// The value as it goes in the command.
    fn to_amcp(&self) -> String;

    /// Reads the value from the data line of the response.
    fn from_amcp(text: &str) -> Result<Self, String>;
}

fn numbers<const N: usize>(text: &str) -> Result<[f64; N], String> {
    let values: Vec<f64> = text
        .split_whitespace()
        .map(|part| part.parse::<f64>().map_err(|_| format!("`{part}` is not a number")))
        .collect::<Result<_, _>>()?;
    values
        .try_into()
        .map_err(|values: Vec<f64>| format!("expected {N} numbers and got {}", values.len()))
}

fn join(values: &[f64]) -> String {
    values.iter().map(f64::to_string).collect::<Vec<_>>().join(" ")
}

impl MixerValue for f64 {
    fn to_amcp(&self) -> String {
        self.to_string()
    }

    fn from_amcp(text: &str) -> Result<Self, String> {
        numbers::<1>(text).map(|[value]| value)
    }
}

impl MixerValue for bool {
    fn to_amcp(&self) -> String {
        if *self { "1" } else { "0" }.to_owned()
    }

    fn from_amcp(text: &str) -> Result<Self, String> {
        match text.trim() {
            "1" | "true" => Ok(true),
            "0" | "false" => Ok(false),
            other => Err(format!("`{other}` is not 0 or 1")),
        }
    }
}

macro_rules! blend_modes {
    ($($variant:ident => $text:literal,)+) => {
        /// How a layer is combined with the ones below it.
        ///
        /// CasparCG writes the names with an underscore (`SOFT_LIGHT`).
        /// `casparcg-connection` sends them with a space, which CasparCG reads as
        /// two parameters.
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum BlendMode { $($variant,)+ }

        impl BlendMode {
            /// All the variants.
            pub const ALL: &'static [BlendMode] = &[$(BlendMode::$variant,)+];

            /// The text sent in the command.
            pub fn as_str(&self) -> &'static str {
                match self { $(BlendMode::$variant => $text,)+ }
            }
        }
    };
}

blend_modes! {
    Normal => "NORMAL",
    Lighten => "LIGHTEN",
    Darken => "DARKEN",
    Multiply => "MULTIPLY",
    Average => "AVERAGE",
    Add => "ADD",
    Subtract => "SUBTRACT",
    Difference => "DIFFERENCE",
    Negation => "NEGATION",
    Exclusion => "EXCLUSION",
    Screen => "SCREEN",
    Overlay => "OVERLAY",
    SoftLight => "SOFT_LIGHT",
    HardLight => "HARD_LIGHT",
    ColorDodge => "COLOR_DODGE",
    ColorBurn => "COLOR_BURN",
    LinearDodge => "LINEAR_DODGE",
    LinearBurn => "LINEAR_BURN",
    LinearLight => "LINEAR_LIGHT",
    VividLight => "VIVID_LIGHT",
    PinLight => "PIN_LIGHT",
    HardMix => "HARD_MIX",
    Reflect => "REFLECT",
    Glow => "GLOW",
    Phoenix => "PHOENIX",
    Contrast => "CONTRAST",
    Saturation => "SATURATION",
    Color => "COLOR",
    Luminosity => "LUMINOSITY",
}

impl fmt::Display for BlendMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl MixerValue for BlendMode {
    fn to_amcp(&self) -> String {
        self.as_str().to_owned()
    }

    fn from_amcp(text: &str) -> Result<Self, String> {
        let wanted = text.trim().replace(' ', "_");
        BlendMode::ALL
            .iter()
            .copied()
            .find(|mode| mode.as_str().eq_ignore_ascii_case(&wanted))
            .ok_or_else(|| format!("unknown blend mode `{}`", text.trim()))
    }
}

/// Chroma key settings (`MIXER CHROMA`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Chroma {
    pub enable: bool,
    /// Hue of the color to remove, in degrees: 120 for green and 240 for blue.
    pub target_hue: f64,
    pub hue_width: f64,
    pub min_saturation: f64,
    pub min_brightness: f64,
    pub softness: f64,
    pub spill_suppress: f64,
    pub spill_suppress_saturation: f64,
    /// Show the mask instead of the picture.
    pub show_mask: bool,
}

impl Chroma {
    /// The key turned off.
    pub fn disabled() -> Self {
        Chroma {
            enable: false,
            target_hue: 0.0,
            hue_width: 0.0,
            min_saturation: 0.0,
            min_brightness: 0.0,
            softness: 0.0,
            spill_suppress: 0.0,
            spill_suppress_saturation: 0.0,
            show_mask: false,
        }
    }
}

impl MixerValue for Chroma {
    fn to_amcp(&self) -> String {
        if !self.enable {
            // With the key off CasparCG does not read the rest.
            return "0".to_owned();
        }
        // `casparcg-connection` writes the mask as `true` or `false`, which
        // CasparCG cannot read as a number.
        format!(
            "1 {} {}",
            join(&[
                self.target_hue,
                self.hue_width,
                self.min_saturation,
                self.min_brightness,
                self.softness,
                self.spill_suppress,
                self.spill_suppress_saturation,
            ]),
            self.show_mask.to_amcp()
        )
    }

    fn from_amcp(text: &str) -> Result<Self, String> {
        let [
            enable,
            target_hue,
            hue_width,
            min_saturation,
            min_brightness,
            softness,
            spill,
            spill_saturation,
            mask,
        ] = numbers::<9>(text)?;
        Ok(Chroma {
            enable: enable != 0.0,
            target_hue,
            hue_width,
            min_saturation,
            min_brightness,
            softness,
            spill_suppress: spill,
            spill_suppress_saturation: spill_saturation,
            show_mask: mask != 0.0,
        })
    }
}

macro_rules! number_group {
    ($(#[$meta:meta])* $name:ident { $($(#[$fmeta:meta])* $field:ident,)+ } $count:literal) => {
        $(#[$meta])*
        #[derive(Debug, Clone, Copy, PartialEq)]
        pub struct $name {
            $($(#[$fmeta])* pub $field: f64,)+
        }

        impl $name {
            #[allow(clippy::too_many_arguments)]
            pub fn new($($field: f64,)+) -> Self {
                $name { $($field,)+ }
            }
        }

        impl MixerValue for $name {
            fn to_amcp(&self) -> String {
                join(&[$(self.$field,)+])
            }

            fn from_amcp(text: &str) -> Result<Self, String> {
                let [$($field,)+] = numbers::<$count>(text)?;
                Ok($name { $($field,)+ })
            }
        }
    };
}

number_group!(
    /// Input and output levels (`MIXER LEVELS`). All between 0 and 1, except the gamma.
    Levels { min_input, max_input, gamma, min_output, max_output, } 5
);
number_group!(
    /// Position and scale of a layer (`MIXER FILL`). 1 is the size of the
    /// channel and `0 0` the top left corner.
    Fill { x, y, x_scale, y_scale, } 4
);
number_group!(
    /// The part of the channel where a layer is visible (`MIXER CLIP`).
    ClipRect { x, y, width, height, } 4
);
number_group!(
    /// The point of a layer that [`Fill`] places and that it rotates around
    /// (`MIXER ANCHOR`).
    Anchor { x, y, } 2
);
number_group!(
    /// What is cut from each edge of a layer (`MIXER CROP`). CasparCG takes the
    /// distance of each edge from the top left corner: `0 0 1 1` cuts nothing.
    Crop { left, top, right, bottom, } 4
);
number_group!(
    /// The four corners of a layer (`MIXER PERSPECTIVE`).
    Perspective {
        top_left_x, top_left_y, top_right_x, top_right_y,
        bottom_right_x, bottom_right_y, bottom_left_x, bottom_left_y,
    } 8
);

/// How long a change takes and with what curve.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MixerTween {
    /// Duration in frames.
    pub duration: u32,
    /// Animation curve. Without it CasparCG uses a linear one.
    pub tween: Option<Tween>,
}

fn write_tween(line: &mut Line, tween: Option<MixerTween>) {
    if let Some(tween) = tween {
        line.push(tween.duration.to_string());
        if let Some(curve) = tween.tween {
            line.push(curve.as_str());
        }
    }
}

/// Query of a `MIXER` setting: the same command with no value.
///
/// It is built with the `get` function of each command, for example
/// [`MixerOpacity::get`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MixerGet<T> {
    pub channel: u16,
    /// `None` for the settings that belong to the whole channel.
    pub layer: Option<u16>,
    keyword: &'static str,
    value: PhantomData<fn() -> T>,
}

impl<T> MixerGet<T> {
    fn new(channel: u16, layer: Option<u16>, keyword: &'static str) -> Self {
        MixerGet {
            channel,
            layer,
            keyword,
            value: PhantomData,
        }
    }
}

impl<T: MixerValue> Command for MixerGet<T> {
    type Output = T;

    fn to_amcp(&self, _version: Version) -> String {
        match self.layer {
            Some(layer) => format!("MIXER {} {}", channel_layer(self.channel, layer), self.keyword),
            None => format!("MIXER {} {}", self.channel, self.keyword),
        }
    }

    fn parse_response(&self, response: &RawResponse) -> Result<T, String> {
        T::from_amcp(response.data.first().ok_or("the response carries no data")?)
    }
}

macro_rules! custom_builders {
    () => {
        /// Adds an extra parameter at the end of the command.
        pub fn param(mut self, key: impl Into<String>, value: impl Into<CustomValue>) -> Self {
            self.custom.push(key, value);
            self
        }

        /// Adds an extra parameter with no value.
        pub fn flag(mut self, key: impl Into<String>) -> Self {
            self.custom.push_flag(key);
            self
        }
    };
}

macro_rules! tween_builders {
    (animated) => {
        /// Makes the change take `duration` frames, with the given curve.
        pub fn tween(mut self, duration: u32, tween: Tween) -> Self {
            self.tween = Some(MixerTween {
                duration,
                tween: Some(tween),
            });
            self
        }

        /// Makes the change take `duration` frames, with a linear curve.
        pub fn duration(mut self, duration: u32) -> Self {
            self.tween = Some(MixerTween {
                duration,
                tween: None,
            });
            self
        }
    };
    (instant) => {};
}

macro_rules! layer_mixer {
    ($(#[$meta:meta])* $name:ident, $keyword:literal, $value:ty, $animated:tt) => {
        $(#[$meta])*
        #[derive(Debug, Clone, PartialEq)]
        pub struct $name {
            pub channel: u16,
            pub layer: u16,
            pub value: $value,
            /// Only for the settings that can be animated.
            pub tween: Option<MixerTween>,
            /// Hold the change until [`MixerCommit`] (`DEFER`).
            pub defer: bool,
            /// Extra parameters, before `DEFER`.
            pub custom: CustomParams,
        }

        impl $name {
            pub fn new(channel: u16, layer: u16, value: $value) -> Self {
                $name { channel, layer, value, tween: None, defer: false, custom: CustomParams::default() }
            }

            /// The query of the current value.
            pub fn get(channel: u16, layer: u16) -> MixerGet<$value> {
                MixerGet::new(channel, Some(layer), $keyword)
            }

            /// Holds the change until [`MixerCommit`], so that several changes
            /// are applied on the same frame.
            pub fn defer(mut self, defer: bool) -> Self {
                self.defer = defer;
                self
            }

            tween_builders!($animated);
            custom_builders!();
        }

        impl Command for $name {
            type Output = ();

            fn to_amcp(&self, _version: Version) -> String {
                let mut line = Line::new("MIXER");
                line.push(channel_layer(self.channel, self.layer));
                line.push($keyword);
                line.push(MixerValue::to_amcp(&self.value));
                write_tween(&mut line, self.tween);
                self.custom.write(&mut line);
                // CasparCG only reads `DEFER` as the last parameter.
                if self.defer {
                    line.push("DEFER");
                }
                line.finish()
            }

            fn parse_response(&self, response: &RawResponse) -> Result<(), String> {
                no_data(response)
            }
        }
    };
}

layer_mixer!(
    /// `MIXER KEYER`: uses the layer as the mask of the layer above it.
    MixerKeyer,
    "KEYER",
    bool,
    instant
);
layer_mixer!(
    /// `MIXER INVERT`: inverts the colors of the layer.
    MixerInvert,
    "INVERT",
    bool,
    instant
);
layer_mixer!(
    /// `MIXER CHROMA`: chroma key.
    MixerChroma,
    "CHROMA",
    Chroma,
    animated
);
layer_mixer!(
    /// `MIXER BLEND`: how the layer is combined with the ones below it.
    MixerBlend,
    "BLEND",
    BlendMode,
    instant
);
layer_mixer!(
    /// `MIXER OPACITY`: 0 is transparent and 1 is opaque.
    MixerOpacity,
    "OPACITY",
    f64,
    animated
);
layer_mixer!(
    /// `MIXER BRIGHTNESS`: 1 leaves the picture as it is.
    MixerBrightness,
    "BRIGHTNESS",
    f64,
    animated
);
layer_mixer!(
    /// `MIXER SATURATION`: 1 leaves the picture as it is and 0 is black and white.
    MixerSaturation,
    "SATURATION",
    f64,
    animated
);
layer_mixer!(
    /// `MIXER CONTRAST`: 1 leaves the picture as it is.
    MixerContrast,
    "CONTRAST",
    f64,
    animated
);
layer_mixer!(
    /// `MIXER LEVELS`: input and output levels.
    MixerLevels,
    "LEVELS",
    Levels,
    animated
);
layer_mixer!(
    /// `MIXER FILL`: position and scale of the layer.
    MixerFill,
    "FILL",
    Fill,
    animated
);
layer_mixer!(
    /// `MIXER CLIP`: the part of the channel where the layer is visible.
    MixerClip,
    "CLIP",
    ClipRect,
    animated
);
layer_mixer!(
    /// `MIXER ANCHOR`: the point of the layer that `FILL` places.
    MixerAnchor,
    "ANCHOR",
    Anchor,
    animated
);
layer_mixer!(
    /// `MIXER CROP`: cuts the edges of the layer.
    MixerCrop,
    "CROP",
    Crop,
    animated
);
layer_mixer!(
    /// `MIXER ROTATION`: rotates the layer, in degrees.
    MixerRotation,
    "ROTATION",
    f64,
    animated
);
layer_mixer!(
    /// `MIXER PERSPECTIVE`: moves the four corners of the layer.
    MixerPerspective,
    "PERSPECTIVE",
    Perspective,
    animated
);
layer_mixer!(
    /// `MIXER VOLUME`: volume of the layer. 1 leaves the sound as it is.
    MixerVolume,
    "VOLUME",
    f64,
    animated
);
layer_mixer!(
    /// `MIXER MIPMAP`: smoother scaling when a layer is made smaller.
    ///
    /// CasparCG 2.5 does not have it: it answers `400`. It is here for the
    /// versions that do.
    MixerMipmap,
    "MIPMAP",
    bool,
    instant
);

/// `MIXER MASTERVOLUME`: volume of the whole channel.
///
/// CasparCG 2.5 applies it at once: it takes no duration and no `DEFER`.
#[derive(Debug, Clone, PartialEq)]
pub struct MixerMastervolume {
    pub channel: u16,
    pub value: f64,
    pub custom: CustomParams,
}

impl MixerMastervolume {
    pub fn new(channel: u16, value: f64) -> Self {
        MixerMastervolume {
            channel,
            value,
            custom: CustomParams::default(),
        }
    }

    /// The query of the current value.
    pub fn get(channel: u16) -> MixerGet<f64> {
        MixerGet::new(channel, None, "MASTERVOLUME")
    }

    custom_builders!();
}

impl Command for MixerMastervolume {
    type Output = ();

    fn to_amcp(&self, _version: Version) -> String {
        let mut line = Line::new("MIXER");
        line.push(self.channel.to_string());
        line.push("MASTERVOLUME");
        line.push(self.value.to_string());
        self.custom.write(&mut line);
        line.finish()
    }

    fn parse_response(&self, response: &RawResponse) -> Result<(), String> {
        no_data(response)
    }
}

/// `MIXER STRAIGHT_ALPHA_OUTPUT`: sends the channel with straight alpha.
///
/// CasparCG 2.5 does not have it: it answers `400`. It is here for the
/// versions that do.
#[derive(Debug, Clone, PartialEq)]
pub struct MixerStraightAlphaOutput {
    pub channel: u16,
    pub value: bool,
    pub defer: bool,
    pub custom: CustomParams,
}

impl MixerStraightAlphaOutput {
    pub fn new(channel: u16, value: bool) -> Self {
        MixerStraightAlphaOutput {
            channel,
            value,
            defer: false,
            custom: CustomParams::default(),
        }
    }

    /// The query of the current value.
    pub fn get(channel: u16) -> MixerGet<bool> {
        MixerGet::new(channel, None, "STRAIGHT_ALPHA_OUTPUT")
    }

    pub fn defer(mut self, defer: bool) -> Self {
        self.defer = defer;
        self
    }

    custom_builders!();
}

impl Command for MixerStraightAlphaOutput {
    type Output = ();

    fn to_amcp(&self, _version: Version) -> String {
        let mut line = Line::new("MIXER");
        line.push(self.channel.to_string());
        line.push("STRAIGHT_ALPHA_OUTPUT");
        line.push(MixerValue::to_amcp(&self.value));
        self.custom.write(&mut line);
        if self.defer {
            line.push("DEFER");
        }
        line.finish()
    }

    fn parse_response(&self, response: &RawResponse) -> Result<(), String> {
        no_data(response)
    }
}

/// `MIXER GRID`: arranges the first layers of the channel in a grid of
/// `size` by `size`.
#[derive(Debug, Clone, PartialEq)]
pub struct MixerGrid {
    pub channel: u16,
    pub size: u32,
    pub tween: Option<MixerTween>,
    pub defer: bool,
    pub custom: CustomParams,
}

impl MixerGrid {
    pub fn new(channel: u16, size: u32) -> Self {
        MixerGrid {
            channel,
            size,
            tween: None,
            defer: false,
            custom: CustomParams::default(),
        }
    }

    pub fn defer(mut self, defer: bool) -> Self {
        self.defer = defer;
        self
    }

    tween_builders!(animated);
    custom_builders!();
}

impl Command for MixerGrid {
    type Output = ();

    fn to_amcp(&self, _version: Version) -> String {
        let mut line = Line::new("MIXER");
        line.push(self.channel.to_string());
        line.push("GRID");
        line.push(self.size.to_string());
        write_tween(&mut line, self.tween);
        self.custom.write(&mut line);
        if self.defer {
            line.push("DEFER");
        }
        line.finish()
    }

    fn parse_response(&self, response: &RawResponse) -> Result<(), String> {
        no_data(response)
    }
}

/// `MIXER COMMIT`: applies together the changes of the channel that were held
/// with `DEFER`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MixerCommit {
    pub channel: u16,
}

impl MixerCommit {
    pub fn new(channel: u16) -> Self {
        MixerCommit { channel }
    }
}

impl Command for MixerCommit {
    type Output = ();

    fn to_amcp(&self, _version: Version) -> String {
        format!("MIXER {} COMMIT", self.channel)
    }

    fn parse_response(&self, response: &RawResponse) -> Result<(), String> {
        no_data(response)
    }
}

/// `MIXER CLEAR`: returns a layer, or every layer of the channel, to its
/// default settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MixerClear {
    pub channel: u16,
    pub layer: Option<u16>,
}

impl MixerClear {
    pub fn channel(channel: u16) -> Self {
        MixerClear { channel, layer: None }
    }

    pub fn layer(channel: u16, layer: u16) -> Self {
        MixerClear {
            channel,
            layer: Some(layer),
        }
    }
}

impl Command for MixerClear {
    type Output = ();

    fn to_amcp(&self, _version: Version) -> String {
        match self.layer {
            Some(layer) => format!("MIXER {} CLEAR", channel_layer(self.channel, layer)),
            None => format!("MIXER {} CLEAR", self.channel),
        }
    }

    fn parse_response(&self, response: &RawResponse) -> Result<(), String> {
        no_data(response)
    }
}

/// `CHANNEL_GRID`: opens a window on the last channel that shows all the
/// other channels in a grid.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ChannelGrid;

impl Command for ChannelGrid {
    type Output = ();

    fn to_amcp(&self, _version: Version) -> String {
        "CHANNEL_GRID".to_owned()
    }

    fn parse_response(&self, response: &RawResponse) -> Result<(), String> {
        no_data(response)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const V: Version = Version::V23;

    fn data(line: &str) -> RawResponse {
        RawResponse {
            req_id: None,
            code: 201,
            text: "MIXER OK".into(),
            data: vec![line.into()],
        }
    }

    #[test]
    fn single_values_original() {
        assert_eq!(MixerOpacity::new(1, 10, 0.5).to_amcp(V), "MIXER 1-10 OPACITY 0.5");
        assert_eq!(MixerBrightness::new(1, 10, 1.0).to_amcp(V), "MIXER 1-10 BRIGHTNESS 1");
        assert_eq!(MixerSaturation::new(1, 10, 0.0).to_amcp(V), "MIXER 1-10 SATURATION 0");
        assert_eq!(MixerContrast::new(1, 10, 1.5).to_amcp(V), "MIXER 1-10 CONTRAST 1.5");
        assert_eq!(MixerRotation::new(1, 10, -45.0).to_amcp(V), "MIXER 1-10 ROTATION -45");
        assert_eq!(MixerVolume::new(1, 10, 0.25).to_amcp(V), "MIXER 1-10 VOLUME 0.25");
        assert_eq!(MixerKeyer::new(1, 10, true).to_amcp(V), "MIXER 1-10 KEYER 1");
        assert_eq!(MixerInvert::new(1, 10, false).to_amcp(V), "MIXER 1-10 INVERT 0");
        assert_eq!(MixerMipmap::new(1, 10, true).to_amcp(V), "MIXER 1-10 MIPMAP 1");
    }

    #[test]
    fn tween_and_defer() {
        assert_eq!(
            MixerOpacity::new(1, 10, 0.5).tween(25, Tween::InSine).to_amcp(V),
            "MIXER 1-10 OPACITY 0.5 25 EASEINSINE"
        );
        assert_eq!(
            MixerVolume::new(1, 10, 0.0).duration(50).to_amcp(V),
            "MIXER 1-10 VOLUME 0 50"
        );
        assert_eq!(
            MixerOpacity::new(1, 10, 1.0)
                .duration(25)
                .param("X", 1)
                .defer(true)
                .to_amcp(V),
            "MIXER 1-10 OPACITY 1 25 X 1 DEFER"
        );
    }

    #[test]
    fn groups_of_numbers() {
        assert_eq!(
            MixerFill::new(1, 10, Fill::new(0.25, 0.25, 0.5, 0.5))
                .duration(25)
                .to_amcp(V),
            "MIXER 1-10 FILL 0.25 0.25 0.5 0.5 25"
        );
        assert_eq!(
            MixerClip::new(1, 10, ClipRect::new(0.0, 0.0, 1.0, 0.5)).to_amcp(V),
            "MIXER 1-10 CLIP 0 0 1 0.5"
        );
        assert_eq!(
            MixerAnchor::new(1, 10, Anchor::new(0.5, 0.5)).to_amcp(V),
            "MIXER 1-10 ANCHOR 0.5 0.5"
        );
        assert_eq!(
            MixerCrop::new(1, 10, Crop::new(0.1, 0.1, 0.9, 0.9)).to_amcp(V),
            "MIXER 1-10 CROP 0.1 0.1 0.9 0.9"
        );
        assert_eq!(
            MixerLevels::new(1, 10, Levels::new(0.0, 1.0, 1.2, 0.0, 1.0)).to_amcp(V),
            "MIXER 1-10 LEVELS 0 1 1.2 0 1"
        );
        assert_eq!(
            MixerPerspective::new(1, 10, Perspective::new(0.0, 0.0, 1.0, 0.0, 1.0, 1.0, 0.0, 1.0)).to_amcp(V),
            "MIXER 1-10 PERSPECTIVE 0 0 1 0 1 1 0 1"
        );
    }

    #[test]
    fn chroma() {
        let key = Chroma {
            enable: true,
            target_hue: 120.0,
            hue_width: 0.1,
            min_saturation: 0.2,
            min_brightness: 0.3,
            softness: 0.1,
            spill_suppress: 0.1,
            spill_suppress_saturation: 0.7,
            show_mask: false,
        };
        assert_eq!(
            MixerChroma::new(1, 10, key).duration(10).to_amcp(V),
            "MIXER 1-10 CHROMA 1 120 0.1 0.2 0.3 0.1 0.1 0.7 0 10"
        );
        assert_eq!(
            MixerChroma::new(1, 10, Chroma::disabled()).to_amcp(V),
            "MIXER 1-10 CHROMA 0"
        );
        assert_eq!(
            MixerChroma::get(1, 10)
                .parse_response(&data(
                    "1 120.000000 0.100000 0.200000 0.300000 0.100000 0.100000 0.700000 0"
                ))
                .unwrap(),
            key
        );
    }

    #[test]
    fn blend_modes_use_underscores() {
        assert_eq!(
            MixerBlend::new(1, 10, BlendMode::SoftLight).to_amcp(V),
            "MIXER 1-10 BLEND SOFT_LIGHT"
        );
        assert_eq!(
            MixerBlend::new(1, 10, BlendMode::Screen).defer(true).to_amcp(V),
            "MIXER 1-10 BLEND SCREEN DEFER"
        );
        assert_eq!(
            MixerBlend::get(1, 10).parse_response(&data("soft_light")).unwrap(),
            BlendMode::SoftLight
        );
        assert!(MixerBlend::get(1, 10).parse_response(&data("nothing")).is_err());
        for mode in BlendMode::ALL {
            assert!(!mode.as_str().contains(' '));
        }
    }

    #[test]
    fn channel_settings() {
        assert_eq!(MixerMastervolume::new(1, 0.5).to_amcp(V), "MIXER 1 MASTERVOLUME 0.5");
        assert_eq!(
            MixerStraightAlphaOutput::new(1, true).to_amcp(V),
            "MIXER 1 STRAIGHT_ALPHA_OUTPUT 1"
        );
        assert_eq!(MixerGrid::new(1, 2).duration(25).to_amcp(V), "MIXER 1 GRID 2 25");
        assert_eq!(MixerCommit::new(1).to_amcp(V), "MIXER 1 COMMIT");
        assert_eq!(MixerClear::channel(1).to_amcp(V), "MIXER 1 CLEAR");
        assert_eq!(MixerClear::layer(1, 10).to_amcp(V), "MIXER 1-10 CLEAR");
        assert_eq!(ChannelGrid.to_amcp(V), "CHANNEL_GRID");
    }

    #[test]
    fn queries() {
        assert_eq!(MixerOpacity::get(1, 10).to_amcp(V), "MIXER 1-10 OPACITY");
        assert_eq!(MixerMastervolume::get(2).to_amcp(V), "MIXER 2 MASTERVOLUME");
        assert_eq!(MixerOpacity::get(1, 10).parse_response(&data("0.500000")).unwrap(), 0.5);
        assert!(MixerKeyer::get(1, 10).parse_response(&data("1")).unwrap());
        assert_eq!(
            MixerFill::get(1, 10)
                .parse_response(&data("0.250000 0.250000 0.500000 0.500000"))
                .unwrap(),
            Fill::new(0.25, 0.25, 0.5, 0.5)
        );
        assert!(MixerFill::get(1, 10).parse_response(&data("0.25 0.25")).is_err());
        assert!(MixerOpacity::get(1, 10).parse_response(&data("abc")).is_err());
    }
}
