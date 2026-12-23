//! The state of the channels, built from the OSC packets.
//!
//! CasparCG publishes the full state of each channel over OSC on every frame: it does not send
//! changes, it sends everything again. What stops existing (a layer that was cleared, the
//! time of a clip that ended) simply stops coming. [`OscState`] gathers those
//! packets and keeps the latest snapshot of each channel.

use std::collections::BTreeMap;
use std::time::Instant;

use super::codec::{OscPacket, OscValue};

/// If a counter arrives that is lower than the current one by up to this much, it is taken as a
/// late packet and dropped. If it is lower by more, the server is assumed to have
/// restarted (its counter starts from zero) and the channel is rebuilt.
const REORDER_WINDOW: u64 = 1024;

#[derive(Debug, Clone)]
struct Entry {
    args: Vec<OscValue>,
    generation: u64,
}

/// The latest known snapshot of a channel.
#[derive(Debug, Clone, Default)]
pub struct ChannelState {
    values: BTreeMap<String, Entry>,
    tag: Option<u64>,
    generation: u64,
    updated: Option<Instant>,
}

impl ChannelState {
    /// The values of a path relative to the channel, for example
    /// `stage/layer/10/foreground/file/time`.
    pub fn get(&self, path: &str) -> Option<&[OscValue]> {
        self.values.get(path).map(|e| e.args.as_slice())
    }

    /// Every current path of the channel with its values, in alphabetical order.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &[OscValue])> {
        self.values.iter().map(|(k, e)| (k.as_str(), e.args.as_slice()))
    }

    /// The video format, for example `720p2500`.
    pub fn format(&self) -> Option<&str> {
        self.get("format")?.first()?.as_str()
    }

    /// Frames per second as a fraction: `(25, 1)` or `(30000, 1001)`.
    pub fn framerate(&self) -> Option<(i64, i64)> {
        pair_i64(self.get("framerate")?)
    }

    /// The numbers of the layers the channel reports, in ascending order.
    pub fn layers(&self) -> Vec<u32> {
        let mut layers = Vec::new();
        for key in self.values.range("stage/layer/".to_owned()..).map(|(k, _)| k) {
            let Some(rest) = key.strip_prefix("stage/layer/") else {
                break;
            };
            if let Some(n) = rest.split('/').next().and_then(|n| n.parse().ok())
                && layers.last() != Some(&n)
                && !layers.contains(&n)
            {
                layers.push(n);
            }
        }
        layers.sort_unstable();
        layers
    }

    /// A layer of the channel. It always returns something: if the layer does not exist, its data is empty.
    pub fn layer(&self, layer: u32) -> LayerState<'_> {
        LayerState { channel: self, layer }
    }

    /// When the last packet for this channel arrived. Useful to notice that OSC went quiet.
    pub fn updated(&self) -> Option<Instant> {
        self.updated
    }

    /// The counter of the last bundle received for this channel.
    pub fn time_tag(&self) -> Option<u64> {
        self.tag
    }
}

/// A layer inside a [`ChannelState`].
#[derive(Debug, Clone, Copy)]
pub struct LayerState<'a> {
    channel: &'a ChannelState,
    layer: u32,
}

impl<'a> LayerState<'a> {
    pub fn number(&self) -> u32 {
        self.layer
    }

    /// What the layer is showing.
    pub fn foreground(&self) -> ProducerState<'a> {
        ProducerState {
            channel: self.channel,
            prefix: format!("stage/layer/{}/foreground/", self.layer),
        }
    }

    /// What the layer has loaded for later (`LOADBG`).
    pub fn background(&self) -> ProducerState<'a> {
        ProducerState {
            channel: self.channel,
            prefix: format!("stage/layer/{}/background/", self.layer),
        }
    }

    /// Whether the channel reports this layer.
    pub fn exists(&self) -> bool {
        self.foreground().producer().is_some() || self.background().producer().is_some()
    }
}

