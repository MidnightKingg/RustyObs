//! What goes wrong, in words.

use std::fmt;

#[derive(Clone, PartialEq, Debug)]
pub struct Error(String);

pub type Result<T> = std::result::Result<T, Error>;

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Error {}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        let text = e.to_string();
        // The number says nothing that the words do not.
        Self(text.split(" (os error").next().unwrap_or_default().to_owned())
    }
}

/// What went wrong, without a full stop.
pub fn say(e: &Error) -> String {
    e.0.trim().trim_end_matches('.').to_owned()
}

pub(crate) fn wrong(why: impl fmt::Display) -> Error {
    Error(why.to_string())
}
