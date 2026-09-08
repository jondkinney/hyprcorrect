//! Fcitx5 surrounding-text client. All D-Bus work runs in a bounded child.
use hyprcorrect_core::input::{self, Snapshot};
use std::fs::File;
use std::io::Write;
use std::os::fd::{AsFd, AsRawFd, FromRawFd};
use std::time::{Duration, Instant};
use zbus::blocking::Proxy;

use super::desktop_input::{
    APPLY_TIMEOUT, PROBE_TIMEOUT, SESSION_TIMEOUT, read_frame, write_frame,
};

pub(crate) struct Client {
    proxy: Proxy<'static>,
    token: u64,
    pub snapshot: Snapshot,
}

fn dbus_error(error: zbus::Error) -> String {
    if std::env::var_os("HYPRCORRECT_DEBUG_INPUT").is_some() {
        eprintln!("fcitx: {error}");
    }
    "Fcitx5 input bridge is unavailable or the input changed".into()
}

impl Client {
    pub fn acquire() -> Result<Self, String> {
        let debug = std::env::var_os("HYPRCORRECT_DEBUG_INPUT").is_some();
        if debug {
            eprintln!("fcitx: connect");
        }
        let connection = zbus::blocking::connection::Builder::session()
            .map_err(dbus_error)?
            .method_timeout(Duration::from_millis(700))
            .build()
            .map_err(dbus_error)?;
        if debug {
            eprintln!("fcitx: resolve owner");
        }
        let owner = {
            let bus = zbus::blocking::fdo::DBusProxy::new(&connection).map_err(dbus_error)?;
            let name = zbus::names::BusName::try_from("org.fcitx.Fcitx5").expect("fixed bus name");
            let owner = bus
                .get_name_owner(name)
                .map_err(|_| "Fcitx5 is not running")?;
            let uid = bus
                .get_connection_unix_user(owner.clone().into())
                .map_err(|_| "cannot authenticate Fcitx5")?;
            if uid != unsafe { libc::geteuid() } {
                return Err("Fcitx5 belongs to another user".into());
            }
            owner.to_string()
        };
        if debug {
            eprintln!("fcitx: acquire context");
        }
        // Pin the unique owner: restarting Fcitx cannot redirect a transaction.
        let proxy = Proxy::new_owned(
            connection,
            owner,
            "/hyprcorrect/input",
            "io.github.jondkinney.Hyprcorrect.Input1",
        )
        .map_err(dbus_error)?;
        let (token, text, cursor, frontend): (u64, String, u32, String) =
            proxy.call("Acquire", &(1u32,)).map_err(dbus_error)?;
        if frontend.len() > 128 || text.len() > input::MAX_TEXT_BYTES {
            return Err("Fcitx5 response exceeds limits".into());
        }
        let cursor = input::char_to_byte(&text, cursor as usize).ok_or("invalid Fcitx5 caret")?;
        Ok(Self {
            proxy,
            token,
            snapshot: Snapshot::new(text, cursor)?,
        })
    }

    pub fn apply(&mut self, desired: &Snapshot) -> Result<(), String> {
        let (range, replacement) = self.snapshot.edit_before_cursor(desired)?;
        if replacement.len() > 4000 {
            return Err("correction exceeds the input-method limit of 4000 bytes".into());
        }
        let start = self.snapshot.text[..range.start].chars().count() as u32;
        let mut file = sealed_text(replacement)?;
        file.flush().map_err(|_| "cannot flush replacement")?;
        let fd = zbus::zvariant::Fd::from(file.as_fd());
        self.proxy
            .call::<_, _, ()>("Apply", &(self.token, start, fd))
            .map_err(dbus_error)?;
        let deadline = Instant::now() + Duration::from_millis(1500);
        while Instant::now() < deadline {
            match self
                .proxy
                .call::<_, _, u32>("Check", &(self.token,))
                .map_err(dbus_error)?
            {
                1 => {
                    self.token = 0;
                    return Ok(());
                }
                0 => std::thread::sleep(Duration::from_millis(20)),
                _ => break,
            }
        }
        // Never retry through another backend after dispatching a mutation.
        Err(
            "the input method could not verify the replacement; inspect the field before retrying"
                .into(),
        )
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        if self.token != 0 {
            let _: Result<(), _> = self.proxy.call("Cancel", &(self.token,));
        }
    }
}

