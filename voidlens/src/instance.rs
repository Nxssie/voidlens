//! One Void Lens per data folder. The first instance holds an exclusive `flock` on `instance.lock`
//! and listens on a socket; a second one finds the lock taken, asks the first to raise its window
//! and exits. Two instances would draw two overlays over the game, each over the other.
//!
//! The socket lives in `$XDG_RUNTIME_DIR`, named after the data folder, because a socket path
//! may not exceed 107 bytes and a data folder can be longer than that.

use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    os::{
        fd::AsRawFd,
        unix::net::{UnixListener, UnixStream},
    },
    path::{Path, PathBuf},
    time::Duration,
};

use sha2::{Digest, Sha256};

const LOCK: &str = "instance.lock";
const SHOW: &[u8] = b"show\n";

/// `$XDG_RUNTIME_DIR/voidlens-<16 hex of the data folder>.sock`, or the data folder itself when
/// there is no runtime folder.
fn socket(data: &Path) -> PathBuf {
    let hash = Sha256::digest(data.as_os_str().as_encoded_bytes());
    let name = format!(
        "voidlens-{}.sock",
        hash[..8]
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>()
    );
    std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .filter(|dir| dir.is_absolute() && dir.is_dir())
        .unwrap_or_else(|| data.into())
        .join(name)
}

pub enum Claim {
    /// This process is the instance. Keep it alive for as long as the process runs.
    First(Instance),
    /// Another process is the instance and was asked to raise its window.
    Handed,
}

pub struct Instance {
    _lock: File,
    /// None when the socket could not be bound: the lock still keeps a second copy out, it only
    /// exits without raising this one.
    listener: Option<UnixListener>,
}

pub fn claim(data: &Path) -> io::Result<Claim> {
    let lock = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(data.join(LOCK))?;
    // SAFETY: flock only reads the descriptor, which `lock` owns for the whole call.
    if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        let error = io::Error::last_os_error();
        if error.raw_os_error() != Some(libc::EWOULDBLOCK) {
            return Err(error);
        }
        // The other instance may still be starting and not listen yet; it raises its own
        // window anyway, so a failed knock is not worth more than a log line.
        if let Err(error) = knock(data) {
            log::warn!("Otra instancia de Void Lens tiene el candado y no responde: {error}");
        }
        return Ok(Claim::Handed);
    }
    let socket = socket(data);
    // Only a holder of the lock binds, so a socket file here is left over from a crash.
    let _ = fs::remove_file(&socket);
    let listener = UnixListener::bind(&socket)
        .inspect_err(|error| {
            log::warn!("No se pudo abrir {}: {error}", socket.display());
        })
        .ok();
    Ok(Claim::First(Instance {
        _lock: lock,
        listener,
    }))
}

fn knock(data: &Path) -> io::Result<()> {
    let mut stream = UnixStream::connect(socket(data))?;
    stream.set_write_timeout(Some(Duration::from_secs(2)))?;
    stream.write_all(SHOW)
}

impl Instance {
    /// Answer later instances from a thread: each knock arrives as one `()`. The lock stays held
    /// by the thread, so it lasts until the process exits.
    pub fn serve(self) -> async_channel::Receiver<()> {
        let (tx, rx) = async_channel::unbounded();
        std::thread::Builder::new()
            .name("voidlens-instance".into())
            .spawn(move || {
                let Self { _lock, listener } = self;
                let Some(listener) = listener else {
                    // Hold the lock until the process exits.
                    loop {
                        std::thread::park();
                    }
                };
                for stream in listener.incoming() {
                    let Ok(mut stream) = stream else { continue };
                    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                    let mut word = [0; SHOW.len()];
                    if stream.read_exact(&mut word).is_ok()
                        && word == SHOW
                        && tx.send_blocking(()).is_err()
                    {
                        break;
                    }
                }
            })
            .expect("hilo de instancia");
        rx
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn a_second_claim_raises_the_first() {
        let data = std::env::temp_dir().join(format!("voidlens-instance-{}", std::process::id()));
        let _ = fs::remove_dir_all(&data);
        fs::create_dir_all(&data).unwrap();
        // A socket left by a crash does not stop the next start.
        fs::write(socket(&data), b"").unwrap();
        let Claim::First(first) = claim(&data).unwrap() else {
            panic!("la primera instancia debe quedarse el candado");
        };
        let knocks = first.serve();
        assert!(matches!(claim(&data).unwrap(), Claim::Handed));
        assert_eq!(knocks.recv_blocking(), Ok(()));
        let _ = fs::remove_file(socket(&data));
        let _ = fs::remove_dir_all(data);
    }
}
