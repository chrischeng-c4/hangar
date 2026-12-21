//! How many files `rustermd` may have open. See `docs/open-files.md`.

use std::io;
use std::os::unix::process::CommandExt;
use std::process::Command;
use std::sync::OnceLock;

/// Enough for about 338 tabs, which keep three files open each.
const WANTED: libc::rlim_t = 1_024;

/// The limit this process was started with, once it was raised.
static STARTED_WITH: OnceLock<libc::rlimit> = OnceLock::new();

/// Raises the soft limit of this process. Call it once, before the first
/// program is started.
pub fn raise() -> io::Result<()> {
    let mut limit = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    // SAFETY: the pointer is to a valid `rlimit`.
    if unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &mut limit) } != 0 {
        return Err(io::Error::last_os_error());
    }
    if let Some(new) = raised(limit) {
        // SAFETY: as above.
        if unsafe { libc::setrlimit(libc::RLIMIT_NOFILE, &new) } != 0 {
            return Err(io::Error::last_os_error());
        }
        let _ = STARTED_WITH.set(limit);
    }
    if limit.rlim_max < WANTED {
        return Err(io::Error::other(format!(
            "the hard limit is {}",
            limit.rlim_max
        )));
    }
    Ok(())
}

/// Lets `command` start with the limit that this process had before [`raise`].
pub fn restore(command: &mut Command) {
    let Some(&limit) = STARTED_WITH.get() else {
        return;
    };
    // SAFETY: the closure only makes a system call, which is allowed between
    // fork and exec.
    unsafe {
        command.pre_exec(move || {
            if libc::setrlimit(libc::RLIMIT_NOFILE, &limit) != 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
}

/// The limit to set in place of `limit`, or `None` when it stays as it is.
fn raised(limit: libc::rlimit) -> Option<libc::rlimit> {
    let soft = WANTED.min(limit.rlim_max);
    (limit.rlim_cur < soft).then_some(libc::rlimit {
        rlim_cur: soft,
        ..limit
    })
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
