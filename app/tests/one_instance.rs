//! A launch while ears is still starting must reach it, not start a second one:
//! both would record, and type everything twice.
#![cfg(target_os = "linux")]

use std::net::TcpListener;
use std::process::Command;
use std::time::{Duration, Instant};

#[test]
fn ears_takes_commands_before_its_windows_are_ready() {
    // A display that accepts the connection and never answers holds the start
    // at the point where the windowing opens.
    let (display, number) = (1..200)
        .find_map(|n| Some((TcpListener::bind(("127.0.0.1", 6000 + n)).ok()?, n)))
        .unwrap();
    let dir = std::env::temp_dir().join(format!("ears-start-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut ears = Command::new(env!("CARGO_BIN_EXE_ears"))
        .env("DISPLAY", format!("127.0.0.1:{number}"))
        .env_remove("WAYLAND_DISPLAY")
        .env("XDG_RUNTIME_DIR", &dir)
        .env("XDG_DATA_HOME", &dir)
        .spawn()
        .unwrap();
    let started = Instant::now();
    let socket = dir.join(format!("{}.sock", ears_core::APP_ID));
    while !socket.exists() && started.elapsed() < Duration::from_secs(10) {
        std::thread::sleep(Duration::from_millis(20));
    }
    let listening = socket.exists();
    let _ = ears.kill();
    let _ = ears.wait();
    drop(display);
    let _ = std::fs::remove_dir_all(&dir);
    assert!(listening, "a second launch would not find the first");
}
