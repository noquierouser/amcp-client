//! Receptor UDP de los paquetes OSC que manda CasparCG.

use std::io;
use std::net::SocketAddr;

use tokio::net::{ToSocketAddrs, UdpSocket};

use super::codec::{OscError, OscPacket, decode};

/// El tamaño máximo de un datagrama UDP. CasparCG arma paquetes de unos 2 KiB, pero
/// un solo mensaje largo puede pasarse de eso.
const MAX_DATAGRAM: usize = 65_536;

/// Un paquete OSC recibido, con la dirección de quien lo mandó.
#[derive(Debug, Clone, PartialEq)]
pub struct Received {
    pub from: SocketAddr,
    pub packet: OscPacket,
}

/// Lo que puede salir mal al recibir.
#[derive(Debug)]
pub enum ReceiveError {
    /// Falló el socket.
    Io(io::Error),
    /// Llegó un datagrama que no es OSC válido. El receptor sigue sirviendo.
    Malformed { from: SocketAddr, error: OscError },
}

impl std::fmt::Display for ReceiveError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ReceiveError::Io(error) => write!(f, "error del socket OSC: {error}"),
            ReceiveError::Malformed { from, error } => write!(f, "datagrama inválido desde {from}: {error}"),
        }
    }
}

impl std::error::Error for ReceiveError {}

/// Escucha en un puerto UDP y entrega los paquetes OSC que llegan.
///
/// Para que CasparCG mande su estado a este puerto hay dos caminos: el comando
/// `OSC SUBSCRIBE <puerto>` por AMCP ([`crate::command::OscSubscribe`]), que dura lo que
/// dure esa conexión AMCP, o un `predefined-client` en la configuración del servidor.
#[derive(Debug)]
pub struct OscReceiver {
    socket: UdpSocket,
    buffer: Vec<u8>,
}

impl OscReceiver {
    /// Abre el puerto. Con puerto `0` el sistema elige uno libre; ver [`OscReceiver::local_addr`].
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

    /// El puerto en que escucha, que es el que hay que pasar a `OSC SUBSCRIBE`.
    pub fn port(&self) -> io::Result<u16> {
        Ok(self.local_addr()?.port())
    }

    /// Espera el próximo paquete. Se puede cancelar sin perder datos.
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
