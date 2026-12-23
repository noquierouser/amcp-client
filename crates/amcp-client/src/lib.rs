//! Cliente AMCP asíncrono para CasparCG Server.
//!
//! Es una reimplementación en Rust de
//! [`casparcg-connection`](https://github.com/SuperFlyTV/casparcg-connection) de
//! SuperFly.tv, hecha primero para CasparCG 2.5.
//!
//! ```no_run
//! use amcp_client::{Client, Options};
//! use amcp_client::command::{Loadbg, Play};
//! use std::time::Duration;
//!
//! # async fn demo() -> Result<(), amcp_client::Error> {
//! let client = Client::new(Options::new("127.0.0.1", 5250));
//! client.wait_connected(Duration::from_secs(10)).await?;
//!
//! client.execute(Play::new(1, 10).clip("AMB")).await?;
//! client.execute(Loadbg::new(1, 10, "SIGUIENTE").auto(true)).await?;
//! # Ok(())
//! # }
//! ```
//!
//! # Cómo está armada
//!
//! - [`protocol`]: el texto del protocolo, sin red. Convierte bytes en respuestas.
//! - [`command`]: los comandos con tipos. Cada uno sabe escribirse y leer su respuesta.
//! - [`Client`]: la conexión, con reconexión, vigilancia por `PING` y tiempos de espera.
//! - [`osc`]: el estado que CasparCG publica por OSC.
//! - `mock` (con la característica `mock-server`): un servidor AMCP simulado para pruebas.

mod client;
pub mod command;
mod error;
#[cfg(feature = "mock-server")]
pub mod mock;
pub mod osc;
pub mod protocol;
mod types;

pub use client::{Client, ConnectionState, DisconnectReason, Event, Options, Pending, Response};
pub use command::Command;
pub use error::{CommandError, Error};
pub use protocol::{RawResponse, ResponseKind};
pub use types::{Direction, ScaleMode, Sting, Transition, TransitionType, Tween, Version, VersionInfo};
