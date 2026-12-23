//! Receiving the state CasparCG publishes over OSC.
//!
//! - [`decode`]: reads an OSC packet, with no network.
//! - [`OscReceiver`]: listens on a UDP port and returns the packets.
//! - [`OscState`]: gathers the packets and keeps the latest snapshot of each channel.

mod codec;
mod receiver;
mod state;

#[cfg(any(test, feature = "mock-server"))]
pub use codec::encode;
pub use codec::{OscError, OscMessage, OscPacket, OscValue, decode};
pub use receiver::{OscReceiver, ReceiveError, Received};
pub use state::{ChannelState, LayerState, OscState, ProducerState, TransitionState};
