//! The id of a Claude Code session.

use std::fmt;

/// A session id that is a bare UUID (8-4-4-4-12 hex digits), so it is safe
/// as a file name, as an argument and in a command line. Claude's files and
/// process arguments can hold any text: parse an id here before it goes to
/// one of those. Printed, it is the text it was parsed from.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct SessionId(String);

impl SessionId {
    /// `None` when `text` is anything but the UUID, spaces included.
    pub fn parse(text: &str) -> Option<Self> {
        let fits = text.len() == 36
            && text.bytes().enumerate().all(|(i, b)| match i {
                8 | 13 | 18 | 23 => b == b'-',
                _ => b.is_ascii_hexdigit(),
            });
        fits.then(|| Self(text.to_string()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for SessionId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "d2c1d5a4-7f3a-4b8b-9bb3-1e5c6f9a3b2d";

    #[test]
    fn a_bare_uuid_parses_and_prints_as_it_was() {
        let id = SessionId::parse(ID).unwrap();
        assert_eq!(id.as_str(), ID);
        assert_eq!(id.to_string(), ID);
        assert_eq!(Some(id), SessionId::parse(ID));
        assert_ne!(
            SessionId::parse(ID),
            SessionId::parse("00000000-7f3a-4b8b-9bb3-1e5c6f9a3b2d")
        );
    }

    #[test]
    fn anything_else_is_no_session_id() {
        for text in [
            "",
            "-c",
            "--continue",
            "../x",
            "$(x)",
            "x'; true; '",
            "d2c1d5a4-7f3a-4b8b-9bb3-1e5c6f9a3b2",
            "d2c1d5a4_7f3a_4b8b_9bb3_1e5c6f9a3b2d",
            "zzzzzzzz-7f3a-4b8b-9bb3-1e5c6f9a3b2d",
            "d2c1d5a4-7f3a-4b8b-9bb3-1e5c6f9a3b2d\n",
            " d2c1d5a4-7f3a-4b8b-9bb3-1e5c6f9a3b2d",
            "d2c1d5a4-7f3a-4b8b-9bb3-1e5c6f9a3b2d; true",
            "------------------------------------",
        ] {
            assert_eq!(SessionId::parse(text), None, "{text:?}");
        }
        assert_eq!(SessionId::parse(&"a".repeat(200)), None);
    }
}
