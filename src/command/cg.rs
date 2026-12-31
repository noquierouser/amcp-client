//! `CG` commands: templates.
//!
//! A layer holds a template host with its own numbered layers; the default
//! one is 1. A template is added with [`CgAdd`] and then driven with the rest.

use super::playback::no_data;
use super::{Command, CustomParams, CustomValue, Line, channel_layer, quote};
use crate::protocol::RawResponse;
use crate::types::Version;

/// `CG ADD`: loads a template on a layer.
#[derive(Debug, Clone, PartialEq)]
pub struct CgAdd {
    pub channel: u16,
    pub layer: u16,
    /// Layer inside the template host. 1 unless changed.
    pub cg_layer: u16,
    /// Template name, relative to the template folder and without extension.
    pub template: String,
    /// Call `play()` in the template as soon as it loads.
    pub play_on_load: bool,
    /// Data for the template: JSON, XML, or the name of a data set stored
    /// with [`DataStore`](super::DataStore). CasparCG takes it as a stored
    /// name unless it starts with `{` or `<`.
    pub data: Option<String>,
    pub custom: CustomParams,
}

impl CgAdd {
    pub fn new(channel: u16, layer: u16, template: impl Into<String>) -> Self {
        CgAdd {
            channel,
            layer,
            cg_layer: 1,
            template: template.into(),
            play_on_load: false,
            data: None,
            custom: CustomParams::default(),
        }
    }

    pub fn cg_layer(mut self, cg_layer: u16) -> Self {
        self.cg_layer = cg_layer;
        self
    }

    pub fn play_on_load(mut self, play: bool) -> Self {
        self.play_on_load = play;
        self
    }

    /// Data for the template. It is quoted and escaped here: pass it as it is.
    pub fn data(mut self, data: impl Into<String>) -> Self {
        self.data = Some(data.into());
        self
    }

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
}

impl Command for CgAdd {
    type Output = ();

    fn to_amcp(&self, _version: Version) -> String {
        let mut line = Line::new("CG");
        line.push(channel_layer(self.channel, self.layer));
        line.push("ADD");
        line.push(self.cg_layer.to_string());
        line.push(quote(&self.template));
        line.push(if self.play_on_load { "1" } else { "0" });
        // `casparcg-connection` sends a text as it comes, so the caller has to
        // quote it. Here it is always quoted.
        if let Some(data) = self.data.as_deref().filter(|data| !data.is_empty()) {
            line.push(quote(data));
        }
        self.custom.write(&mut line);
        line.finish()
    }

    fn parse_response(&self, response: &RawResponse) -> Result<(), String> {
        no_data(response)
    }
}

macro_rules! cg_layer_command {
    ($(#[$meta:meta])* $name:ident, $verb:literal) => {
        $(#[$meta])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub struct $name {
            pub channel: u16,
            pub layer: u16,
            /// Layer inside the template host. 1 unless changed.
            pub cg_layer: u16,
        }

        impl $name {
            pub fn new(channel: u16, layer: u16) -> Self {
                $name { channel, layer, cg_layer: 1 }
            }

            pub fn cg_layer(mut self, cg_layer: u16) -> Self {
                self.cg_layer = cg_layer;
                self
            }
        }

        impl Command for $name {
            type Output = ();

            fn to_amcp(&self, _version: Version) -> String {
                format!(concat!("CG {} ", $verb, " {}"), channel_layer(self.channel, self.layer), self.cg_layer)
            }

            fn parse_response(&self, response: &RawResponse) -> Result<(), String> {
                no_data(response)
            }
        }
    };
}

cg_layer_command!(
    /// `CG PLAY`: calls `play()` in the template.
    CgPlay,
    "PLAY"
);
cg_layer_command!(
    /// `CG STOP`: calls `stop()` in the template, which usually animates it out.
    CgStop,
    "STOP"
);
cg_layer_command!(
    /// `CG NEXT`: calls `next()` in the template.
    CgNext,
    "NEXT"
);
cg_layer_command!(
    /// `CG REMOVE`: removes the template at once.
    CgRemove,
    "REMOVE"
);

/// `CG CLEAR`: removes every template of the layer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CgClear {
    pub channel: u16,
    pub layer: u16,
}

impl CgClear {
    pub fn new(channel: u16, layer: u16) -> Self {
        CgClear { channel, layer }
    }
}

impl Command for CgClear {
    type Output = ();

    fn to_amcp(&self, _version: Version) -> String {
        format!("CG {} CLEAR", channel_layer(self.channel, self.layer))
    }

    fn parse_response(&self, response: &RawResponse) -> Result<(), String> {
        no_data(response)
    }
}

/// `CG UPDATE`: sends new data to a template that is already loaded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CgUpdate {
    pub channel: u16,
    pub layer: u16,
    pub cg_layer: u16,
    /// JSON, XML or the name of a stored data set, as in [`CgAdd::data`].
    pub data: String,
}

impl CgUpdate {
    pub fn new(channel: u16, layer: u16, data: impl Into<String>) -> Self {
        CgUpdate {
            channel,
            layer,
            cg_layer: 1,
            data: data.into(),
        }
    }

    pub fn cg_layer(mut self, cg_layer: u16) -> Self {
        self.cg_layer = cg_layer;
        self
    }
}

impl Command for CgUpdate {
    type Output = ();

