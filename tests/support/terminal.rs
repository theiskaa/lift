//! Real controlling terminal for the interactive binary and detached-worker regression.
use std::{
    fs::File,
    io::{Read, Write},
    os::{fd::FromRawFd, unix::process::CommandExt},
    process::{Child, Command},
    sync::mpsc::{self, Receiver},
    thread,
    time::{Duration, Instant},
};

pub struct Session {
    child: Child,
    input: File,
    output: Receiver<Vec<u8>>,
    pending: Vec<u8>,
}
impl Session {
    pub fn launch(mut command: Command) -> Self {
        let (mut master, mut slave) = (-1, -1);
        let mut size = libc::winsize {
            ws_row: 24,
            ws_col: 100,
            ws_xpixel: 0,
            ws_ypixel: 0,
        };
        // SAFETY: openpty initializes two descriptors. File takes ownership of each once.
        let (mut reader, tty) = unsafe {
            assert_eq!(
                libc::openpty(
                    &mut master,
                    &mut slave,
                    std::ptr::null_mut(),
                    std::ptr::null_mut(),
                    &raw mut size
                ),
                0
            );
            for fd in [master, slave] {
                assert_eq!(libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC), 0);
            }
            (File::from_raw_fd(master), File::from_raw_fd(slave))
        };
        command
            .stdin(tty.try_clone().unwrap())
            .stdout(tty.try_clone().unwrap())
            .stderr(tty);
        // SAFETY: acquire the slave as the new session's controlling terminal after stdio setup.
        unsafe {
            command.pre_exec(move || {
                if libc::setsid() < 0 || libc::ioctl(0, libc::TIOCSCTTY as _, 0) < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let child = command.spawn().unwrap();
        drop(command);
        let input = reader.try_clone().unwrap();
        let (send, output) = mpsc::channel();
        thread::spawn(move || {
            let mut buf = [0; 2048];
            while let Ok(n) = reader.read(&mut buf) {
                if n == 0 || send.send(buf[..n].to_vec()).is_err() {
                    break;
                }
            }
        });
        let mut session = Self {
            child,
            input,
            output,
            pending: vec![],
        };
        session.wait_for(b"\x1b[?1049h");
        session
    }
    pub fn send(&mut self, keys: &[u8]) {
        self.input.write_all(keys).unwrap();
    }
    pub fn wait_for(&mut self, text: &[u8]) {
        let deadline = Instant::now() + Duration::from_secs(8);
        loop {
            if let Some(index) = self.pending.windows(text.len()).position(|w| w == text) {
                self.pending.drain(..index + text.len());
                return;
            }
            let bytes = self
                .output
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .unwrap_or_else(|err| {
                    panic!(
                        "waiting for {:?}: {err}; received {:?}",
                        String::from_utf8_lossy(text),
                        console::strip_ansi_codes(&String::from_utf8_lossy(&self.pending))
                    )
                });
            self.pending.extend(bytes);
        }
    }
    pub fn quit(mut self) {
        self.send(b"q");
        self.wait_for(b"\x1b[?1049l");
        assert!(self.child.wait().unwrap().success());
    }
}
impl Drop for Session {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
