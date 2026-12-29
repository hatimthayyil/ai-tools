//! The server's socket: where it is, and listening on it.

use std::{
    fs::{self, Permissions},
    io,
    os::unix::{
        fs::PermissionsExt,
        net::{UnixListener as StdListener, UnixStream},
    },
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, bail};
use listenfd::ListenFd;
use tokio::net::{UnixListener, UnixSocket};

/// How many connections may wait to be accepted.
const BACKLOG: u32 = 1024;

/// The socket of the server for `data_folder`. It is in the folder itself, so that a client needs
/// nothing else to find it. The system allows a socket's path about 100 bytes.
pub fn path(data_folder: &Path) -> PathBuf {
    data_folder.join("server.sock")
}

/// The socket that a service manager passed to this process, if one did. It must be the one at `path`,
/// where clients look. This changes the environment, so no other thread may run yet.
pub fn passed(path: &Path) -> Result<Option<StdListener>> {
    let Some(listener) = ListenFd::from_env()
        .take_unix_listener(0)
        .context("Cannot take the socket that the service manager passed")?
    else {
        return Ok(None);
    };
    let address = listener.local_addr()?;
    let is_ours = match address.as_pathname() {
        Some(at) => fs::canonicalize(at)? == fs::canonicalize(path)?,
        None => false,
    };
    if !is_ours {
        bail!(
            "The service manager passed a socket at {address:?}, but the one of this data folder is {}.",
            path.display()
        );
    }
    listener.set_nonblocking(true)?;
    Ok(Some(listener))
}

/// Listens on `path`, in place of a socket that a server left there. The caller holds the lock of
/// the data folder, so no other server of ours listens; it refuses where another program does.
///
/// The socket takes no connection before only its owner may open it. It stays behind when the server
/// ends: to remove it then could remove one that a service manager has put in its place meanwhile.
pub fn listen(path: &Path) -> Result<UnixListener> {
    match UnixStream::connect(path) {
        Ok(_) => bail!(
            "Another program listens on {}, such as the service manager, which starts a server by \
             itself: `ai server status` tells which.",
            path.display()
        ),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) if e.kind() == io::ErrorKind::ConnectionRefused => fs::remove_file(path)
            .with_context(|| format!("Cannot remove the old socket {}", path.display()))?,
        Err(e) => return Err(e).with_context(|| cannot(path)),
    }
    bound(path).with_context(|| cannot(path))
}

fn bound(path: &Path) -> io::Result<UnixListener> {
    let socket = UnixSocket::new_stream()?;
    socket.bind(path)?;
    fs::set_permissions(path, Permissions::from_mode(0o600))?;
    socket.listen(BACKLOG)
}

fn cannot(path: &Path) -> String {
    format!("Cannot listen on {}", path.display())
}
