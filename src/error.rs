//! One error type for the whole app.

use std::fmt;

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug)]
pub enum Error {
    /// No MOZA base found on any serial port.
    NoDevice,

    /// The port exists but would not open. Usually permissions.
    Open {
        path: String,
        source: serialport::Error,
    },

    /// A value outside what the protocol can express.
    Range {
        what: &'static str,
        value: u32,
        max: u32,
    },

    /// A button that has not been mapped to an LED index yet.
    Unmapped,

    Serial(serialport::Error),
    Io(std::io::Error),
    Config(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::NoDevice => write!(
                f,
                "no MOZA device found. Is the base powered on and plugged in?\n\
                 Run `ets-to-moza ports` to see what serial ports exist."
            ),
            Error::Open { path, source } => write!(
                f,
                "could not open {path}: {source}\n\
                 If this is a permissions error, install Boxflat's udev rule or add \
                 yourself to the group that owns the port."
            ),
            Error::Range { what, value, max } => {
                write!(f, "{what} {value} is out of range (1-{max})")
            }
            Error::Unmapped => write!(
                f,
                "the indicator buttons have not been mapped to LED indices yet.\n\
                 Run `ets-to-moza identify` once to find them, then put the numbers \
                 in the config."
            ),
            Error::Serial(e) => write!(f, "serial error: {e}"),
            Error::Io(e) => write!(f, "{e}"),
            Error::Config(e) => write!(f, "config: {e}"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Error::Open { source, .. } => Some(source),
            Error::Serial(e) => Some(e),
            Error::Io(e) => Some(e),
            _ => None,
        }
    }
}

impl From<serialport::Error> for Error {
    fn from(e: serialport::Error) -> Self {
        Error::Serial(e)
    }
}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Error::Io(e)
    }
}
