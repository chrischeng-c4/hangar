//! The folder that the shell of a tab is in. It is asked of the system, so
//! that every shell works without setup.

use std::ffi::OsString;
use std::os::unix::ffi::OsStringExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// The time between two reads of a folder while output keeps coming.
pub(crate) const INTERVAL: Duration = Duration::from_millis(100);

/// The current folder of the process `pid`. `None` when the system cannot
/// say, for example after the process ended.
pub(crate) fn of_process(pid: u32) -> Option<PathBuf> {
    let pid = libc::pid_t::try_from(pid).ok()?;
    // SAFETY: all zeros is a value of this plain C struct.
    let mut info: libc::proc_vnodepathinfo = unsafe { std::mem::zeroed() };
    let size = libc::c_int::try_from(std::mem::size_of_val(&info)).ok()?;
    // SAFETY: the buffer is `size` bytes long.
    let read = unsafe {
        libc::proc_pidinfo(
            pid,
            libc::PROC_PIDVNODEPATHINFO,
            0,
            (&raw mut info).cast(),
            size,
        )
    };
    if read != size {
        return None;
    }
    let path = info.pvi_cdir.vip_path.iter().flatten();
    let bytes: Vec<u8> = path.map(|&c| c as u8).take_while(|&b| b != 0).collect();
    (!bytes.is_empty()).then(|| PathBuf::from(OsString::from_vec(bytes)))
}

/// `folder` as the window writes it: `~` stands for `home`. A control
/// character, which a folder name may hold, becomes `?`.
pub(crate) fn shown(folder: &Path, home: Option<&Path>) -> String {
    let under_home = home.and_then(|home| folder.strip_prefix(home).ok());
    let text = match under_home {
        Some(rest) if rest.as_os_str().is_empty() => "~".to_owned(),
        Some(rest) => format!("~/{}", rest.to_string_lossy()),
        None => folder.to_string_lossy().into_owned(),
    };
    text.replace(char::is_control, "?")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_home_part_of_a_path_is_a_tilde() {
        let home = Some(Path::new("/Users/a"));
        let shown = |folder: &str| shown(Path::new(folder), home);
        assert_eq!(shown("/Users/a"), "~");
        assert_eq!(shown("/Users/a/dev/中文"), "~/dev/中文");
        assert_eq!(shown("/Users/ab"), "/Users/ab");
        assert_eq!(shown("/"), "/");
        assert_eq!(shown("/tmp/a\nb"), "/tmp/a?b");
    }

    #[test]
    fn a_process_that_is_not_there_has_no_folder() {
        assert_eq!(of_process(u32::MAX), None);
        assert_eq!(of_process(std::process::id()), std::env::current_dir().ok());
    }
}
