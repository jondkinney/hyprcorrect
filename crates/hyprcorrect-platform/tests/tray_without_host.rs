//! The daemon can start before the desktop's tray host does: at login the
//! shell that owns `org.kde.StatusNotifierWatcher` may still be loading. The
//! tray must wait for it instead of failing, because a failed tray makes the
//! daemon exit, and a clean exit is not restarted.
#![cfg(target_os = "linux")]

use std::io::{BufRead, BufReader};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

struct Bus(Child);

impl Drop for Bus {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// A private session bus with nothing on it, so no tray host.
fn private_bus() -> Option<(Bus, String)> {
    let mut child = Command::new("dbus-daemon")
        .args(["--session", "--nofork", "--print-address"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let stdout = child.stdout.take();
    let bus = Bus(child);
    let mut address = String::new();
    BufReader::new(stdout?).read_line(&mut address).ok()?;
    let address = address.trim().to_owned();
    (!address.is_empty()).then_some((bus, address))
}

#[test]
fn starts_without_a_tray_host() {
    let Some((_bus, address)) = private_bus() else {
        eprintln!("skipped: dbus-daemon is not available");
        return;
    };
    // SAFETY: this is the only test in this binary, and nothing else has
    // started a thread that reads the environment yet.
    unsafe { std::env::set_var("DBUS_SESSION_BUS_ADDRESS", &address) };

    let started = hyprcorrect_platform::linux::tray::start(
        Arc::new(AtomicBool::new(false)),
        Arc::new(AtomicBool::new(false)),
        Vec::new(),
        Vec::new(),
    );
    if let Err(error) = started {
        panic!("the tray must wait for a host that is not running yet, but failed: {error}");
    }
}
