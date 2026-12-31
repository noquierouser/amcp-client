//! Asynchronous AMCP client for CasparCG Server.
//!
//! A Rust reimplementation of
//! [`casparcg-connection`](https://github.com/SuperFlyTV/casparcg-connection) by
//! SuperFly.tv. It covers every AMCP command of CasparCG 2.5, and the ones
//! older versions had.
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
//! Several commands can take effect on the same frame with a [`Batch`], and
//! every `MIXER` setting can be animated, deferred and read back:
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
//!
//! let opacity = client.execute(MixerOpacity::get(1, 10)).await?;
//! # Ok(())
//! # }
//! ```
//!
//! # Errors
//!
//! A 4xx or 5xx response from CasparCG is an [`Error::Command`]. With no
//! connection a command fails at once with [`Error::NotConnected`]: nothing is
//! kept to be sent later, because a late `PLAY` could go to air at the wrong time.
//!
//! # Versions of CasparCG
//!
//! The client asks for the version when it connects ([`Client::server_version`])
//! and writes each command the way that version expects. See the README for
//! what was tested against which server.
//!
//! # How it is put together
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
