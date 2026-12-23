//! Recepción del estado que CasparCG publica por OSC.
//!
//! - [`decode`]: lee un paquete OSC, sin red.
//! - [`OscReceiver`]: escucha en un puerto UDP y entrega los paquetes.
//! - [`OscState`]: junta los paquetes y mantiene la última foto de cada canal.

mod codec;
mod receiver;
mod state;

#[cfg(any(test, feature = "mock-server"))]
pub use codec::encode;
pub use codec::{OscError, OscMessage, OscPacket, OscValue, decode};
pub use receiver::{OscReceiver, ReceiveError, Received};
pub use state::{ChannelState, LayerState, OscState, ProducerState, TransitionState};
