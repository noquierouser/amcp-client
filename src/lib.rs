//! Asynchronous AMCP client for CasparCG Server.
//!
//! A Rust reimplementation of
//! [`casparcg-connection`](https://github.com/SuperFlyTV/casparcg-connection) by
//! SuperFly.tv, built for CasparCG 2.5 first.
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
