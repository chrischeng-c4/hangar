//! The id of a tab that stays the same across restarts: a version 4 UUID, and
//! the one way the CLI, the MCP tools and the control plane read a tab `<id>`.

use std::ffi::OsString;

use crate::live::SessionId;

/// The environment variable that tells a program which tab it runs in.
pub(crate) const VARIABLE: &str = crate::names::var!("TAB_ID");

/// What names a tab: its number, which can change after a restart, or its id.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum TabRef {
    Number(SessionId),
    Id(String),
}

impl TabRef {
    pub(crate) fn parse(raw: &str) -> Option<Self> {
        match raw.parse() {
            Ok(number) => Some(Self::Number(number)),
            Err(_) => normalized(raw).map(Self::Id),
        }
    }
}

/// `raw` as a tab id is written, when it has the form of a UUID.
pub(crate) fn normalized(raw: &str) -> Option<String> {
    let well_formed = raw.len() == 36
        && raw.bytes().enumerate().all(|(at, byte)| match at {
            8 | 13 | 18 | 23 => byte == b'-',
            _ => byte.is_ascii_hexdigit(),
        });
    well_formed.then(|| raw.to_ascii_lowercase())
}

/// A new random id.
pub(crate) fn new() -> String {
    let mut bytes = [0u8; 16];
    // SAFETY: the pointer and the length are those of the buffer.
    unsafe { libc::arc4random_buf(bytes.as_mut_ptr().cast(), bytes.len()) };
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let mut id = String::with_capacity(36);
    for (at, byte) in bytes.iter().enumerate() {
        if matches!(at, 4 | 6 | 8 | 10) {
            id.push('-');
        }
        id.push_str(&format!("{byte:02x}"));
    }
    id
}

/// Makes `id` the only tab id in the environment `env`.
pub(crate) fn set_in(env: &mut Vec<(OsString, OsString)>, id: &str) {
    env.retain(|(key, _)| key != VARIABLE);
    env.push((VARIABLE.into(), id.into()));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_id_is_a_version_4_uuid() {
        let id = new();
        assert_eq!(normalized(&id), Some(id.clone()));
        assert_eq!(&id[14..15], "4");
        assert!(matches!(&id[19..20], "8" | "9" | "a" | "b"), "{id}");
        assert_ne!(id, new());
    }

    #[test]
    fn a_tab_is_named_by_its_number_or_its_id() {
        assert_eq!(TabRef::parse("19"), Some(TabRef::Number(19)));
        assert_eq!(
            TabRef::parse("ABCDEF01-2345-4789-ABCD-EF0123456789"),
            Some(TabRef::Id(
                "abcdef01-2345-4789-abcd-ef0123456789".to_owned()
            ))
        );
        for other in [
            "",
            "api",
            "-1",
            "abcdef01-2345-4789-abcd-ef012345678",
            "abcdef012-345-4789-abcd-ef0123456789",
            "gbcdef01-2345-4789-abcd-ef0123456789",
        ] {
            assert_eq!(TabRef::parse(other), None, "{other}");
        }
    }
}
