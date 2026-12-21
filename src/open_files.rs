//! How many files `hangard` may have open. See `docs/open-files.md`.

use std::io;
use std::process::Command;

/// Raises the soft limit of this process. Call it once, before the first
/// program is started.
pub fn raise() -> io::Result<()> {
    Ok(())
}

/// Lets `command` start with the limit that this process had before [`raise`].
pub fn restore(_command: &mut Command) {}

/// The limit to set in place of `limit`, or `None` when it stays as it is.
fn raised(_limit: libc::rlimit) -> Option<libc::rlimit> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn soft_after(soft: u64, hard: u64) -> Option<u64> {
        let limit = libc::rlimit {
            rlim_cur: soft,
            rlim_max: hard,
        };
        raised(limit).map(|new| {
            assert_eq!(new.rlim_max, hard, "the hard limit is not changed");
            new.rlim_cur
        })
    }

    #[test]
    fn the_soft_limit_of_an_app_is_raised() {
        assert_eq!(soft_after(256, libc::RLIM_INFINITY), Some(1_024));
        assert_eq!(soft_after(256, 1_000_000), Some(1_024));
    }

    #[test]
    fn the_hard_limit_is_the_most() {
        assert_eq!(soft_after(256, 512), Some(512));
        assert_eq!(soft_after(256, 256), None);
    }

    #[test]
    fn a_higher_limit_is_not_lowered() {
        assert_eq!(soft_after(1_024, libc::RLIM_INFINITY), None);
        assert_eq!(soft_after(1_048_576, libc::RLIM_INFINITY), None);
        assert_eq!(soft_after(libc::RLIM_INFINITY, libc::RLIM_INFINITY), None);
    }
}
