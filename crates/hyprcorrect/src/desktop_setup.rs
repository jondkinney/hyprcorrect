//! Fixed-command platform checks for the explicit accessibility installer.

use clap::Subcommand;
use hyprcorrect_core::bounded_process;
use hyprcorrect_core::desktop_setup::{self, Installer, Paths, Report, Settings};
use hyprcorrect_core::setup_status::{Check, Snapshot, State};
use hyprcorrect_core::{agent_launchers, shell_setup};
use std::io;
use std::process::{Command as Process, Stdio};
use std::time::Duration;

#[derive(Subcommand)]
pub enum Command {
    /// Enable accessibility and refresh supported app/webapp launchers.
    #[command(alias = "repair")]
    Setup,
    /// Check installation settings and supported launchers without changing files.
    Status {
        /// Report desktop, shell-profile and TUI-launcher checks separately.
        #[arg(long)]
        json: bool,
    },
    /// Restore settings and launchers, preserving files edited since setup.
    Uninstall,
}

struct ToolkitSettings;

fn command(program: &str, args: &[&str]) -> io::Result<String> {
    let output = bounded_process::output(
        Process::new(program).args(args).stdin(Stdio::null()),
        Duration::from_secs(4),
        4096,
        4096,
    )?;
    if !output.status.success() {
        return Err(io::Error::other(format!(
            "{program} failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    String::from_utf8(output.stdout).map_err(io::Error::other)
}

impl Settings for ToolkitSettings {
    fn get(&mut self) -> io::Result<bool> {
        match command(
            "/usr/bin/gsettings",
            &[
                "get",
                "org.gnome.desktop.interface",
                "toolkit-accessibility",
            ],
        )?
        .trim()
        {
            "true" => Ok(true),
            "false" => Ok(false),
            _ => Err(io::Error::other("unexpected toolkit accessibility setting")),
        }
    }
    fn set(&mut self, value: bool) -> io::Result<()> {
        command(
            "/usr/bin/gsettings",
            &[
                "set",
                "org.gnome.desktop.interface",
                "toolkit-accessibility",
                if value { "true" } else { "false" },
            ],
        )?;
        if self.get()? != value {
            return Err(io::Error::other(
                "toolkit accessibility setting was not saved",
            ));
        }
        Ok(())
    }
}

fn dependencies() -> Result<(), String> {
    // Loading a distribution library checks availability without creating an
    // accessibility client or reading any application text.
    unsafe { libloading::Library::new("libatspi.so.0") }
        .map_err(|_| "AT-SPI is missing. On Omarchy run `omarchy pkg add at-spi2-core gsettings-desktop-schemas`, then rerun setup. On Debian/Ubuntu install libatspi2.0-0, at-spi2-core and gsettings-desktop-schemas.".to_owned())?;
    ToolkitSettings.get().map_err(|e| format!("Desktop settings are unavailable: {e}. Install gsettings-desktop-schemas and run setup as your normal desktop user."))?;
    Ok(())
}

fn print_report(report: &Report) -> Result<(), String> {
    println!(
        "Desktop accessibility: {} change(s), {} managed file(s), {} supported launcher(s).",
        report.changed, report.managed, report.recognized
    );
    for note in &report.notes {
        println!("{note}");
    }
    if report.skipped_links != 0 {
        println!(
            "Skipped {} symbolic-link catalogue entries; their launchers remain unchanged.",
            report.skipped_links
        );
    }
    for problem in &report.problems {
        eprintln!("Desktop setup: {problem}");
    }
    if report.problems.is_empty() {
        Ok(())
    } else {
        Err("Some desktop entries need attention. See the messages above, then rerun `hyprcorrect desktop setup`.".into())
    }
}

pub fn setup() -> Result<(), String> {
    dependencies()?;
    let paths = Paths::current().map_err(|e| e.to_string())?;
    let mut installer = Installer::open(paths).map_err(|e| e.to_string())?;
    let report = installer
        .setup(&mut ToolkitSettings)
        .map_err(|e| e.to_string())?;
    println!(
        "Log out and back in for session settings; fully quit and reopen affected apps for launcher flags."
    );
    println!(
        "New apps or package updates: rerun `hyprcorrect desktop setup`. Undo: `hyprcorrect desktop uninstall`."
    );
    print_report(&report)
}

fn desktop_status() -> Result<Report, String> {
    dependencies()?;
    let paths = Paths::current().map_err(|e| e.to_string())?;
    let mut report =
        desktop_setup::status(&paths, &mut ToolkitSettings).map_err(|e| e.to_string())?;
    match accessibility_bus() {
        Ok(()) => report
            .notes
            .push("Accessibility bus: connection verified".into()),
        Err(error) => report
            .problems
            .push(format!("Accessibility bus unavailable: {error}")),
    }
    Ok(report)
}

/// GetAddress only checks the discovery service; it can return a stale socket.
/// Authenticate to that actual local bus and request its ID before claiming it
/// is reachable. Both subprocesses retain the fixed argv and four-second limits.
fn accessibility_bus() -> Result<(), String> {
    let reply = command(
        "/usr/bin/gdbus",
        &[
            "call",
            "--session",
            "--dest",
            "org.a11y.Bus",
            "--object-path",
            "/org/a11y/bus",
            "--method",
            "org.a11y.Bus.GetAddress",
        ],
    )
    .map_err(|e| format!("could not discover the bus: {e}"))?;
    let address =
        local_bus_address(&reply).ok_or("discovery returned an unsupported bus address")?;
    command("/usr/bin/gdbus", &["call", "--address", address, "--dest", "org.freedesktop.DBus", "--object-path", "/org/freedesktop/DBus", "--method", "org.freedesktop.DBus.GetId"])
        .map_err(|e| format!("could not connect to the advertised bus. Restart the desktop accessibility service, then recheck. {e}"))?;
    Ok(())
}

fn local_bus_address(reply: &str) -> Option<&str> {
    let reply = reply.trim();
    // gdbus prints a one-string GVariant tuple. A D-Bus address percent-escapes
    // special bytes; refuse escaped GVariant strings, lists and remote transports
    // rather than interpreting them as additional connection targets.
    let address = reply
        .strip_prefix("('")
        .and_then(|s| s.strip_suffix("',)"))
        .or_else(|| {
            reply
                .strip_prefix("(\"")
                .and_then(|s| s.strip_suffix("\",)"))
        })?;
    (address.starts_with("unix:")
        && address.len() <= 1024
        && address
            .bytes()
            .all(|b| b.is_ascii_graphic() && !matches!(b, b'\'' | b'"' | b'\\' | b';')))
    .then_some(address)
}

fn snapshot() -> Snapshot {
    let desktop = match desktop_status() {
        Ok(report) if report.problems.is_empty() => Check::new(
            State::Ready,
            format!(
                "Saved desktop settings and {} supported launchers are up to date; the accessibility service is reachable. {} symlink entries were skipped. This does not test individual app fields or confirm apps were restarted.",
                report.recognized, report.skipped_links
            ),
        ),
        Ok(report) => Check::new(
            State::Attention,
            format!(
                "{} issue(s). {} Run desktop repair, then check again.",
                report.problems.len(),
                report
                    .problems
                    .first()
                    .map(String::as_str)
                    .unwrap_or_default()
            ),
        ),
        Err(error) => Check::new(State::Unavailable, error),
    };
    let shell = |shell| match shell_setup::status(shell) {
        Ok(shell_setup::Status::Configured) => Check::new(
            State::Ready,
            "The saved startup block matches this installation. Existing terminals and agents are not checked; open a new terminal and relaunch agents.",
        ),
        Ok(shell_setup::Status::Missing) => Check::new(
            State::Missing,
            "No managed startup block found. Run full setup for this shell if you use it. Manual integrations are not detected.",
        ),
        Ok(shell_setup::Status::NeedsRepair) => Check::new(
            State::Attention,
            "The managed startup block differs from this installation. Run full setup for this shell to refresh it.",
        ),
        Err(error) => Check::new(State::Unavailable, error.to_string()),
    };
    let tui_launchers = match std::env::current_exe()
        .and_then(|exe| agent_launchers::configured(&exe))
    {
        Ok(true) => Check::new(
            State::Ready,
            "Saved command launchers match all enabled automatic TUI profiles. This does not test running agents or their inherited PATH.",
        ),
        Ok(false) => Check::new(
            State::Attention,
            "One or more enabled TUI launchers are missing or outdated. Run full setup to refresh them.",
        ),
        Err(error) => Check::new(State::Unavailable, error.to_string()),
    };
    Snapshot {
        version: 1,
        desktop,
        bash: shell(shell_setup::Shell::Bash),
        zsh: shell(shell_setup::Shell::Zsh),
        tui_launchers,
    }
}

pub fn run(action: Command) {
    let result = (|| {
        if matches!(action, Command::Setup) {
            return setup();
        }
        if matches!(action, Command::Status { json: true }) {
            // A valid JSON report exits zero even when individual checks need
            // attention. Consumers must inspect each explicit check state.
            let bytes = snapshot().encode()?;
            use std::io::Write;
            return std::io::stdout()
                .write_all(&bytes)
                .map_err(|e| e.to_string());
        }
        let paths = Paths::current().map_err(|e| e.to_string())?;
        let report = match action {
            Command::Status { .. } => desktop_status()?,
            Command::Uninstall => {
                let report = Installer::open(paths)
                    .map_err(|e| e.to_string())?
                    .uninstall(&mut ToolkitSettings)
                    .map_err(|e| e.to_string())?;
                println!(
                    "Restored settings apply after logging out and back in and restarting affected apps."
                );
                report
            }
            Command::Setup => unreachable!(),
        };
        print_report(&report)
    })();
    if let Err(error) = result {
        eprintln!("hyprcorrect desktop: {error}");
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bus_probe_only_accepts_one_literal_local_address() {
        for address in [
            "unix:path=/run/user/1000/at-spi/bus_0",
            "unix:abstract=/tmp/bus,guid=abc",
            "unix:path=/tmp/with%20space",
        ] {
            assert_eq!(
                local_bus_address(&format!("('{address}',)\n")),
                Some(address)
            );
            assert_eq!(
                local_bus_address(&format!("(\"{address}\",)")),
                Some(address)
            );
        }
        for reply in [
            "unix:path=/tmp/bus",
            "('tcp:host=example.invalid',)",
            "('unix:path=/tmp/x;tcp:host=example.invalid',)",
            "('unix:path=/tmp/x', 'extra')",
            "('unix:path=/tmp/\\'x',)",
            "('unix:path=/tmp/x\ny',)",
        ] {
            assert!(local_bus_address(reply).is_none(), "{reply}");
        }
        assert!(local_bus_address(&format!("('unix:path=/{}',)", "x".repeat(1024))).is_none());
    }
}
