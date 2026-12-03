//! A string that must never leak through `Debug`, logs or `config show`.

use std::fmt;

use serde::{Deserialize, Serialize};

/// Placeholder printed instead of a real secret.
pub const REDACTED: &str = "<redacted>";

/// Wrapper around an API key.
///
/// Serializes as the raw string (the config file needs the real value), but
/// `Debug` never prints it. Use [`Secret::expose`] only at the point of use.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Secret(String);

impl Secret {
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    /// Returns the raw secret. Call only when sending it to its provider.
    pub fn expose(&self) -> &str {
        &self.0
    }

    pub fn is_empty(&self) -> bool {
        self.0.trim().is_empty()
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret(<redacted>)")
    }
}
