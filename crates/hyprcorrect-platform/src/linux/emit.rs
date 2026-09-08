//! Forward correction requests to the focused editor or review popup.
//! Text replacement belongs to the input adapter; this module never types text.

use std::process::Command;
use std::time::Duration;

use super::capture;

/// How long we'll wait for the user to release the chord
/// (Ctrl/Shift/Alt/Super) before cancelling the replacement.
/// Tuned to feel instant when the user taps-and-releases, but
/// generous enough to cover a slow release.
const MODS_CLEAR_TIMEOUT_MS: u64 = 1000;

/// An error applying a text replacement.
#[derive(Debug, thiserror::Error)]
pub enum EmitError {
    #[error("trigger modifiers are still held; correction cancelled")]
    ModifiersHeld,
    #[error("focus changed before the correction could be applied")]
    FocusChanged,
    #[error("could not forward the correction request to the terminal")]
    TerminalUnavailable,
}

/// Wait for modifier release and verify the source window is still focused.
/// The editor adapter separately verifies the actual text and cursor.
pub fn wait_for_input_focus(address: &str) -> Result<(), EmitError> {
    if !capture::wait_mods_clear(Duration::from_millis(MODS_CLEAR_TIMEOUT_MS)) {
        return Err(EmitError::ModifiersHeld);
    }
    if !super::focus::query_active_window().is_some_and(|focus| focus.address == address) {
        return Err(EmitError::FocusChanged);
    }
    Ok(())
}

/// Ask the focused terminal's shell widget or agent wrapper to correct its
/// own draft, or ask the focused review popup to escalate its current review.
pub fn request_input_action(
    action: hyprcorrect_core::input::Action,
    address: &str,
) -> Result<(), EmitError> {
    send_editor_key("CTRL ALT", action.terminal_key(), address)
}

/// Paste into a field whose identity and selection the AT-SPI helper verified.
/// The clipboard owner supplies the bytes; no text enters compositor commands.
pub fn paste_selection(address: &str) -> Result<(), EmitError> {
    send_editor_key("CTRL", "v", address)
}

/// Read back an already selected accessible range when the application's
/// selection offsets are inconsistent (for example around non-BMP Unicode).
pub fn copy_selection(address: &str) -> Result<(), EmitError> {
    send_editor_key("CTRL", "c", address)
}

fn send_editor_key(mods: &str, key: &str, address: &str) -> Result<(), EmitError> {
    if address.is_empty() || address.len() > 32 || !address.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(EmitError::TerminalUnavailable);
    }
    // Directed events bypass global bindings, including when Ctrl+Alt+F/G are
    // themselves bound globally. Pin both halves to the same terminal window.
    let uses_lua = super::hotkey::uses_lua_config().map_err(|_| EmitError::TerminalUnavailable)?;
    wait_for_input_focus(address)?;
    if uses_lua {
        // Schedule the release in the compositor, so it still happens if the
        // daemon exits. This is the same API used by Omarchy's clipboard keys.
        let expression = format!(
            "hl.dispatch(hl.dsp.send_key_state({{mods='{mods}',key='{key}',state='down',window='address:0x{address}'}})); \
             hl.timer(function() hl.dispatch(hl.dsp.send_key_state({{mods='{mods}',key='{key}',state='up',window='address:0x{address}'}})) end, {{timeout=50,type='oneshot'}})"
        );
        let output = hyprcorrect_core::bounded_process::output(
            Command::new("/usr/bin/hyprctl").args(["eval", &expression]),
            Duration::from_secs(3),
            4096,
            4096,
        )
        .map_err(|_| EmitError::TerminalUnavailable)?;
        return if output.status.success() && output.stdout.trim_ascii() == b"ok" {
            Ok(())
        } else {
            Err(EmitError::TerminalUnavailable)
        };
    }
    let send = |state| {
        let args = format!("{mods},{key},{state},address:0x{address}");
        let output = hyprcorrect_core::bounded_process::output(
            Command::new("/usr/bin/hyprctl").args(["dispatch", "sendkeystate", &args]),
            Duration::from_secs(3),
            4096,
            4096,
        )
        .map_err(|_| EmitError::TerminalUnavailable)?;
        if output.status.success() && output.stdout.trim_ascii() == b"ok" {
            Ok(())
        } else {
            Err(EmitError::TerminalUnavailable)
        }
    };
    let pressed = send("down");
    std::thread::sleep(Duration::from_millis(50));
    let released = send("up");
    pressed.and(released)
}
