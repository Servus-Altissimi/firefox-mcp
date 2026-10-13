use std::fmt;

/// Failure of a call to Firefox.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// Firefox or the broker could not be reached or started.
    Connect(String),
    /// The connection dropped before the answer arrived.
    Closed,
    /// No answer in time.
    Timeout { method: String, ms: u64 },
    /// Firefox answered with a WebDriver error code and message.
    Remote { error: String, message: String },
}

impl Error {
    pub fn remote(error: &str, message: impl Into<String>) -> Self {
        Error::Remote { error: error.into(), message: message.into() }
    }

    /// The WebDriver error code, if Firefox sent one.
    pub fn code(&self) -> Option<&str> {
        match self {
            Error::Remote { error, .. } => Some(error),
            _ => None,
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Connect(e) => write!(f, "cannot reach Firefox: {e}"),
            Error::Closed => {
                write!(f, "the connection to Firefox closed (was the browser closed?); retry to reconnect")
            }
            Error::Timeout { method, ms } => write!(f, "Firefox did not answer {method} within {ms} ms"),
            Error::Remote { error, message } => write!(f, "{error}: {message}"),
        }
    }
}

impl std::error::Error for Error {}
