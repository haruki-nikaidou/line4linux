use std::fmt;

use serde::{Deserialize, Serialize};

/// Wraps a secret or a message body so that it never reaches a log.
///
/// `Debug` and `Display` print `<redacted>`; the value is reachable only through
/// [`Redacted::expose`] or [`Redacted::into_inner`]. Serde is transparent, so a
/// `Redacted<T>` crosses IPC exactly like `T` (hard rule 4 in AGENTS.md: the login PIN
/// may cross IPC but is never logged).
#[derive(Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Redacted<T>(T);

impl<T> Redacted<T> {
    /// Wraps a value.
    pub const fn new(value: T) -> Self {
        Redacted(value)
    }

    /// Borrows the secret. Call sites are the places to audit.
    pub const fn expose(&self) -> &T {
        &self.0
    }

    /// Unwraps the secret. Call sites are the places to audit.
    pub fn into_inner(self) -> T {
        self.0
    }
}

impl<T> From<T> for Redacted<T> {
    fn from(value: T) -> Self {
        Redacted(value)
    }
}

impl<T> fmt::Debug for Redacted<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("<redacted>")
    }
}

impl<T> fmt::Display for Redacted<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("<redacted>")
    }
}

#[cfg(test)]
mod tests {
    use super::Redacted;

    #[test]
    fn formatting_hides_the_value() {
        let secret = Redacted::new(String::from("synthetic-token-123"));
        assert_eq!(format!("{secret:?}"), "<redacted>");
        assert_eq!(format!("{secret}"), "<redacted>");
        assert_eq!(format!("{:?}", Some(&secret)), "Some(<redacted>)");
        assert_eq!(secret.expose(), "synthetic-token-123");
    }
}
