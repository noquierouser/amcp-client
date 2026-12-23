//! Errores de la biblioteca.

use std::fmt;

use crate::protocol::{RawResponse, ResponseKind};

/// Todo lo que puede salir mal al mandar un comando.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// No hay conexión con CasparCG. El comando no se mandó.
    ///
    /// La biblioteca no guarda comandos para mandarlos al reconectar: un `PLAY`
    /// atrasado puede salir al aire a destiempo. Quien llama decide si reintenta.
    NotConnected,
    /// La conexión se perdió después de mandar el comando y antes de recibir la
    /// respuesta. No se sabe si CasparCG alcanzó a ejecutarlo.
    Disconnected,
    /// CasparCG no respondió dentro del tiempo de espera. No se sabe si lo ejecutó.
    Timeout,
    /// El comando no se puede mandar tal como está, por ejemplo porque contiene
    /// un salto de línea.
    InvalidCommand(String),
    /// Falló la escritura en la conexión.
    Io(String),
    /// CasparCG respondió con un código de error (4xx o 5xx).
    Command(CommandError),
    /// CasparCG respondió bien, pero los datos no se pudieron interpretar.
    Parse { message: String, response: RawResponse },
    /// El cliente ya fue cerrado.
    Closed,
}

/// Respuesta de error de CasparCG a un comando.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandError {
    /// El texto del comando que se mandó, sin el prefijo `REQ`.
    pub command: String,
    /// La respuesta completa.
    pub response: RawResponse,
}

impl CommandError {
    pub fn code(&self) -> u16 {
        self.response.code
    }

    pub fn kind(&self) -> ResponseKind {
        self.response.kind()
    }

    /// `404`: el archivo no existe.
    pub fn is_not_found(&self) -> bool {
        self.response.code == 404
    }

    /// `504`: la cola de comandos de CasparCG está llena y conviene esperar
    /// antes de insistir.
    pub fn is_queue_overflow(&self) -> bool {
        self.response.code == 504
    }
}

impl fmt::Display for CommandError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "CasparCG respondió {} {}", self.response.code, self.response.text)?;
        if let Some(message) = self.response.message() {
            write!(f, " ({message})")?;
        }
        write!(f, " a `{}`", self.command)
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::NotConnected => f.write_str("no hay conexión con CasparCG"),
            Error::Disconnected => f.write_str("la conexión se perdió antes de recibir la respuesta"),
            Error::Timeout => f.write_str("CasparCG no respondió a tiempo"),
            Error::InvalidCommand(why) => write!(f, "comando inválido: {why}"),
            Error::Io(why) => write!(f, "error de red: {why}"),
            Error::Command(error) => error.fmt(f),
            Error::Parse { message, response } => {
                write!(
                    f,
                    "no se pudo interpretar la respuesta {} {}: {message}",
                    response.code, response.text
                )
            }
            Error::Closed => f.write_str("el cliente está cerrado"),
        }
    }
}

impl std::error::Error for Error {}

impl Error {
    /// Devuelve el error de comando, si lo es.
    pub fn as_command(&self) -> Option<&CommandError> {
        match self {
            Error::Command(error) => Some(error),
            _ => None,
        }
    }

    /// Código de respuesta de CasparCG, si el error viene de una respuesta.
    pub fn code(&self) -> Option<u16> {
        self.as_command().map(CommandError::code)
    }
}