    fn to_amcp(&self, _version: Version) -> String {
        format!(
            "CG {} UPDATE {} {}",
            channel_layer(self.channel, self.layer),
            self.cg_layer,
            quote(&self.data)
        )
    }

    fn parse_response(&self, response: &RawResponse) -> Result<(), String> {
        no_data(response)
    }
}

/// `CG INVOKE`: calls a function of the template and returns what it answers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CgInvoke {
    pub channel: u16,
    pub layer: u16,
    pub cg_layer: u16,
    /// The function, for example `reset` or `setScore(3)`.
    pub method: String,
}

impl CgInvoke {
    pub fn new(channel: u16, layer: u16, method: impl Into<String>) -> Self {
        CgInvoke {
            channel,
            layer,
            cg_layer: 1,
            method: method.into(),
        }
    }

    pub fn cg_layer(mut self, cg_layer: u16) -> Self {
        self.cg_layer = cg_layer;
        self
    }
}

impl Command for CgInvoke {
    type Output = String;

    fn to_amcp(&self, _version: Version) -> String {
        // Always quoted: a call such as `setScore(3)` has parentheses, which
        // CasparCG would otherwise read as a list of parameters.
        format!(
            "CG {} INVOKE {} {}",
            channel_layer(self.channel, self.layer),
            self.cg_layer,
            quote(&self.method)
        )
    }

    fn parse_response(&self, response: &RawResponse) -> Result<String, String> {
        Ok(response.data.join("\n"))
    }
}

/// `CG INFO`: describes the templates loaded on a layer.
///
/// CasparCG 2.5 does not have it: it answers `400`. It is here for the
/// versions that do. The answer is returned as text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CgInfo {
    pub channel: u16,
    pub layer: u16,
    /// Layer inside the template host. Without it, all of them.
    pub cg_layer: Option<u16>,
}

impl CgInfo {
    pub fn new(channel: u16, layer: u16) -> Self {
        CgInfo {
            channel,
            layer,
            cg_layer: None,
        }
    }

    pub fn cg_layer(mut self, cg_layer: u16) -> Self {
        self.cg_layer = Some(cg_layer);
        self
    }
}

impl Command for CgInfo {
    type Output = String;

    fn to_amcp(&self, _version: Version) -> String {
        let mut line = Line::new("CG");
        line.push(channel_layer(self.channel, self.layer));
        line.push("INFO");
        if let Some(cg_layer) = self.cg_layer {
            line.push(cg_layer.to_string());
        }
        line.finish()
    }

    fn parse_response(&self, response: &RawResponse) -> Result<String, String> {
        Ok(response.data.join("\n"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const V: Version = Version::V23;

    #[test]
    fn add_original() {
        assert_eq!(
            CgAdd::new(1, 10, "myFolder/myTemplate").play_on_load(true).to_amcp(V),
            r#"CG 1-10 ADD 1 "myFolder/myTemplate" 1"#
        );
        assert_eq!(
            CgAdd::new(1, 10, "lower-third").cg_layer(2).to_amcp(V),
            r#"CG 1-10 ADD 2 "lower-third" 0"#
        );
    }

    #[test]
    fn add_with_json_is_escaped() {
        assert_eq!(
            CgAdd::new(1, 10, "t")
                .play_on_load(true)
                .data(r#"{"name":"Ana \"la jefa\"","path":"c:\\x"}"#)
                .to_amcp(V),
            r#"CG 1-10 ADD 1 "t" 1 "{\"name\":\"Ana \\\"la jefa\\\"\",\"path\":\"c:\\\\x\"}""#
        );
    }

    #[test]
    fn add_with_xml_and_stored_name() {
        assert_eq!(
            CgAdd::new(1, 10, "t")
                .data(r#"<templateData><componentData id="f0"/></templateData>"#)
                .to_amcp(V),
            r#"CG 1-10 ADD 1 "t" 0 "<templateData><componentData id=\"f0\"/></templateData>""#
        );
        assert_eq!(
            CgAdd::new(1, 10, "t").data("stored").to_amcp(V),
            r#"CG 1-10 ADD 1 "t" 0 "stored""#
        );
    }

    #[test]
    fn the_rest() {
        assert_eq!(CgPlay::new(1, 10).to_amcp(V), "CG 1-10 PLAY 1");
        assert_eq!(CgStop::new(1, 10).cg_layer(3).to_amcp(V), "CG 1-10 STOP 3");
        assert_eq!(CgNext::new(1, 10).to_amcp(V), "CG 1-10 NEXT 1");
        assert_eq!(CgRemove::new(1, 10).to_amcp(V), "CG 1-10 REMOVE 1");
        assert_eq!(CgClear::new(1, 10).to_amcp(V), "CG 1-10 CLEAR");
        assert_eq!(
            CgUpdate::new(1, 10, r#"{"a":1}"#).to_amcp(V),
            r#"CG 1-10 UPDATE 1 "{\"a\":1}""#
        );
        assert_eq!(
            CgInvoke::new(1, 10, "setScore(3)").to_amcp(V),
            r#"CG 1-10 INVOKE 1 "setScore(3)""#
        );
        assert_eq!(CgInfo::new(1, 10).to_amcp(V), "CG 1-10 INFO");
        assert_eq!(CgInfo::new(1, 10).cg_layer(1).to_amcp(V), "CG 1-10 INFO 1");
    }
}
