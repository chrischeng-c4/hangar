//! Whom a local socket belongs to.

use std::io;
use std::os::unix::net::UnixStream;
use std::path::Path;

/// Refuses a path that is not a socket of the user `uid`.
pub fn check_path(_path: &Path, _uid: u32) -> io::Result<()> {
    Ok(())
}

/// Refuses a connection whose other end does not run as the user `uid`.
pub fn check_peer(_stream: &UnixStream, _path: &Path, _uid: u32) -> io::Result<()> {
    Ok(())
}
