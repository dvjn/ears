// One ears per user. The first instance listens on a local socket (a Unix
// socket on Linux and macOS, a named pipe on Windows); a later `ears` or
// `ears toggle` passes its command to it and exits.

use std::io::{BufRead, BufReader, Write};

/// What a launch asks of the running instance.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    /// `ears toggle`: start or stop a dictation.
    Toggle,
    /// `ears`: open the main window.
    Show,
}

impl Command {
    pub fn from_args(mut args: impl Iterator<Item = String>) -> Command {
        match args.nth(1).as_deref() {
            Some("toggle") => Command::Toggle,
            _ => Command::Show,
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Command::Toggle => "toggle",
            Command::Show => "show",
        }
    }

    fn parse(line: &str) -> Option<Command> {
        match line.trim() {
            "toggle" => Some(Command::Toggle),
            "show" => Some(Command::Show),
            _ => None,
        }
    }
}

/// Hand `command` to a running instance. True when one took it.
pub fn forward(command: Command) -> bool {
    let Ok(mut conn) = imp::connect() else {
        return false;
    };
    writeln!(conn, "{}", command.as_str()).is_ok() && conn.flush().is_ok()
}

/// Become the instance: commands from later launches go to `on_command`,
/// from a thread of their own. Fails when the socket can't be bound, as when
/// another instance has it.
pub fn listen(on_command: impl Fn(Command) + Send + 'static) -> std::io::Result<()> {
    imp::listen(move |conn| {
        let mut line = String::new();
        if BufReader::new(conn).read_line(&mut line).is_ok()
            && let Some(command) = Command::parse(&line)
        {
            on_command(command);
        }
    })
}

#[cfg(unix)]
mod imp {
    use std::fs::{File, TryLockError};
    use std::io::ErrorKind;
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::path::{Path, PathBuf};
    use std::time::{Duration, Instant};

    const LOCK_WAIT: Duration = Duration::from_secs(5);

    fn path() -> PathBuf {
        // Per user: the runtime dir on Linux, the per-user temp dir on macOS.
        let dir = std::env::var_os("XDG_RUNTIME_DIR")
            .map(PathBuf::from)
            .filter(|d| d.is_dir())
            .unwrap_or_else(std::env::temp_dir);
        dir.join(format!("{}.sock", ears_core::APP_ID))
    }

    pub fn connect() -> std::io::Result<UnixStream> {
        UnixStream::connect(path())
    }

    /// An exclusive lock next to the socket, which says who may replace it. The
    /// system releases it when this process ends, however that happens. `None`
    /// where files can't be locked: ears starts without it then. Fails when
    /// another instance has it.
    fn lock(socket: &Path) -> std::io::Result<Option<File>> {
        let mut options = File::options();
        options.create(true).write(true).truncate(false);
        let Ok(file) = options.open(socket.with_extension("lock")) else {
            return Ok(None);
        };
        let started = Instant::now();
        loop {
            match file.try_lock() {
                Ok(()) => return Ok(Some(file)),
                Err(TryLockError::Error(_)) => return Ok(None),
                // Its owner is about to listen, or about to be gone.
                Err(TryLockError::WouldBlock) => {
                    if UnixStream::connect(socket).is_ok() || started.elapsed() > LOCK_WAIT {
                        return Err(ErrorKind::AddrInUse.into());
                    }
                    std::thread::sleep(Duration::from_millis(20));
                }
            }
        }
    }

    pub fn listen(handle: impl Fn(UnixStream) + Send + 'static) -> std::io::Result<()> {
        let path = path();
        let lock = lock(&path)?;
        // Every run leaves its socket behind. If nobody answers, it is that.
        if UnixStream::connect(&path).is_err() {
            let _ = std::fs::remove_file(&path);
        }
        let listener = UnixListener::bind(&path)?;
        std::thread::Builder::new()
            .name("ears-instance".into())
            .spawn(move || {
                let _lock = lock; // for as long as ears runs
                for conn in listener.incoming().flatten() {
                    handle(conn);
                }
            })?;
        Ok(())
    }
}

#[cfg(windows)]
mod imp {
    use interprocess::local_socket::{
        GenericNamespaced, ListenerOptions, Stream, ToNsName, prelude::*,
    };

    fn name() -> String {
        let user = std::env::var("USERNAME").unwrap_or_default();
        format!("{}-{user}", ears_core::APP_ID)
    }

    pub fn connect() -> std::io::Result<Stream> {
        Stream::connect(name().to_ns_name::<GenericNamespaced>()?)
    }

    pub fn listen(handle: impl Fn(Stream) + Send + 'static) -> std::io::Result<()> {
        let listener = ListenerOptions::new()
            .name(name().to_ns_name::<GenericNamespaced>()?)
            .create_sync()?;
        std::thread::Builder::new()
            .name("ears-instance".into())
            .spawn(move || {
                for conn in listener.incoming().flatten() {
                    handle(conn);
                }
            })?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_from_args() {
        let args = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(
            Command::from_args(args(&["ears", "toggle"]).into_iter()),
            Command::Toggle
        );
        assert_eq!(
            Command::from_args(args(&["ears"]).into_iter()),
            Command::Show
        );
        assert_eq!(Command::parse("toggle\n"), Some(Command::Toggle));
        assert_eq!(Command::parse("bogus"), None);
    }
}
