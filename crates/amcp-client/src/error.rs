//! Library errors.

use std::fmt;

use crate::protocol::{RawResponse, ResponseKind};

/// Everything that can go wrong when sending a command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// There is no connection to CasparCG. The command was not sent.
    ///
    /// The library does not keep commands to send them after reconnecting: a late
    /// `PLAY` could go to air at the wrong time. The caller decides whether to retry.
    NotConnected,
    /// The connection was lost after sending the command and before receiving the
    /// response. It is unknown whether CasparCG executed it.
    Disconnected,
    /// CasparCG did not answer within the timeout. It is unknown whether it executed the command.
    Timeout,
    /// The command cannot be sent as it is, for example because it contains a
    /// line break.
    InvalidCommand(String),
    /// Writing to the connection failed.
    Io(String),
    /// CasparCG answered with an error code (4xx or 5xx).
    Command(CommandError),
    /// CasparCG answered successfully, but the data could not be parsed.
    Parse { message: String, response: RawResponse },
    /// The client has already been closed.
    Closed,
}

/// An error response from CasparCG to a command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandError {
    /// The text of the command that was sent, without the `REQ` prefix.
    pub command: String,
    /// The full response.
    pub response: RawResponse,
}

impl CommandError {
    pub fn code(&self) -> u16 {
        self.response.code
    }

    pub fn kind(&self) -> ResponseKind {
        self.response.kind()
    }

    /// `404`: the file does not exist.
    pub fn is_not_found(&self) -> bool {
        self.response.code == 404
    }

    /// `504`: the CasparCG command queue is full; wait before trying
    /// again.
    pub fn is_queue_overflow(&self) -> bool {
        self.response.code == 504
    }
}

impl fmt::Display for CommandError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "CasparCG answered {} {}", self.response.code, self.response.text)?;
        if let Some(message) = self.response.message() {
            write!(f, " ({message})")?;
        }
        write!(f, " a `{}`", self.command)
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::NotConnected => f.write_str("not connected to CasparCG"),
            Error::Disconnected => f.write_str("the connection was lost before the response arrived"),
            Error::Timeout => f.write_str("CasparCG did not answer in time"),
            Error::InvalidCommand(why) => write!(f, "invalid command: {why}"),
            Error::Io(why) => write!(f, "network error: {why}"),
            Error::Command(error) => error.fmt(f),
            Error::Parse { message, response } => {
                write!(
                    f,
                    "could not parse the response {} {}: {message}",
                    response.code, response.text
                )
            }
            Error::Closed => f.write_str("the client is closed"),
        }
    }
}

impl std::error::Error for Error {}

impl Error {
    /// Returns the command error, if this is one.
    pub fn as_command(&self) -> Option<&CommandError> {
        match self {
            Error::Command(error) => Some(error),
            _ => None,
        }
    }

    /// The CasparCG response code, if the error comes from a response.
    pub fn code(&self) -> Option<u16> {
        self.as_command().map(CommandError::code)
    }
}
