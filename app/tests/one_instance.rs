//! A launch while ears is running, or still starting, must reach it, not start
//! a second one: both would record, and type everything twice.
#![cfg(unix)]

use std::io::{BufRead, BufReader};
use std::net::TcpListener;
use std::os::unix::net::UnixListener;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

const WAIT: Duration = Duration::from_secs(20);

/// A user of its own, as far as ears can tell. On Linux, also one with no sound,
/// no tray, and no display unless one is given.
struct User(PathBuf);

impl User {
    fn new(name: &str) -> User {
        let dir = std::env::temp_dir().join(format!("ears-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        User(dir)
    }

    fn ears(&self, display: Option<&str>) -> Command {
        let mut ears = Command::new(env!("CARGO_BIN_EXE_ears"));
        ears.env("XDG_RUNTIME_DIR", &self.0)
            .env("XDG_DATA_HOME", &self.0)
            .env("DBUS_SESSION_BUS_ADDRESS", "unix:path=/nonexistent")
            .env("PULSE_SERVER", "unix:/nonexistent")
            .env("ALSA_CONFIG_PATH", "/dev/null")
            .env_remove("WAYLAND_DISPLAY")
            .env_remove("DISPLAY")
            .envs(display.map(|d| ("DISPLAY", d)));
        ears
    }

    fn listening(&self) -> bool {
        let socket = self.0.join(format!("{}.sock", ears_core::APP_ID));
        until(|| socket.exists())
    }
}

impl Drop for User {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Killed when the test ends, also when it fails.
struct Running(Child);

impl Running {
    fn exited(&mut self) -> bool {
        self.0.try_wait().unwrap().is_some()
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn until(mut done: impl FnMut() -> bool) -> bool {
    let started = Instant::now();
    while started.elapsed() < WAIT {
        if done() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    false
}

/// A display that accepts the connection and never answers, which holds the
/// start at the point where the windowing opens. macOS doesn't use it.
fn stuck_display() -> (TcpListener, String) {
    (100..400)
        .find_map(|n| {
            let listener = TcpListener::bind(("127.0.0.1", 6000 + n)).ok()?;
            Some((listener, format!("127.0.0.1:{n}")))
        })
        .unwrap()
}

#[test]
fn a_starting_ears_takes_commands() {
    let (_listener, display) = stuck_display();
    let user = User::new("starting");
    let _first = Running(user.ears(Some(&display)).spawn().unwrap());
    assert!(user.listening(), "a second launch would not find the first");
    let mut second = Running(user.ears(Some(&display)).arg("toggle").spawn().unwrap());
    assert!(until(|| second.exited()), "the second launch stayed");
}

#[test]
fn a_command_reaches_the_running_ears() {
    let user = User::new("running");
    let mut first = Running(user.ears(None).stderr(Stdio::piped()).spawn().unwrap());
    let (tx, lines) = mpsc::channel();
    let stderr = BufReader::new(first.0.stderr.take().unwrap());
    std::thread::spawn(move || {
        for line in stderr.lines().map_while(Result::ok) {
            let _ = tx.send(line);
        }
    });
    assert!(user.listening());
    assert!(user.ears(None).arg("toggle").status().unwrap().success());
    // The dictation it starts says whether it could open a microphone.
    let started = Instant::now();
    let mut seen = Vec::new();
    while let Ok(line) = lines.recv_timeout(WAIT.saturating_sub(started.elapsed())) {
        if line.starts_with("[live]") {
            return;
        }
        seen.push(line);
    }
    panic!("no dictation was started: {seen:?}");
}

/// Start several at once, and check that all but one hand over and exit.
fn race(user: &User, launches: usize) {
    let (_listener, display) = stuck_display();
    let mut ears: Vec<_> = (0..launches)
        .map(|_| Running(user.ears(Some(&display)).spawn().unwrap()))
        .collect();
    let mut left = || {
        ears.iter_mut()
            .filter_map(|e| (!e.exited()).then_some(()))
            .count()
    };
    until(|| left() <= 1);
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(left(), 1, "of {launches} launches");
}

#[test]
fn launches_at_the_same_moment_leave_one() {
    for round in 0..10 {
        race(&User::new(&format!("same-{round}")), 2);
    }
}

/// Every run leaves its socket behind, so this is the usual case.
#[test]
fn launches_over_an_old_socket_leave_one() {
    for round in 0..10 {
        let user = User::new(&format!("old-{round}"));
        let socket = user.0.join(format!("{}.sock", ears_core::APP_ID));
        drop(UnixListener::bind(&socket).unwrap());
        assert!(socket.exists());
        race(&user, 6);
    }
}
