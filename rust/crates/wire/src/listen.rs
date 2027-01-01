//! Unix sockets for clients on the same machine. MySQL's clients use one when they are told to
//! connect to "localhost".

use crate::link::Link;
use socket2::{Domain, SockAddr, Socket, Type};
use std::fs::{self, File, OpenOptions, Permissions, TryLockError};
use std::io;
use std::os::fd::OwnedFd;
use std::os::unix::fs::{FileTypeExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use tokio::net::UnixListener;

/// How long a path can be: that of `sockaddr_un` without the final zero.
const LONGEST: usize = 107;

/// A Unix socket to listen on. Its file goes when it is dropped.
pub struct SocketFile {
    listener: UnixListener,
    path: PathBuf,
    /// Device and inode, to know the file again.
    file: (u64, u64),
    /// Locked as long as it is open.
    _lock: File,
}

fn failed(what: String) -> io::Error {
    io::Error::other(what)
}

fn identity(m: &fs::Metadata) -> (u64, u64) {
    (m.dev(), m.ino())
}

impl SocketFile {
    /// Listens on a socket. A file that a server has left there when it was killed is replaced.
    /// Anything else stays: a socket that somebody listens on, and files of other kinds. `mode`
    /// is who may connect, which on Linux takes the right to write.
    pub fn listen(path: &Path, mode: u32) -> io::Result<SocketFile> {
        let path = std::path::absolute(path)?;
        let shown = path.display();
        let size = path.as_os_str().len();
        if size > LONGEST {
            return Err(failed(format!(
                "the path of the socket {shown} has {size} bytes, but the system allows {LONGEST}"
            )));
        }
        // Of two servers that start at the same moment, one must not remove the socket of the
        // other.
        let lock = lock(&lock_path(&path))?;
        let listen = || {
            remove_stale(&path)?;
            let socket = Socket::new(Domain::UNIX, Type::STREAM, None)?;
            socket.set_nonblocking(true)?;
            // The file gets the mode of the descriptor, less the umask, so there is no moment at
            // which more may connect than should.
            let socket = File::from(OwnedFd::from(socket));
            socket.set_permissions(Permissions::from_mode(mode))?;
            let socket = Socket::from(OwnedFd::from(socket));
            socket.bind(&SockAddr::unix(&path)?)?;
            fs::set_permissions(&path, Permissions::from_mode(mode))?;
            socket.listen(BACKLOG)?;
            let listener = UnixListener::from_std(OwnedFd::from(socket).into())?;
            Ok((listener, identity(&fs::symlink_metadata(&path)?)))
        };
        match listen() {
            Ok((listener, file)) => Ok(SocketFile {
                listener,
                path,
                file,
                _lock: lock,
            }),
            Err(e) => {
                let _ = fs::remove_file(lock_path(&path));
                Err(e)
            }
        }
    }

    pub async fn accept(&self) -> io::Result<Link> {
        Ok(Link::unix(self.listener.accept().await?.0))
    }
}

/// How many clients can wait to be accepted. The system may allow fewer.
const BACKLOG: i32 = 4096;

impl Drop for SocketFile {
    fn drop(&mut self) {
        if fs::symlink_metadata(&self.path).is_ok_and(|m| identity(&m) == self.file) {
            let _ = fs::remove_file(&self.path);
        }
        let _ = fs::remove_file(lock_path(&self.path));
    }
}

fn lock_path(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(".lock");
    name.into()
}

/// Locks a file, which it creates. The lock ends with the process, however that ends.
fn lock(path: &Path) -> io::Result<File> {
    loop {
        let f = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open(path)?;
        match f.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => {
                return Err(failed(format!(
                    "another server has locked {}",
                    path.display()
                )));
            }
            Err(TryLockError::Error(e)) => return Err(e),
        }
        // Whoever had it before may have removed the file in the meantime.
        let mine = identity(&f.metadata()?);
        if fs::symlink_metadata(path).is_ok_and(|m| identity(&m) == mine) {
            return Ok(f);
        }
    }
}

/// Removes a socket on which nobody listens.
fn remove_stale(path: &Path) -> io::Result<()> {
    let shown = path.display();
    match fs::symlink_metadata(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
        Ok(m) if !m.file_type().is_socket() => {
            return Err(failed(format!("{shown} exists and is no socket")));
        }
        Ok(_) => {}
    }
    match UnixStream::connect(path) {
        Ok(_) => Err(failed(format!("another server listens on {shown}"))),
        Err(e) if e.kind() == io::ErrorKind::ConnectionRefused => fs::remove_file(path),
        // Such as a full queue, or no permission to find out.
        Err(e) => Err(failed(format!(
            "cannot tell whether {shown} is in use: {e}"
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn socket_files() {
        let dir = std::env::temp_dir().join(format!("fundb-wire-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("s");
        let s = SocketFile::listen(&path, 0o600).unwrap();
        assert_eq!(fs::metadata(&path).unwrap().mode() & 0o777, 0o600);
        assert!(SocketFile::listen(&path, 0o600).is_err());
        let client = UnixStream::connect(&path).unwrap();
        assert!(s.accept().await.unwrap().is_unix());
        drop((s, client));
        assert!(fs::read_dir(&dir).unwrap().next().is_none());
        // Left by somebody who was killed.
        drop(std::os::unix::net::UnixListener::bind(&path).unwrap());
        assert!(path.exists());
        drop(SocketFile::listen(&path, 0o666).unwrap());
        fs::write(&path, "data").unwrap();
        assert!(SocketFile::listen(&path, 0o600).is_err());
        assert!(path.exists() && !lock_path(&path).exists());
        fs::remove_dir_all(&dir).unwrap();
    }
}