/// The foreground or the background of a layer.
#[derive(Debug, Clone)]
pub struct ProducerState<'a> {
    channel: &'a ChannelState,
    prefix: String,
}

impl<'a> ProducerState<'a> {
    /// The values of a path relative to this producer, for example `file/time`.
    pub fn get(&self, path: &str) -> Option<&'a [OscValue]> {
        self.channel.get(&format!("{}{path}", self.prefix))
    }

    fn text(&self, path: &str) -> Option<&'a str> {
        self.get(path)?.first()?.as_str()
    }

    /// The producer type: `ffmpeg`, `image`, `transition`, `empty`, etc.
    ///
    /// While a transition runs, and also during the first frames of a direct
    /// `PLAY`, it is `transition`; the destination producer is in
    /// [`ProducerState::transition`].
    pub fn producer(&self) -> Option<&'a str> {
        self.text("producer")
    }

    /// Whether there is nothing: the layer does not exist or its producer is `empty`.
    pub fn is_empty(&self) -> bool {
        matches!(self.producer(), None | Some("empty"))
    }

    /// The clip name, as CasparCG knows it (without media folder or extension).
    /// Stills do not report it; for them there is [`ProducerState::file_path`].
    pub fn file_name(&self) -> Option<&'a str> {
        self.text("file/name")
    }

    /// The full path of the file on the server.
    pub fn file_path(&self) -> Option<&'a str> {
        self.text("file/path")
    }

    /// `(position, duration)` in seconds. The position is measured from the start of the
    /// file, not from the in point. It only comes while the clip is running or paused.
    pub fn time(&self) -> Option<(f64, f64)> {
        pair_f64(self.get("file/time")?)
    }

    /// `(in point, duration)` of the section being played, in seconds.
    pub fn clip(&self) -> Option<(f64, f64)> {
        pair_f64(self.get("file/clip")?)
    }

    /// The seconds left until the section being played ends, computed
    /// from [`ProducerState::time`] and [`ProducerState::clip`].
    pub fn remaining(&self) -> Option<f64> {
        let (position, total) = self.time()?;
        let end = match self.clip() {
            Some((start, length)) if length > 0.0 => start + length,
            _ => total,
        };
        Some((end - position).max(0.0))
    }

    pub fn is_paused(&self) -> Option<bool> {
        self.get("paused")?.first()?.as_bool()
    }

    pub fn is_looping(&self) -> Option<bool> {
        self.get("loop")?.first()?.as_bool()
    }

    /// The frames left until the background takes over. CasparCG only reports it
    /// when a `LOADBG ... AUTO` is waiting.
    pub fn frames_left(&self) -> Option<i64> {
        self.get("frames_left")?.first()?.as_i64()
    }

    /// The running transition, or the prepared one if this is the background.
    pub fn transition(&self) -> Option<TransitionState<'a>> {
        let kind = self.text("transition/type")?;
        Some(TransitionState {
            kind,
            producer: self.text("transition/producer"),
            direction: self.text("transition/direction"),
            frame: self.get("transition/frame").and_then(pair_i64),
        })
    }
}

/// A transition reported over OSC.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TransitionState<'a> {
    /// `cut`, `mix`, `push`, `wipe`, `slide`, etc., in lower case.
    pub kind: &'a str,
    /// The producer type the transition is going to.
    pub producer: Option<&'a str>,
    pub direction: Option<&'a str>,
    /// `(current frame, total frames)`. It only comes while the transition runs.
    pub frame: Option<(i64, i64)>,
}

fn pair_f64(args: &[OscValue]) -> Option<(f64, f64)> {
    Some((args.first()?.as_f64()?, args.get(1)?.as_f64()?))
}

fn pair_i64(args: &[OscValue]) -> Option<(i64, i64)> {
    Some((args.first()?.as_i64()?, args.get(1)?.as_i64()?))
}

