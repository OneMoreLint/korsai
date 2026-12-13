//! A dependency outside the workspace: error types built from text or from an error.

use std::error::Error;
use std::fmt;

#[derive(Debug)]
struct Message(String);

impl fmt::Display for Message {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl Error for Message {}

/// Holds its cause: made from text by `Kind::custom_str`, from an error by `Kind::custom`.
#[derive(Debug)]
pub struct Failure {
    cause: Box<dyn Error + Send + Sync>,
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "failure: {}", self.cause)
    }
}

impl Error for Failure {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        Some(self.cause.as_ref())
    }
}

pub struct Kind;

impl Kind {
    pub fn custom_str(message: &str) -> Failure {
        Self::custom(Message(message.to_owned()))
    }

    pub fn custom(err: impl Error + Send + Sync + 'static) -> Failure {
        Failure { cause: Box::new(err) }
    }
}

/// Holds its cause: `Wrapped::message(text)` or `Wrapped::new(err)`.
#[derive(Debug)]
pub struct Wrapped {
    cause: Box<dyn Error + Send + Sync>,
}

impl Wrapped {
    pub fn message(text: String) -> Self {
        Self::new(Message(text))
    }

    pub fn new<E: Into<Box<dyn Error + Send + Sync>>>(err: E) -> Self {
        Self { cause: err.into() }
    }
}

impl fmt::Display for Wrapped {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "wrapped: {}", self.cause)
    }
}

impl Error for Wrapped {}

/// Only text: made from a message or from anything displayable.
#[derive(Debug)]
pub struct Text(String);

impl Text {
    pub fn from_message(text: &str) -> Self {
        Text(text.to_owned())
    }

    pub fn custom<T: fmt::Display>(value: T) -> Self {
        Text(value.to_string())
    }
}

impl fmt::Display for Text {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl Error for Text {}
