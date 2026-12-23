//! UDP receiver for the OSC packets CasparCG sends.

use std::io;
use std::net::SocketAddr;

use tokio::net::{ToSocketAddrs, UdpSocket};

use super::codec::{OscError, OscPacket, decode};

/// The maximum size of a UDP datagram. CasparCG builds packets of about 2 KiB, but
/// a single long message can exceed that.
const MAX_DATAGRAM: usize = 65_536;

/// A received OSC packet, with the address of whoever sent it.
#[derive(Debug, Clone, PartialEq)]
pub struct Received {
    pub from: SocketAddr,
    pub packet: OscPacket,
}

/// What can go wrong when receiving.
#[derive(Debug)]
pub enum ReceiveError {
    /// The socket failed.
    Io(io::Error),
    /// A datagram arrived that is not valid OSC. The receiver keeps working.
    Malformed { from: SocketAddr, error: OscError },
}

impl std::fmt::Display for ReceiveError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ReceiveError::Io(error) => write!(f, "OSC socket error: {error}"),
            ReceiveError::Malformed { from, error } => write!(f, "invalid datagram from {from}: {error}"),
        }
    }
}

impl std::error::Error for ReceiveError {}

/// Listens on a UDP port and returns the OSC packets that arrive.
///
/// There are two ways to make CasparCG send its state to this port: the AMCP command
/// `OSC SUBSCRIBE <port>` ([`crate::command::OscSubscribe`]), which lasts as long as
/// that AMCP connection, or a `predefined-client` in the server configuration.
#[derive(Debug)]
pub struct OscReceiver {
    socket: UdpSocket,
    buffer: Vec<u8>,
}

impl OscReceiver {
    /// Opens the port. With port `0` the system picks a free one; see [`OscReceiver::local_addr`].
    pub async fn bind(addr: impl ToSocketAddrs) -> io::Result<Self> {
        let socket = UdpSocket::bind(addr).await?;
        Ok(OscReceiver {
            socket,
            buffer: vec![0; MAX_DATAGRAM],
        })
    }

    pub fn local_addr(&self) -> io::Result<SocketAddr> {
        self.socket.local_addr()
    }

    /// The port it listens on, which is the one to pass to `OSC SUBSCRIBE`.
    pub fn port(&self) -> io::Result<u16> {
        Ok(self.local_addr()?.port())
    }

    /// Waits for the next packet. It can be cancelled without losing data.
    pub async fn recv(&mut self) -> Result<Received, ReceiveError> {
        let (len, from) = self
            .socket
            .recv_from(&mut self.buffer)
            .await
            .map_err(ReceiveError::Io)?;
        match decode(&self.buffer[..len]) {
            Ok(packet) => Ok(Received { from, packet }),
            Err(error) => Err(ReceiveError::Malformed { from, error }),
        }
    }
}
