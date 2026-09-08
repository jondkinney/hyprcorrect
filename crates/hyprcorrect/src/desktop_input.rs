//! Bounded child sessions shared by desktop input backends.
use hyprcorrect_core::input::{self, Snapshot};
use std::ffi::c_int;
use std::io::Write;
use std::os::fd::AsRawFd;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::time::{Duration, Instant};

pub(crate) const PROBE_TIMEOUT: Duration = Duration::from_secs(2);
pub(crate) const APPLY_TIMEOUT: Duration = Duration::from_secs(6);
pub(crate) const SESSION_TIMEOUT: Duration = Duration::from_secs(120);

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Accessibility,
    Fcitx,
}
impl Kind {
    fn command(self) -> &'static str {
        match self {
            Self::Accessibility => "accessibility",
            Self::Fcitx => "fcitx",
        }
    }
}

pub struct Session {
    child: Child,
    stdin: ChildStdin,
    stdout: ChildStdout,
    pub snapshot: Snapshot,
}

impl Session {
    pub fn acquire(kind: Kind, pid: u32) -> Option<Self> {
        if pid == 0 && kind == Kind::Accessibility {
            return None;
        }
        let mut child = Command::new(std::env::current_exe().ok()?)
            .args(["input", kind.command(), &pid.to_string()])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(if std::env::var_os("HYPRCORRECT_DEBUG_INPUT").is_some() {
                Stdio::inherit()
            } else {
                Stdio::null()
            })
            .spawn()
            .ok()?;
        let stdin = child.stdin.take()?;
        let stdout = child.stdout.take()?;
        let mut session = Self {
            child,
            stdin,
            stdout,
            snapshot: Snapshot::new(String::new(), 0).ok()?,
        };
        session.snapshot = read_frame(&mut session.stdout, PROBE_TIMEOUT).ok()?;
        Some(session)
    }

    pub fn apply(mut self, snapshot: &Snapshot) -> Result<(), String> {
        write_frame(&mut self.stdin, snapshot, APPLY_TIMEOUT)?;
        let actual = read_frame(&mut self.stdout, APPLY_TIMEOUT).map_err(
            |_| "application did not confirm the edit; inspect the field before retrying",
        )?;
        if actual != *snapshot {
            return Err("the application did not apply the expected text/cursor".into());
        }
        Ok(())
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

pub(crate) fn wait_fd(fd: c_int, events: i16, deadline: Instant) -> Result<(), String> {
    loop {
        let remaining = deadline
            .checked_duration_since(Instant::now())
            .ok_or("desktop input operation timed out")?;
        let mut fds = libc::pollfd {
            fd,
            events,
            revents: 0,
        };
        let result = unsafe {
            libc::poll(
                &mut fds,
                1,
                remaining.as_millis().min(c_int::MAX as u128) as c_int,
            )
        };
        if result > 0 {
            return Ok(());
        }
        if result == 0 {
            return Err("desktop input operation timed out".into());
        }
        if std::io::Error::last_os_error().kind() != std::io::ErrorKind::Interrupted {
            return Err("desktop input pipe failed".into());
        }
    }
}

pub(crate) fn read_frame(reader: &mut impl AsRawFd, timeout: Duration) -> Result<Snapshot, String> {
    let deadline = Instant::now() + timeout;
    let mut bytes = Vec::new();
    let mut chunk = [0; 4096];
    loop {
        wait_fd(reader.as_raw_fd(), libc::POLLIN, deadline)?;
        // Read the descriptor directly. Stdin's internal BufReader can retain
        // bytes after the descriptor becomes empty, making the next poll wait
        // despite a complete frame already having arrived.
        let size =
            unsafe { libc::read(reader.as_raw_fd(), chunk.as_mut_ptr().cast(), chunk.len()) };
        if size < 0 {
            if std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            return Err("desktop input pipe failed".into());
        }
        if size == 0 {
            return Err("accessible text is unavailable or changed".into());
        }
        bytes.extend_from_slice(&chunk[..size as usize]);
        if bytes.len() > input::MAX_FRAME_BYTES {
            return Err("desktop input response exceeds limit".into());
        }
        if bytes.iter().filter(|b| **b == 0).count() >= 2 {
            return input::decode_frame(&bytes, false);
        }
    }
}

pub(crate) fn write_frame(
    writer: &mut (impl Write + AsRawFd),
    snapshot: &Snapshot,
    timeout: Duration,
) -> Result<(), String> {
    let fd = writer.as_raw_fd();
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    if flags < 0 || unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0 {
        return Err("cannot configure desktop input pipe".into());
    }
    let result = (|| {
        let deadline = Instant::now() + timeout;
        let bytes = input::encode_frame(snapshot, false);
        let mut offset = 0;
        while offset < bytes.len() {
            wait_fd(fd, libc::POLLOUT, deadline)?;
            match writer.write(&bytes[offset..]) {
                Ok(0) => return Err("desktop input pipe closed".into()),
                Ok(size) => offset += size,
                Err(e)
                    if e.kind() == std::io::ErrorKind::WouldBlock
                        || e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(_) => return Err("desktop input pipe failed".into()),
            }
        }
        // Stdout is line-buffered. NUL-framed snapshots have no newline, so
        // explicitly flush before waiting for the parent's response.
        loop {
            match writer.flush() {
                Ok(()) => break,
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    wait_fd(fd, libc::POLLOUT, deadline)?;
                }
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(_) => return Err("desktop input pipe failed".into()),
            }
        }
        Ok(())
    })();
    unsafe {
        libc::fcntl(fd, libc::F_SETFL, flags);
    }
    result
}

/// Third-party desktop clients live in bounded, short-lived processes.
pub(crate) fn limit_helper() -> Result<(), String> {
    let memory = libc::rlimit {
        rlim_cur: 512 * 1024 * 1024,
        rlim_max: 512 * 1024 * 1024,
    };
    if unsafe { libc::setrlimit(libc::RLIMIT_AS, &memory) } != 0 {
        return Err("cannot bound desktop input helper memory".into());
    }
    Ok(())
}
