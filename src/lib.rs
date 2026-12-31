//! An async client for CasparCG Server. It speaks AMCP over TCP and can follow
//! the state CasparCG sends over OSC.
//!
//! It started as a port of SuperFly.tv's
//! [`casparcg-connection`](https://github.com/SuperFlyTV/casparcg-connection).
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
//! client.execute(Loadbg::new(1, 10, "NEXT").auto(true)).await?;
//! # Ok(())
//! # }
//! ```
//!
//! # Errors
//!
//! A 4xx or 5xx response is an [`Error::Command`]. With no connection a command
//! fails at once with [`Error::NotConnected`]. Nothing is queued to be sent
//! later, because a late `PLAY` could go to air at the wrong time.
//!
//! # Batches
//!
//! ```no_run
//! use amcp_client::command::{MixerOpacity, Play};
//! use amcp_client::{Batch, Tween};
//!
//! # async fn demo(client: amcp_client::Client) -> Result<(), amcp_client::Error> {
//! let mut batch = Batch::new();
//! batch.add(Play::new(1, 10).clip("AMB"));
//! batch.add(MixerOpacity::new(1, 10, 0.5).tween(25, Tween::Linear));
//! client.execute_batch(batch).await?.ok()?;
//! # Ok(())
//! # }
//! ```
//!
//! # CasparCG versions
//!
//! The client reads the version on connect ([`Client::server_version`]) and
//! writes each command the way that version expects. The README says which
//! versions have been tested.
//!
//! # Layout
//!
//! - [`protocol`]: the protocol text, with no network. Turns bytes into responses.
//! - [`command`]: typed commands. Each one knows how to write itself and read its response.
//! - [`Client`]: the connection, with reconnection, a `PING` watchdog and timeouts.
//! - [`osc`]: the state CasparCG publishes over OSC.
//! - `mock` (behind the `mock-server` feature): a simulated AMCP server for tests.

mod client;
pub mod command;
mod error;
#[cfg(feature = "mock-server")]
pub mod mock;
pub mod osc;
pub mod protocol;
mod types;

pub use client::{
    Batch, BatchItem, BatchResult, Client, ConnectionState, DisconnectReason, Event, Options, Pending, Response,
};
pub use command::Command;
pub use error::{CommandError, Error};
pub use protocol::{RawResponse, ResponseKind};
pub use types::{Direction, ScaleMode, Sting, Transition, TransitionType, Tween, Version, VersionInfo};
