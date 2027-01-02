//! The core logs to stderr, which Android throws away for app processes.
//! Point stderr at a pipe and forward each line to logcat.

use std::ffi::CString;
use std::io::{BufRead, BufReader};
use std::os::fd::FromRawFd;

pub fn forward_stderr() {
    let mut fds = [0; 2];
    // SAFETY: plain libc calls on fresh descriptors; stderr is replaced by the
    // write end and the read end is owned by the thread below.
    unsafe {
        if libc::pipe(fds.as_mut_ptr()) != 0 || libc::dup2(fds[1], 2) < 0 {
            return;
        }
        let reader = std::fs::File::from_raw_fd(fds[0]);
        std::thread::spawn(move || {
            let tag = CString::new("ears").unwrap();
            for line in BufReader::new(reader).lines().map_while(Result::ok) {
                if let Ok(line) = CString::new(line) {
                    android_log_sys::__android_log_write(
                        android_log_sys::LogPriority::INFO as i32,
                        tag.as_ptr(),
                        line.as_ptr(),
                    );
                }
            }
        });
    }
}