/// The latest snapshot of every channel, built from the packets it is fed.
///
/// ```no_run
/// # async fn demo() -> Result<(), Box<dyn std::error::Error>> {
/// use amcp_client::osc::{OscReceiver, OscState};
///
/// let mut receiver = OscReceiver::bind("0.0.0.0:6250").await?;
/// let mut state = OscState::new();
/// loop {
///     let received = receiver.recv().await?;
///     state.apply(&received.packet);
///     if let Some(channel) = state.channel(1) {
///         let foreground = channel.layer(10).foreground();
///         println!("{:?}: {:?} s left", foreground.file_name(), foreground.remaining());
///     }
/// }
/// # }
/// ```
///
/// New values are visible immediately. What disappears is removed one frame
/// later: the state of a channel can come split across several packets, and only
/// when the next frame arrives is the previous one known to be complete.
#[derive(Debug, Clone, Default)]
pub struct OscState {
    channels: BTreeMap<u32, ChannelState>,
    other: BTreeMap<String, Vec<OscValue>>,
}

impl OscState {
    pub fn new() -> Self {
        Self::default()
    }

    /// Takes in a packet. Returns the channels it carried, without repeats.
    pub fn apply(&mut self, packet: &OscPacket) -> Vec<u32> {
        let now = Instant::now();
        let mut touched: Vec<u32> = Vec::new();
        let mut stale: Vec<u32> = Vec::new();
        for message in &packet.messages {
            let Some((number, path)) = split_channel(&message.address) else {
                self.other.insert(message.address.clone(), message.args.clone());
                continue;
            };
            if stale.contains(&number) {
                continue;
            }
            let channel = self.channels.entry(number).or_default();
            if !touched.contains(&number) {
                if !channel.begin(packet.time_tag) {
                    stale.push(number);
                    continue;
                }
                channel.updated = Some(now);
                touched.push(number);
            }
            let generation = channel.generation;
            match channel.values.get_mut(path) {
                Some(entry) => {
                    entry.generation = generation;
                    if entry.args != message.args {
                        entry.args.clone_from(&message.args);
                    }
                }
                None => {
                    channel.values.insert(
                        path.to_owned(),
                        Entry {
                            args: message.args.clone(),
                            generation,
                        },
                    );
                }
            }
        }
        touched
    }

    pub fn channel(&self, channel: u32) -> Option<&ChannelState> {
        self.channels.get(&channel)
    }

    /// The known channels, in ascending order.
    pub fn channels(&self) -> impl Iterator<Item = (u32, &ChannelState)> {
        self.channels.iter().map(|(n, c)| (*n, c))
    }

    /// The values of an OSC address that belongs to no channel.
    pub fn other(&self, address: &str) -> Option<&[OscValue]> {
        self.other.get(address).map(Vec::as_slice)
    }

    /// Forgets everything. Call it when the connection to the server is lost: what
    /// was kept no longer describes anything.
    pub fn clear(&mut self) {
        self.channels.clear();
        self.other.clear();
    }
}

impl ChannelState {
    /// Prepares the channel to take a packet with that counter. Returns `false`
    /// if the packet is late and must be dropped.
    fn begin(&mut self, tag: Option<u64>) -> bool {
        let Some(tag) = tag else { return true };
        match self.tag {
            Some(current) if tag == current => return true,
            Some(current) if tag < current => {
                if current - tag <= REORDER_WINDOW {
                    return false;
                }
                // The server restarted: what was kept belongs to another life.
                self.values.clear();
            }
            _ => {}
        }
        self.tag = Some(tag);
        self.generation += 1;
        // What did not come in the previous frame, which is complete by now, no longer exists.
        let keep_from = self.generation - 1;
        self.values.retain(|_, e| e.generation >= keep_from);
        true
    }
}

