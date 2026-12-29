//! One app per database: the first to start holds an exclusive lock on a
//! file beside it, and a later one asks the first over loopback to show its
//! window, then leaves. The OS drops the lock with the process, so a crash
//! leaves nothing stale behind.

use std::fs::{File, TryLockError};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::path::Path;
use std::time::Duration;

const LOCK_FILE: &str = "instance.lock";
/// Apart from the lock file: Windows lets no other process read a locked one.
const PORT_FILE: &str = "instance.port";
const SHOW: &str = "mascate show\n";
const SHOWN: &str = "mascate ok\n";
const ANSWER_WITHIN: Duration = Duration::from_secs(1);
/// The first app may have taken the lock an instant ago and not said its
/// port yet.
const TRIES: u32 = 20;
const BETWEEN_TRIES: Duration = Duration::from_millis(100);

/// What a start found.
pub enum Claim {
    /// No other app runs on this folder. Keep the value for as long as the
    /// app runs: dropping it lets another one start.
    First(Instance),
    /// Another one runs; `shown` says whether it answered the ask to come
    /// forward.
    Running { shown: bool },
}

pub struct Instance {
    _lock: File,
}

/// Claims `folder` for this process, or asks the app that has it to show
/// itself.
pub fn claim_instance(folder: &Path) -> io::Result<Claim> {
    std::fs::create_dir_all(folder)?;
    let lock = File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(folder.join(LOCK_FILE))?;
    match lock.try_lock() {
        Ok(()) => Ok(Claim::First(Instance { _lock: lock })),
        Err(TryLockError::WouldBlock) => Ok(Claim::Running {
            shown: ask_to_show(&folder.join(PORT_FILE)),
        }),
        Err(TryLockError::Error(error)) => Err(error),
    }
}

impl Instance {
    /// Calls `show`, from a thread of its own, each time a later start asks
    /// for the window. `folder` is the one claimed.
    pub fn on_show(&self, folder: &Path, show: impl Fn() + Send + 'static) -> io::Result<()> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
        std::fs::write(
            folder.join(PORT_FILE),
            listener.local_addr()?.port().to_string(),
        )?;
        std::thread::Builder::new()
            .name("single-instance".into())
            .spawn(move || {
                for stream in listener.incoming().flatten() {
                    // A caller that says anything else, or nothing, is
                    // dropped: only the window comes forward, never more.
                    if answer(stream).is_ok() {
                        show();
                    }
                }
            })?;
        Ok(())
    }
}

fn answer(mut stream: TcpStream) -> io::Result<()> {
    stream.set_read_timeout(Some(ANSWER_WITHIN))?;
    if read_line(&stream)? != SHOW {
        return Err(io::ErrorKind::InvalidData.into());
    }
    stream.write_all(SHOWN.as_bytes())
}

fn read_line(stream: &TcpStream) -> io::Result<String> {
    let mut line = String::new();
    BufReader::new(stream).take(64).read_line(&mut line)?;
    Ok(line)
}

fn ask_to_show(port_file: &Path) -> bool {
    for attempt in 0..TRIES {
        if attempt > 0 {
            std::thread::sleep(BETWEEN_TRIES);
        }
        if ask_once(port_file).unwrap_or(false) {
            return true;
        }
    }
    false
}

fn ask_once(port_file: &Path) -> io::Result<bool> {
    let Ok(port) = std::fs::read_to_string(port_file)?.trim().parse::<u16>() else {
        return Ok(false);
    };
    let address = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    let mut stream = TcpStream::connect_timeout(&address, ANSWER_WITHIN)?;
    stream.set_read_timeout(Some(ANSWER_WITHIN))?;
    stream.write_all(SHOW.as_bytes())?;
    Ok(read_line(&stream)? == SHOWN)
}