fn sealed_text(text: &str) -> Result<File, String> {
    let fd = unsafe {
        libc::memfd_create(
            c"hyprcorrect-input".as_ptr(),
            libc::MFD_CLOEXEC | libc::MFD_ALLOW_SEALING,
        )
    };
    if fd < 0 {
        return Err("cannot create replacement memory file".into());
    }
    let mut file = unsafe { File::from_raw_fd(fd) };
    file.write_all(text.as_bytes())
        .map_err(|_| "cannot write replacement")?;
    let seals = libc::F_SEAL_WRITE | libc::F_SEAL_GROW | libc::F_SEAL_SHRINK | libc::F_SEAL_SEAL;
    if unsafe { libc::fcntl(file.as_raw_fd(), libc::F_ADD_SEALS, seals) } != 0 {
        return Err("cannot seal replacement".into());
    }
    Ok(file)
}

/// Match a possibly truncated input-method context against an exact accessible
/// field and its caret. A failure before Apply may use another backend; once
/// Apply is sent its result must be final, including failed verification.
pub(crate) fn apply_accessible(
    original: &Snapshot,
    desired: &Snapshot,
    verify_field: impl FnOnce() -> Result<(), String>,
) -> Option<Result<(), String>> {
    // Keep libatspi/GLib and the D-Bus async runtime in separate processes.
    // Each child has its own memory limit and transport deadline.
    let client = super::desktop_input::Session::acquire(super::desktop_input::Kind::Fcitx, 0)?;
    let desired = context_edit(original, desired, &client.snapshot)?;
    Some(verify_field().and_then(|()| client.apply(&desired)))
}

fn context_edit(original: &Snapshot, desired: &Snapshot, context: &Snapshot) -> Option<Snapshot> {
    let base = original.cursor.checked_sub(context.cursor)?;
    let end = base.checked_add(context.text.len())?;
    if original.text.get(base..end)? != context.text {
        return None;
    }
    let (range, replacement) = original.edit_before_cursor(desired).ok()?;
    if range.start < base || replacement.len() > 4000 {
        return None;
    }
    let mut text = context.text.clone();
    text.replace_range(range.start - base..context.cursor, replacement);
    let cursor = range.start - base + replacement.len();
    Snapshot::new(text, cursor).ok()
}

pub fn helper(pid: u32) -> Result<(), String> {
    super::desktop_input::limit_helper()?;
    if pid != 0 && !super::backend::focus::query_active_window().is_some_and(|f| f.pid == pid) {
        return Err("input focus changed".into());
    }
    let mut client = Client::acquire()?;
    write_frame(&mut std::io::stdout(), &client.snapshot, PROBE_TIMEOUT)?;
    let desired = read_frame(&mut std::io::stdin(), SESSION_TIMEOUT)?;
    client.apply(&desired)?;
    write_frame(&mut std::io::stdout(), &desired, APPLY_TIMEOUT)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn truncated_unicode_context_matches_the_exact_caret_and_preserves_its_suffix() {
        let original = Snapshot::new(
            "earlier 😀 teh,  tail later".into(),
            "earlier 😀 teh,  ".len(),
        )
        .unwrap();
        let desired = Snapshot::new(
            "earlier 😀 those,  tail later".into(),
            "earlier 😀 those,  ".len(),
        )
        .unwrap();
        let context = Snapshot::new("😀 teh,  tail".into(), "😀 teh,  ".len()).unwrap();
        assert_eq!(
            context_edit(&original, &desired, &context),
            Some(Snapshot::new("😀 those,  tail".into(), "😀 those,  ".len()).unwrap())
        );
        for stale in [
            Snapshot::new(context.text.clone(), 0).unwrap(),
            Snapshot::new("😀 the,  tail".into(), context.cursor).unwrap(),
            Snapshot::new("😀 teh,  elsewhere".into(), context.cursor).unwrap(),
        ] {
            assert!(context_edit(&original, &desired, &stale).is_none());
        }
    }

    #[test]
    fn correction_must_fit_inside_the_reported_context_and_protocol_limit() {
        let original = Snapshot::new("First. teh next. tail".into(), 16).unwrap();
        let desired = Snapshot::new("First. the next. tail".into(), 16).unwrap();
        let truncated = Snapshot::new("next. tail".into(), 6).unwrap();
        assert!(context_edit(&original, &desired, &truncated).is_none());
        let original = Snapshot::new("teh".into(), 3).unwrap();
        let oversized = Snapshot::new("x".repeat(4001), 4001).unwrap();
        assert!(context_edit(&original, &oversized, &original).is_none());
    }
}
