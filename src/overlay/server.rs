//! The socket the overlay is told things on.

use crate::ipc::{OverlayMessage, get_overlay_socket_path, read_frame, runtime_dir};
use std::fs::File;
use std::os::fd::AsRawFd;
use std::os::unix::net::UnixListener;
use std::path::Path;
use std::time::{Duration, Instant};

pub(super) struct Server {
    listener: UnixListener,
    /// Held for as long as the listener lives, so there is only one overlay.
    lock: File,
}

impl Server {
    /// None if an overlay is running already.
    pub(super) fn claim() -> Result<Option<Self>, String> {
        Self::claim_at(&get_overlay_socket_path(), &runtime_dir().join("scythe-overlay.lock"))
    }

    fn claim_at(socket: &Path, lock: &Path) -> Result<Option<Self>, String> {
        let failed = |e: std::io::Error| format!("cannot listen on {}: {}", socket.display(), e);
        let lock = File::options().create(true).truncate(false).write(true).open(lock).map_err(failed)?;
        if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
            return Ok(None);
        }
        // With the lock held, a socket that exists was left by a crash.
        let _ = std::fs::remove_file(socket);
        let listener = UnixListener::bind(socket).map_err(failed)?;
        Ok(Some(Self { listener, lock }))
    }

    /// Hands every message on, with the moment it came. Ends when `forward`
    /// returns false.
    pub(super) fn listen(self, forward: impl Fn(OverlayMessage, Instant) -> bool + Send + 'static) {
        let Self { listener, lock } = self;
        std::thread::spawn(move || {
            let _held = lock;
            for connection in listener.incoming() {
                let at = Instant::now();
                let Ok(mut connection) = connection else { continue };
                // A sender that hangs must not block the ones after it.
                let _ = connection.set_read_timeout(Some(Duration::from_millis(500)));
                let message = read_frame(&mut connection).ok().and_then(|frame| serde_json::from_slice(&frame).ok());
                if let Some(message) = message
                    && !forward(message, at)
                {
                    return;
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ipc::write_frame;
    use std::os::unix::net::UnixStream;

    #[test]
    fn test_there_is_one_overlay_and_it_gets_the_messages() {
        let dir = std::env::temp_dir().join(format!("scythe-overlay-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (socket, lock) = (dir.join("socket"), dir.join("lock"));
        // What a crashed overlay leaves behind.
        drop(UnixListener::bind(&socket).unwrap());

        let server = Server::claim_at(&socket, &lock).unwrap().expect("a leftover socket stopped the overlay");
        let (got, messages) = std::sync::mpsc::channel();
        server.listen(move |message, _| got.send(message).is_ok());
        assert!(Server::claim_at(&socket, &lock).unwrap().is_none(), "two overlays at once");

        // Closing without a word must not end the listener.
        drop(UnixStream::connect(&socket).unwrap());
        let mut connection = UnixStream::connect(&socket).unwrap();
        write_frame(&mut connection, &serde_json::to_vec(&OverlayMessage::Toggle).unwrap()).unwrap();
        let got = messages.recv_timeout(Duration::from_secs(5));
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(got, Ok(OverlayMessage::Toggle));
    }
}
