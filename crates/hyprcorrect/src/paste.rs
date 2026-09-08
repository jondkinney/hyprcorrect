//! Temporary Wayland clipboard ownership for an AT-SPI-verified selection.
//! A separate helper preserves all offered formats within fixed limits. It
//! restores them when the edit finishes or its parent disconnects, unless
//! another application has since taken ownership. Like wl-copy, a successful
//! restore retains a process only until the next clipboard owner replaces it.
use super::desktop_input::{APPLY_TIMEOUT, PROBE_TIMEOUT, read_frame, wait_fd, write_frame};
use hyprcorrect_core::input::Snapshot;
use std::collections::HashSet;
use std::io::Read;
use std::os::fd::AsRawFd;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::time::{Duration, Instant};
use wl_clipboard_rs::{copy, paste};

const MAX_CLIPBOARD: usize = 8 * 1024 * 1024;
const MAX_FORMATS: usize = 32;

pub struct Clipboard {
    child: Option<Child>,
    stdin: ChildStdin,
    stdout: ChildStdout,
}

impl Clipboard {
    pub fn prepare(replacement: &str) -> Result<Self, String> {
        let mut child = Command::new(std::env::current_exe().map_err(|e| e.to_string())?)
            .args(["input", "clipboard"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| "cannot start clipboard helper")?;
        let stdin = child.stdin.take().ok_or("clipboard pipe unavailable")?;
        let stdout = child.stdout.take().ok_or("clipboard pipe unavailable")?;
        let mut session = Self {
            child: Some(child),
            stdin,
            stdout,
        };
        write_frame(
            &mut session.stdin,
            &Snapshot::new(replacement.into(), 0)?,
            PROBE_TIMEOUT,
        )?;
        if read_frame(&mut session.stdout, PROBE_TIMEOUT)? != empty() {
            return Err("clipboard helper did not prepare the replacement".into());
        }
        Ok(session)
    }

    pub fn restore(&mut self) -> Result<(), String> {
        if self.child.is_none() {
            return Ok(());
        }
        write_frame(&mut self.stdin, &empty(), PROBE_TIMEOUT)?;
        if read_frame(&mut self.stdout, PROBE_TIMEOUT)? != empty() {
            return Err("clipboard restoration was not acknowledged".into());
        }
        // The helper now owns the restored clipboard. Closing its pipes does
        // not kill it; it exits naturally on the next copy. This AT-SPI parent
        // is itself short-lived, so the OS will reap the clipboard process.
        self.child.take();
        Ok(())
    }

    pub fn verify(&mut self) -> Result<(), String> {
        write_frame(
            &mut self.stdin,
            &Snapshot::new("check".into(), 0)?,
            PROBE_TIMEOUT,
        )?;
        if read_frame(&mut self.stdout, PROBE_TIMEOUT)? != empty() {
            return Err("clipboard changed before paste".into());
        }
        Ok(())
    }

    pub fn verify_selection(&mut self, expected: &str) -> Result<(), String> {
        write_frame(
            &mut self.stdin,
            &Snapshot::new(format!("copy\n{expected}"), 0)?,
            PROBE_TIMEOUT,
        )?;
        if read_frame(&mut self.stdout, PROBE_TIMEOUT)? != empty() {
            return Err("copied selection did not match the intended range".into());
        }
        Ok(())
    }
}

impl Drop for Clipboard {
    fn drop(&mut self) {
        let _ = self.restore();
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

fn empty() -> Snapshot {
    Snapshot::new(String::new(), 0).expect("empty snapshot")
}

fn formats() -> Result<HashSet<String>, String> {
    match paste::get_mime_types(paste::ClipboardType::Regular, paste::Seat::Unspecified) {
        Ok(types)
            if types.len() <= MAX_FORMATS
                && types.iter().all(|t| t.len() <= 256 && !t.contains('\0')) =>
        {
            Ok(types)
        }
        Err(paste::Error::ClipboardEmpty) => Ok(HashSet::new()),
        _ => Err("clipboard formats unavailable or exceed limit".into()),
    }
}

fn read_contents(mime: &str, limit: usize, deadline: Instant) -> Result<Vec<u8>, String> {
    let (mut pipe, actual) = paste::get_contents(
        paste::ClipboardType::Regular,
        paste::Seat::Unspecified,
        paste::MimeType::Specific(mime),
    )
    .map_err(|_| "cannot preserve clipboard contents")?;
    if actual != mime {
        return Err("clipboard format changed".into());
    }
    read_pipe(&mut pipe, limit, deadline)
}

fn read_pipe(
    pipe: &mut (impl Read + AsRawFd),
    limit: usize,
    deadline: Instant,
) -> Result<Vec<u8>, String> {
    let mut data = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        wait_fd(pipe.as_raw_fd(), libc::POLLIN, deadline)?;
        match pipe.read(&mut chunk) {
            Ok(0) => return Ok(data),
            Ok(n) if data.len() + n <= limit => data.extend_from_slice(&chunk[..n]),
            Ok(_) => return Err("clipboard contents exceed preservation limit".into()),
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => return Err("cannot preserve clipboard contents".into()),
        }
    }
}

fn source(mime: String, data: Vec<u8>) -> copy::MimeSource {
    copy::MimeSource {
        mime_type: copy::MimeType::Specific(mime),
        source: copy::Source::Bytes(data.into_boxed_slice()),
    }
}

fn options() -> copy::Options {
    let mut options = copy::Options::new();
    options
        .foreground(true)
        .omit_additional_text_mime_types(true);
    options
}

fn offer(replacement: &str, marker: &str) -> Result<copy::PreparedCopy, String> {
    options()
        .prepare_copy_multi(vec![
            source(
                "text/plain;charset=utf-8".into(),
                replacement.as_bytes().to_vec(),
            ),
            source("text/plain".into(), replacement.as_bytes().to_vec()),
            source(marker.into(), Vec::new()),
        ])
        .map_err(|_| "cannot prepare Wayland clipboard".into())
}

fn selected_text_matches(expected: &str, marker: &str) -> bool {
    let deadline = Instant::now() + Duration::from_millis(1000);
    loop {
        let Ok(types) = formats() else {
            return false;
        };
        if !types.contains(marker) {
            let Some(mime) = ["text/plain;charset=utf-8", "text/plain", "UTF8_STRING"]
                .into_iter()
                .find(|mime| types.contains(*mime))
            else {
                return false;
            };
            return read_contents(mime, 8192, deadline)
                .is_ok_and(|bytes| bytes == expected.as_bytes());
        }
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

pub fn helper() -> Result<(), String> {
    super::desktop_input::limit_helper()?;
    let replacement = read_frame(&mut std::io::stdin(), PROBE_TIMEOUT)?;
    if replacement.cursor != 0
        || replacement.text.len() > 8192
        || replacement
            .text
            .chars()
            .any(|c| c.is_control() && c != '\n' && c != '\t')
    {
        return Err("invalid clipboard replacement".into());
    }
    let types = formats()?;
    let deadline = Instant::now() + Duration::from_millis(1200);
    let mut backup = Vec::new();
    let mut remaining = MAX_CLIPBOARD;
    for mime in &types {
        let data = read_contents(mime, remaining, deadline)?;
        remaining -= data.len();
        backup.push(source(mime.clone(), data));
    }
    if formats()? != types {
        return Err("clipboard changed during preservation".into());
    }
    let mut random = [0u8; 16];
    std::fs::File::open("/dev/urandom")
        .and_then(|mut file| file.read_exact(&mut random))
        .map_err(|_| "cannot create clipboard ownership marker")?;
    let marker = format!(
        "application/x-hyprcorrect-{:032x}",
        u128::from_ne_bytes(random)
    );
    let temporary = offer(&replacement.text, &marker)?;
    // The library holds supplied bytes in memory, not a plaintext disk file.
    let mut serving = vec![std::thread::spawn(move || temporary.serve())];
    let announced = write_frame(&mut std::io::stdout(), &empty(), PROBE_TIMEOUT);
    if announced.is_ok() {
        // EOF and timeout also restore: the parent may be cancelled or killed.
        let deadline = Instant::now() + APPLY_TIMEOUT;
        for _ in 0..3 {
            let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
                break;
            };
            let Ok(request) = read_frame(&mut std::io::stdin(), remaining) else {
                break;
            };
            if request.cursor != 0 {
                break;
            }
            let valid = if request.text == "check" {
                formats().is_ok_and(|types| types.contains(&marker))
            } else if let Some(expected) = request.text.strip_prefix("copy\n") {
                if serving.len() != 1
                    || expected.len() > 8192
                    || !selected_text_matches(expected, &marker)
                {
                    false
                } else {
                    let temporary = offer(&replacement.text, &marker)?;
                    serving.push(std::thread::spawn(move || temporary.serve()));
                    true
                }
            } else {
                break;
            };
            let response = if valid {
                empty()
            } else {
                Snapshot::new("changed".into(), 0)?
            };
            if write_frame(&mut std::io::stdout(), &response, PROBE_TIMEOUT).is_err() {
                break;
            }
        }
    }
    let restore = if formats()?.contains(&marker) {
        if backup.is_empty() {
            copy::clear(copy::ClipboardType::Regular, copy::Seat::All)
                .map_err(|_| "cannot clear temporary clipboard")?;
            None
        } else {
            Some(
                options()
                    .prepare_copy_multi(backup)
                    .map_err(|_| "cannot restore clipboard formats")?,
            )
        }
    } else {
        None
    };
    // Acknowledgement means the old clipboard is published (or someone else's
    // newer copy is intact). The parent can now finish the correction.
    let _ = write_frame(&mut std::io::stdout(), &empty(), PROBE_TIMEOUT);
    // Close inherited protocol pipes before retaining clipboard ownership.
    unsafe {
        libc::close(0);
        libc::close(1);
        libc::close(2);
    }
    if let Some(restore) = restore {
        let _ = restore.serve();
    }
    // Replacing the temporary offer ends its dispatch loop. Never delay the
    // parent's acknowledgement while waiting on another client's pipe reads.
    drop(serving);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::os::unix::net::UnixStream;

    #[test]
    fn clipboard_pipe_preserves_binary_data_and_rejects_overflow_without_waiting_for_eof() {
        let (mut reader, mut writer) = UnixStream::pair().unwrap();
        writer.write_all(b"a\0bc").unwrap();
        drop(writer);
        assert_eq!(
            read_pipe(&mut reader, 4, Instant::now() + Duration::from_secs(1)).unwrap(),
            b"a\0bc"
        );

        let (mut reader, mut writer) = UnixStream::pair().unwrap();
        writer.write_all(b"a\0bcd").unwrap(); // Producer deliberately stays open.
        let error = read_pipe(&mut reader, 4, Instant::now() + Duration::from_secs(1)).unwrap_err();
        assert!(
            error.contains("exceed"),
            "overflow waited for EOF instead of enforcing the byte limit: {error}"
        );
    }

    #[test]
    fn stalled_clipboard_producer_has_a_total_deadline() {
        let (mut reader, _writer) = UnixStream::pair().unwrap();
        let error =
            read_pipe(&mut reader, 4, Instant::now() + Duration::from_millis(10)).unwrap_err();
        assert!(error.contains("timed out"));
    }
}