/// Splits `/channel/3/stage/...` into `(3, "stage/...")`.
fn split_channel(address: &str) -> Option<(u32, &str)> {
    let rest = address.strip_prefix("/channel/")?;
    let (number, path) = rest.split_once('/')?;
    Some((number.parse().ok()?, path))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::osc::OscMessage;

    fn msg(address: &str, args: Vec<OscValue>) -> OscMessage {
        OscMessage {
            address: address.to_owned(),
            args,
        }
    }

    fn packet(tag: u64, messages: Vec<OscMessage>) -> OscPacket {
        OscPacket {
            time_tag: Some(tag),
            messages,
        }
    }

    fn text(s: &str) -> OscValue {
        OscValue::String(s.to_owned())
    }

    /// A frame like the ones CasparCG 2.5.1 sends with one clip running and another waiting.
    fn playing(tag: u64, position: f32, frames_left: i64) -> OscPacket {
        let p = "/channel/1/stage/layer/10";
        packet(
            tag,
            vec![
                msg("/channel/1/format", vec![text("720p2500")]),
                msg("/channel/1/framerate", vec![OscValue::Int(25), OscValue::Int(1)]),
                msg(&format!("{p}/background/file/name"), vec![text("AMCP TEST 3S")]),
                msg(&format!("{p}/background/producer"), vec![text("transition")]),
                msg(&format!("{p}/background/transition/type"), vec![text("cut")]),
                msg(
                    &format!("{p}/foreground/file/clip"),
                    vec![OscValue::Float(0.0), OscValue::Float(10.0)],
                ),
                msg(&format!("{p}/foreground/file/name"), vec![text("AMCP_TEST_10S")]),
                msg(
                    &format!("{p}/foreground/file/path"),
                    vec![text("/casparcg/media/AMCP_TEST_10S.mp4")],
                ),
                msg(
                    &format!("{p}/foreground/file/time"),
                    vec![OscValue::Float(position), OscValue::Float(10.0)],
                ),
                msg(
                    &format!("{p}/foreground/frames_left"),
                    vec![OscValue::Long(frames_left)],
                ),
                msg(&format!("{p}/foreground/loop"), vec![OscValue::Bool(false)]),
                msg(&format!("{p}/foreground/paused"), vec![OscValue::Bool(false)]),
                msg(&format!("{p}/foreground/producer"), vec![text("ffmpeg")]),
            ],
        )
    }

    #[test]
    fn builds_the_snapshot_of_a_channel() {
        let mut state = OscState::new();
        assert_eq!(state.apply(&playing(100, 2.5, 187)), vec![1]);
        let channel = state.channel(1).unwrap();
        assert_eq!(channel.format(), Some("720p2500"));
        assert_eq!(channel.framerate(), Some((25, 1)));
        assert_eq!(channel.layers(), vec![10]);
        assert_eq!(channel.time_tag(), Some(100));
        assert!(channel.updated().is_some());

        let layer = channel.layer(10);
        assert!(layer.exists());
        let fg = layer.foreground();
        assert_eq!(fg.producer(), Some("ffmpeg"));
        assert!(!fg.is_empty());
        assert_eq!(fg.file_name(), Some("AMCP_TEST_10S"));
        assert_eq!(fg.file_path(), Some("/casparcg/media/AMCP_TEST_10S.mp4"));
        assert_eq!(fg.time(), Some((2.5, 10.0)));
        assert_eq!(fg.clip(), Some((0.0, 10.0)));
        assert_eq!(fg.remaining(), Some(7.5));
        assert_eq!(fg.is_paused(), Some(false));
        assert_eq!(fg.is_looping(), Some(false));
        assert_eq!(fg.frames_left(), Some(187));
        assert_eq!(fg.transition(), None);

        let bg = layer.background();
        assert_eq!(bg.file_name(), Some("AMCP TEST 3S"));
        let transition = bg.transition().unwrap();
        assert_eq!(transition.kind, "cut");
        assert_eq!(transition.frame, None);

        assert!(!channel.layer(11).exists());
        assert!(channel.layer(11).foreground().is_empty());
        assert!(state.channel(2).is_none());
    }

    #[test]
    fn what_stops_coming_is_removed_one_frame_later() {
        let mut state = OscState::new();
        state.apply(&playing(100, 2.5, 187));
        // The next frame no longer carries the layer.
        let empty = |tag| {
            packet(
                tag,
                vec![
                    msg("/channel/1/format", vec![text("720p2500")]),
                    msg("/channel/1/framerate", vec![OscValue::Int(25), OscValue::Int(1)]),
                ],
            )
        };
        state.apply(&empty(102));
        // It is not yet known whether frame 102 has finished arriving.
        assert_eq!(state.channel(1).unwrap().layers(), vec![10]);
        state.apply(&empty(104));
        assert!(state.channel(1).unwrap().layers().is_empty());
        assert_eq!(state.channel(1).unwrap().format(), Some("720p2500"));
    }

    #[test]
    fn a_state_split_across_packets_loses_nothing() {
        let mut state = OscState::new();
        let first = |tag| packet(tag, vec![msg("/channel/1/format", vec![text("720p2500")])]);
        let second = |tag| {
            packet(
                tag,
                vec![msg(
                    "/channel/1/stage/layer/20/foreground/producer",
                    vec![text("image")],
                )],
            )
        };
        for tag in [10, 12, 14, 16] {
            state.apply(&first(tag));
            assert!(
                tag == 10 || state.channel(1).unwrap().layer(20).exists(),
                "the layer was lost at {tag}"
            );
            state.apply(&second(tag));
            assert_eq!(state.channel(1).unwrap().format(), Some("720p2500"));
            assert!(state.channel(1).unwrap().layer(20).exists());
        }
    }

    #[test]
    fn new_values_are_visible_immediately() {
        let mut state = OscState::new();
        state.apply(&playing(100, 2.5, 187));
        state.apply(&playing(102, 2.54, 186));
        let fg = state.channel(1).unwrap().layer(10).foreground();
        assert_eq!(fg.frames_left(), Some(186));
        assert!((fg.time().unwrap().0 - 2.54).abs() < 1e-6);
    }

    #[test]
    fn each_channel_keeps_its_own_count() {
        let mut state = OscState::new();
        state.apply(&playing(100, 2.5, 187));
        let other = |tag| packet(tag, vec![msg("/channel/2/format", vec![text("1080i5000")])]);
        // The counters of the two channels interleave; channel 2 does not erase channel 1.
        for tag in [101, 103, 105, 107] {
            assert_eq!(state.apply(&other(tag)), vec![2]);
        }
        assert_eq!(state.channel(1).unwrap().layers(), vec![10]);
        assert_eq!(state.channel(2).unwrap().format(), Some("1080i5000"));
        assert_eq!(state.channels().map(|(n, _)| n).collect::<Vec<_>>(), vec![1, 2]);
    }

    #[test]
    fn drops_late_packets() {
        let mut state = OscState::new();
        state.apply(&playing(100, 2.5, 187));
        assert!(state.apply(&playing(98, 2.42, 189)).is_empty());
        assert_eq!(
            state.channel(1).unwrap().layer(10).foreground().frames_left(),
            Some(187)
        );
        assert_eq!(state.channel(1).unwrap().time_tag(), Some(100));
    }

    #[test]
    fn a_counter_going_back_to_zero_is_a_restarted_server() {
        let mut state = OscState::new();
        state.apply(&playing(50_000, 2.5, 187));
        let fresh = packet(3, vec![msg("/channel/1/format", vec![text("1080p5000")])]);
        assert_eq!(state.apply(&fresh), vec![1]);
        let channel = state.channel(1).unwrap();
        assert_eq!(channel.format(), Some("1080p5000"));
        assert!(channel.layers().is_empty());
    }

    #[test]
    fn transition_in_progress() {
        let p = "/channel/2/stage/layer/5/foreground";
        let mut state = OscState::new();
        state.apply(&packet(
            7,
            vec![
                msg(
                    &format!("{p}/file/path"),
                    vec![text("/casparcg/media/AMCP_TEST_STILL.png")],
                ),
                msg(&format!("{p}/paused"), vec![OscValue::Bool(false)]),
                msg(&format!("{p}/producer"), vec![text("transition")]),
                msg(&format!("{p}/transition/direction"), vec![text("from_left")]),
                msg(
                    &format!("{p}/transition/frame"),
                    vec![OscValue::Int(11), OscValue::Int(50)],
                ),
                msg(&format!("{p}/transition/producer"), vec![text("image")]),
                msg(&format!("{p}/transition/type"), vec![text("mix")]),
            ],
        ));
        let fg = state.channel(2).unwrap().layer(5).foreground();
        assert_eq!(fg.producer(), Some("transition"));
        assert_eq!(fg.file_name(), None);
        assert_eq!(fg.time(), None);
        assert_eq!(fg.remaining(), None);
        assert_eq!(
            fg.transition(),
            Some(TransitionState {
                kind: "mix",
                producer: Some("image"),
                direction: Some("from_left"),
                frame: Some((11, 50))
            })
        );
    }

    #[test]
    fn section_with_in_point_and_length() {
        // PLAY ... SEEK 50 LENGTH 100 at 25 frames: a section from 2 s to 6 s in a 10 s file.
        let p = "/channel/2/stage/layer/5/foreground";
        let mut state = OscState::new();
        state.apply(&packet(
            1,
            vec![
                msg(
                    &format!("{p}/file/clip"),
                    vec![OscValue::Float(2.0), OscValue::Float(4.0)],
                ),
                msg(
                    &format!("{p}/file/time"),
                    vec![OscValue::Float(2.88), OscValue::Float(10.0)],
                ),
            ],
        ));
        let remaining = state.channel(2).unwrap().layer(5).foreground().remaining().unwrap();
        assert!((remaining - 3.12).abs() < 1e-5, "{remaining}");
    }

    #[test]
    fn lone_messages_and_foreign_addresses() {
        let mut state = OscState::new();
        let loose = OscPacket {
            time_tag: None,
            messages: vec![msg("/channel/4/format", vec![text("PAL")])],
        };
        assert_eq!(state.apply(&loose), vec![4]);
        assert_eq!(state.channel(4).unwrap().format(), Some("PAL"));
        assert_eq!(state.channel(4).unwrap().time_tag(), None);

        let foreign = packet(
            1,
            vec![
                msg("/something/else", vec![OscValue::Int(1)]),
                msg("/channel/x/y", vec![]),
            ],
        );
        assert!(state.apply(&foreign).is_empty());
        assert_eq!(state.other("/something/else"), Some(&[OscValue::Int(1)][..]));

        state.clear();
        assert!(state.channel(4).is_none());
        assert!(state.other("/something/else").is_none());
    }

    #[test]
    fn several_layers_in_order() {
        let mut state = OscState::new();
        state.apply(&packet(
            1,
            vec![
                msg("/channel/1/stage/layer/10/foreground/producer", vec![text("ffmpeg")]),
                msg("/channel/1/stage/layer/10/background/producer", vec![text("empty")]),
                msg("/channel/1/stage/layer/100/foreground/producer", vec![text("image")]),
                msg("/channel/1/stage/layer/20/foreground/producer", vec![text("empty")]),
                msg("/channel/1/zzz", vec![]),
            ],
        ));
        let channel = state.channel(1).unwrap();
        assert_eq!(channel.layers(), vec![10, 20, 100]);
        assert!(channel.layer(20).exists());
        assert!(channel.layer(20).foreground().is_empty());
        assert_eq!(channel.iter().count(), 5);
    }
}
