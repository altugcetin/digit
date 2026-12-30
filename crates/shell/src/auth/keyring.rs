//! Opens GNOME Keyring's login keyring with the password PAM just took, the way its own PAM
//! module does: a request on the daemon's control socket. The running daemon stays, and with it
//! what apps have open.
use gtk::gio::{self, prelude::*};
use std::io::{self, Read, Write};
use std::os::fd::AsFd;
use std::os::unix::fs::{FileTypeExt, MetadataExt};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::{Duration, Instant};

/// GKD_CONTROL_OP_UNLOCK and GKD_CONTROL_RESULT_OK of its gkd-control-codes.h.
const UNLOCK: u32 = 1;
const OK: u32 = 0;
/// How long all of it takes at most: the screen waits for this.
const LIMIT: Duration = Duration::from_secs(2);

pub fn unlock(password: &[u8]) -> bool {
    let Some(dir) = std::env::var_os("XDG_RUNTIME_DIR").filter(|d| Path::new(d).is_absolute()) else { return false };
    ask(&Path::new(&dir).join("keyring/control"), password, LIMIT).unwrap_or(false)
}

fn ask(path: &Path, password: &[u8], limit: Duration) -> io::Result<bool> {
    let until = Instant::now() + limit;
    let mut stream = connect(path)?;
    let mut head = [0; 13];
    // A lone zero byte carries our credentials; the packet after it counts its own length.
    head[1..5].copy_from_slice(&(12 + password.len() as u32).to_be_bytes());
    head[5..9].copy_from_slice(&UNLOCK.to_be_bytes());
    head[9..].copy_from_slice(&(password.len() as u32).to_be_bytes());
    stream.set_write_timeout(Some(left(until)?))?;
    stream.write_all(&head)?;
    stream.set_write_timeout(Some(left(until)?))?;
    // Straight from the caller's buffer, which it wipes.
    stream.write_all(password)?;
    let mut reply = [0; 8];
    let mut n = 0;
    while n < reply.len() {
        stream.set_read_timeout(Some(left(until)?))?;
        match stream.read(&mut reply[n..]) {
            Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
            Ok(k) => n += k,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(reply[..4] == 8u32.to_be_bytes() && reply[4..] == OK.to_be_bytes())
}

fn left(until: Instant) -> io::Result<Duration> {
    until.checked_duration_since(Instant::now()).filter(|d| !d.is_zero()).ok_or_else(|| io::ErrorKind::TimedOut.into())
}

/// The daemon's socket, once both it and who listens on it are known to be this user's.
fn connect(path: &Path) -> io::Result<UnixStream> {
    let meta = std::fs::symlink_metadata(path)?;
    // SAFETY: takes nothing and can't fail.
    if !meta.file_type().is_socket() || meta.uid() != unsafe { libc::getuid() } {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    // Never waits on a full queue, as in `lock::process::observer`.
    let failed = |e: gtk::glib::Error| io::Error::other(e.to_string());
    let socket = gio::Socket::new(gio::SocketFamily::Unix, gio::SocketType::Stream, gio::SocketProtocol::Default).map_err(failed)?;
    socket.set_blocking(false);
    SocketExt::connect(&socket, &gio::UnixSocketAddress::new(path), gio::Cancellable::NONE).map_err(failed)?;
    socket.credentials().and_then(|c| c.is_same_user(&gio::Credentials::new())).map_err(failed)?;
    let stream = UnixStream::from(socket.as_fd().try_clone_to_owned()?);
    stream.set_nonblocking(false)?;
    Ok(stream)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::net::UnixListener;

    /// Runs `ask` against a daemon that reads `want` bytes and answers `reply`, or stays silent.
    fn against(reply: Option<[u32; 2]>) -> (io::Result<bool>, Vec<u8>, Duration) {
        let dir = std::env::temp_dir().join(format!("digit-keyring-{}", gtk::glib::uuid_string_random()));
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join("control");
        let listener = UnixListener::bind(&path).unwrap();
        let daemon = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut got = vec![0; 13 + 7];
            stream.read_exact(&mut got).unwrap();
            match reply {
                Some(words) => words.iter().for_each(|w| stream.write_all(&w.to_be_bytes()).unwrap()),
                // Until the other side gives up.
                None => { let _ = stream.read(&mut [0]); }
            }
            got
        });
        let start = Instant::now();
        let said = ask(&path, b"hunter2", Duration::from_millis(200));
        let took = start.elapsed();
        let got = daemon.join().unwrap();
        std::fs::remove_dir_all(dir).unwrap();
        (said, got, took)
    }

    #[test]
    fn the_password_goes_out_as_the_daemon_reads_it() {
        let (said, got, _) = against(Some([8, 0]));
        assert!(said.unwrap());
        assert_eq!(got, b"\0\0\0\0\x13\0\0\0\x01\0\0\0\x07hunter2");
    }

    #[test]
    fn a_keyring_with_another_password_stays_closed() {
        assert!(!against(Some([8, 1])).0.unwrap());
    }

    #[test]
    fn a_silent_or_missing_daemon_never_holds_up_unlocking() {
        let (said, _, took) = against(None);
        assert!(said.is_err() && took < Duration::from_secs(2));
        assert!(ask(Path::new("/nonexistent/keyring/control"), b"hunter2", LIMIT).is_err());
    }

    #[test]
    fn only_a_socket_gets_the_password() {
        let file = std::env::temp_dir().join(format!("digit-keyring-{}", gtk::glib::uuid_string_random()));
        std::fs::write(&file, "").unwrap();
        assert_eq!(ask(&file, b"hunter2", LIMIT).unwrap_err().kind(), io::ErrorKind::PermissionDenied);
        std::fs::remove_file(file).unwrap();
    }
}
