//! Whom a local socket belongs to.
//!
//! The sockets have known names in `/tmp`, where every account can create
//! files. A client looks at the path first, to say what is wrong with it. The
//! check that counts is the user of the other end of the connection: the path
//! can change between a look and a connect. A server asks the same of its
//! clients.

use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::fs::{FileTypeExt, MetadataExt};
use std::os::unix::net::UnixStream;
use std::path::Path;

/// Why a socket is not used.
#[derive(Debug)]
struct Refused(String);

impl std::fmt::Display for Refused {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(out, "Not connected: {}", self.0)
    }
}

impl std::error::Error for Refused {}

fn refuse(why: String) -> io::Error {
    io::Error::new(io::ErrorKind::PermissionDenied, Refused(why))
}

/// Whether `error` says that a socket is not to be used, rather than that
/// nothing answers there.
pub fn refused(error: &io::Error) -> bool {
    error.get_ref().is_some_and(|inner| inner.is::<Refused>())
}

/// The user this process acts for.
pub(crate) fn own_uid() -> u32 {
    // SAFETY: `geteuid` has no preconditions.
    unsafe { libc::geteuid() }
}

/// Connects to the socket at `path` of this user.
pub(crate) fn connect(path: &Path) -> io::Result<UnixStream> {
    check_path(path, own_uid())?;
    let stream = UnixStream::connect(path)?;
    check_peer(&stream, path, own_uid())?;
    Ok(stream)
}

/// Refuses a path that is not a socket of the user `uid`. A path that does not
/// exist is [`io::ErrorKind::NotFound`].
pub fn check_path(path: &Path, uid: u32) -> io::Result<()> {
    let found = std::fs::symlink_metadata(path)?;
    let at = path.display();
    if found.uid() != uid {
        Err(refuse(format!("{at} belongs to another user.")))
    } else if found.file_type().is_symlink() {
        Err(refuse(format!("{at} is a symbolic link.")))
    } else if !found.file_type().is_socket() {
        Err(refuse(format!("{at} is not a socket.")))
    } else {
        Ok(())
    }
}

/// Refuses a connection whose other end does not run as the user `uid`.
/// `path` is the socket of the connection, for the message.
pub fn check_peer(stream: &UnixStream, path: &Path, uid: u32) -> io::Result<()> {
    let (mut peer, mut group) = (0, 0);
    // SAFETY: the descriptor is open for as long as `stream`, and both
    // pointers are to local integers.
    if unsafe { libc::getpeereid(stream.as_raw_fd(), &mut peer, &mut group) } != 0 {
        return Err(io::Error::last_os_error());
    }
    if peer != uid {
        return Err(refuse(format!(
            "the program listening at {} runs as another user.",
            path.display()
        )));
    }
    Ok(())
}
