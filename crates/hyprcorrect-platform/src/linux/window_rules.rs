//! Hyprland placement for transient native windows.
//!
//! Review windows register their own rule before mapping, so direct shell
//! reviews work without a daemon and after a compositor config reload.

use std::process::Command;
use std::time::Duration;

/// Float and center the review popup. Repeated Lua registrations update the
/// same named rule rather than accumulating anonymous rules.
pub fn install_review() -> Result<(), String> {
    install("hyprcorrect-review-popup", "hyprcorrect-review")
}

/// Preserve the daemon's floating GTK portal file-picker behavior.
pub fn install_file_picker() -> Result<(), String> {
    install("hyprcorrect-file-picker", "xdg-desktop-portal-gtk")
}

fn install(name: &str, class: &str) -> Result<(), String> {
    // Both arguments are fixed internal constants, never external text.
    // https://wiki.hypr.land/Configuring/Basics/Window-Rules/
    if super::hotkey::uses_lua_config()? {
        let expression = format!(
            "hl.window_rule({{name=\"{name}\",match={{class=\"^{class}$\"}},\
             float=true,center=true}}):set_enabled(true)"
        );
        run_hyprctl(&["eval", &expression])
    } else {
        for effect in ["float on", "center on"] {
            let rule = format!("{effect}, match:class ^{class}$");
            run_hyprctl(&["keyword", "windowrule", &rule])?;
        }
        Ok(())
    }
}

fn run_hyprctl(args: &[&str]) -> Result<(), String> {
    let output = hyprcorrect_core::bounded_process::output(
        Command::new("/usr/bin/hyprctl").args(args),
        Duration::from_secs(3),
        64 * 1024,
        64 * 1024,
    )
    .map_err(|error| format!("invoke hyprctl: {error}"))?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    // hyprctl can report config-provider errors on stdout with exit status 0.
    if !output.status.success() || stdout.trim() != "ok" {
        return Err(format!(
            "hyprctl {} failed with {}: stdout={:?}, stderr={:?}",
            args[0],
            output.status,
            stdout.trim(),
            String::from_utf8_lossy(&output.stderr).trim(),
        ));
    }
    Ok(())
}
