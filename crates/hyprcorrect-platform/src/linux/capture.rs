//! Linux modifier monitoring and explicit shortcut recording.
//!
//! evdev supplies physical modifier press/release state so forwarded shortcuts
//! do not inherit held keys. xkbcommon resolves a key's name only while the
//! user is recording a shortcut in Preferences. No typed characters, mouse
//! events, text buffers, or correction-position history are collected.

use std::collections::HashMap;
use std::io::ErrorKind;
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

use evdev::{Device, EventSummary, KeyCode};
use xkbcommon::xkb;

use crate::linux::chord_capture::ChordCaptureSlot;

/// An error starting keyboard shortcut monitoring.
#[derive(Debug, thiserror::Error)]
pub enum CaptureError {
    /// No keyboard devices were found under `/dev/input`.
    #[error("no keyboard devices found under /dev/input")]
    NoKeyboards,
    /// `/dev/input` devices exist but could not be opened.
    #[error(
        "permission denied reading /dev/input — add your user to the 'input' group (`sudo usermod -aG input $USER`) and log back in"
    )]
    Permission,
    /// The keyboard layout could not be compiled by xkbcommon.
    #[error("could not compile the keyboard layout (xkbcommon)")]
    Keymap,
}

/// Watch keyboard modifier state and serve explicit shortcut recordings.
/// One thread per keyboard runs until the device disappears or the daemon exits.
///
/// # Errors
/// See [`CaptureError`].
pub fn start(chord_capture: Arc<ChordCaptureSlot>) -> Result<(), CaptureError> {
    // Compile the keymap once, up front, so a broken layout fails fast
    // with a clear error rather than a silent no-events daemon.
    let keymap_text = {
        let context = xkb::Context::new(xkb::CONTEXT_NO_FLAGS);
        let keymap = xkb::Keymap::new_from_names(
            &context,
            "",
            "",
            "",
            "",
            None,
            xkb::KEYMAP_COMPILE_NO_FLAGS,
        )
        .ok_or(CaptureError::Keymap)?;
        keymap.get_as_string(xkb::KEYMAP_FORMAT_TEXT_V1)
    };

    let keyboards = keyboard_devices()?;
    let mods = MODS_WATCH
        .get_or_init(|| Arc::new(ModsWatch::new()))
        .clone();
    for (idx, device) in keyboards.into_iter().enumerate() {
        let keymap_text = keymap_text.clone();
        let chord_capture = chord_capture.clone();
        let mods = mods.clone();
        thread::spawn(move || {
            read_device(device, idx as u32, &keymap_text, &chord_capture, &mods);
            // An unplugged keyboard must not leave a modifier latched forever.
            mods.update(idx as u32, 0);
        });
    }
    Ok(())
}

/// Wait until physical Ctrl/Shift/Alt/Super keys are released before forwarding
/// an editor shortcut. This observes modifier state, not typing history.
/// Returns immediately before [`start`] has been called (standalone helpers).
pub fn wait_mods_clear(timeout: Duration) -> bool {
    MODS_WATCH
        .get()
        .is_none_or(|watch| watch.wait_clear(timeout))
}

static MODS_WATCH: OnceLock<Arc<ModsWatch>> = OnceLock::new();

/// Shared tracker of which chord modifiers are currently held, keyed
/// by input-device index. The capture thread per device writes its
/// xkb modifier mask after every key event; [`wait_mods_clear`]
/// reads the union.
struct ModsWatch {
    inner: Mutex<HashMap<u32, u8>>,
    cv: Condvar,
}

const MOD_CTRL: u8 = 1 << 0;
const MOD_ALT: u8 = 1 << 1;
const MOD_SHIFT: u8 = 1 << 2;
const MOD_SUPER: u8 = 1 << 3;

impl ModsWatch {
    fn new() -> Self {
        Self {
            inner: Mutex::new(HashMap::new()),
            cv: Condvar::new(),
        }
    }

    /// Update this device's modifier mask. Notifies the condvar so
    /// any `wait_clear` caller re-checks.
    fn update(&self, device_id: u32, mask: u8) {
        let mut guard = self.inner.lock().expect("mods poisoned");
        let entry = guard.entry(device_id).or_insert(0);
        if *entry != mask {
            *entry = mask;
            self.cv.notify_all();
        }
    }

    /// Returns `true` once every recorded device reports a zero
    /// mask, or `false` if `timeout` elapses first.
    fn wait_clear(&self, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        let mut guard = self.inner.lock().expect("mods poisoned");
        loop {
            if guard.values().all(|&m| m == 0) {
                return true;
            }
            let now = Instant::now();
            if now >= deadline {
                return false;
            }
            let (g, res) = self
                .cv
                .wait_timeout(guard, deadline - now)
                .expect("mods poisoned");
            guard = g;
            if res.timed_out() && !guard.values().all(|&m| m == 0) {
                return false;
            }
        }
    }
}

/// Read the chord-modifier mask from `state`.
fn mods_mask(state: &xkb::State) -> u8 {
    let active = |m: &str| state.mod_name_is_active(m, xkb::STATE_MODS_EFFECTIVE);
    let mut mask = 0;
    if active(xkb::MOD_NAME_CTRL) {
        mask |= MOD_CTRL;
    }
    if active(xkb::MOD_NAME_ALT) {
        mask |= MOD_ALT;
    }
    if active(xkb::MOD_NAME_SHIFT) {
        mask |= MOD_SHIFT;
    }
    if active(xkb::MOD_NAME_LOGO) {
        mask |= MOD_SUPER;
    }
    mask
}

/// Enumerate `/dev/input` and return the devices that look like
/// keyboards (those that can emit letter keys).
fn keyboard_devices() -> Result<Vec<Device>, CaptureError> {
    let entries = match std::fs::read_dir("/dev/input") {
        Ok(entries) => entries,
        Err(e) if e.kind() == ErrorKind::PermissionDenied => {
            return Err(CaptureError::Permission);
        }
        Err(_) => return Err(CaptureError::NoKeyboards),
    };

    let mut keyboards = Vec::new();
    let mut permission_denied = false;
    for entry in entries.flatten() {
        let path = entry.path();
        let is_event_node = path
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.starts_with("event"));
        if !is_event_node {
            continue;
        }
        match Device::open(&path) {
            Ok(device) if is_keyboard(&device) => keyboards.push(device),
            Ok(_) => {}
            Err(e) if e.kind() == ErrorKind::PermissionDenied => {
                permission_denied = true;
            }
            Err(_) => {}
        }
    }

    if !keyboards.is_empty() {
        Ok(keyboards)
    } else if permission_denied {
        Err(CaptureError::Permission)
    } else {
        Err(CaptureError::NoKeyboards)
    }
}

/// A device is treated as a keyboard if it can emit letter keys.
fn is_keyboard(device: &Device) -> bool {
    device
        .supported_keys()
        .is_some_and(|keys| keys.contains(KeyCode::KEY_A))
}

/// Track every keyboard independently. Remappers may duplicate events, but
/// dropping a release from one device would leave that device's mask latched.
/// The recording slot already accepts at most one chord per recording request.
fn read_device(
    mut device: Device,
    device_id: u32,
    keymap_text: &str,
    chord_capture: &ChordCaptureSlot,
    mods: &ModsWatch,
) {
    let context = xkb::Context::new(xkb::CONTEXT_NO_FLAGS);
    let Some(keymap) = xkb::Keymap::new_from_string(
        &context,
        keymap_text.to_owned(),
        xkb::KEYMAP_FORMAT_TEXT_V1,
        xkb::KEYMAP_COMPILE_NO_FLAGS,
    ) else {
        return;
    };
    let mut state = xkb::State::new(&keymap);
    loop {
        let Ok(events) = device.fetch_events() else {
            return;
        };
        for input in events {
            let EventSummary::Key(_, code, value) = input.destructure() else {
                continue;
            };
            if !matches!(value, 0 | 1) {
                continue;
            }
            let keycode = xkb::Keycode::new(u32::from(code.0) + 8);
            if value == 1
                && chord_capture.is_armed()
                && let Some(chord) = chord_from_state(&state, keycode)
            {
                chord_capture.try_emit(chord);
            }
            state.update_key(
                keycode,
                if value == 0 {
                    xkb::KeyDirection::Up
                } else {
                    xkb::KeyDirection::Down
                },
            );
            mods.update(device_id, mods_mask(&state));
        }
    }
}

/// Build the chord string for a key pressed in chord-record mode:
/// the currently-held SUPER/CTRL/SHIFT/ALT modifiers, plus the
/// canonical name of the non-modifier key. Returns `None` for
/// modifier-only presses so prefs can keep recording until the user
/// hits a real key.
///
/// Format matches [`hyprcorrect_core::Chord::parse`] exactly and uses
/// the canonical modifier order, e.g.
/// `"CTRL+SHIFT+ALT+SUPER+F"` or `"CTRL+SPACE"` or bare `"F1"`.
fn chord_from_state(state: &xkb::State, keycode: xkb::Keycode) -> Option<String> {
    let sym = state.key_get_one_sym(keycode).raw();
    if is_modifier_keysym(sym) {
        return None;
    }
    let key_token = chord_key_token(sym)?;

    let active = |m: &str| state.mod_name_is_active(m, xkb::STATE_MODS_EFFECTIVE);
    // Canonical order — CTRL, SHIFT, ALT, SUPER — matching
    // `hyprcorrect_core::Chord::Display` and `hyprland_modifiers` so a
    // freshly recorded chord round-trips to the same string the rest of
    // the app renders.
    let mut parts: Vec<&str> = Vec::new();
    if active(xkb::MOD_NAME_CTRL) {
        parts.push("CTRL");
    }
    if active(xkb::MOD_NAME_SHIFT) {
        parts.push("SHIFT");
    }
    if active(xkb::MOD_NAME_ALT) {
        parts.push("ALT");
    }
    if active(xkb::MOD_NAME_LOGO) {
        parts.push("SUPER");
    }
    Some(if parts.is_empty() {
        key_token
    } else {
        format!("{}+{key_token}", parts.join("+"))
    })
}

/// The token used in chord strings for a non-modifier keysym.
/// Letters become uppercase ASCII; common named keys (Space, F-row,
/// arrows, etc.) use the same UPPERCASE tokens
/// [`hyprcorrect_core::Chord::parse`] accepts; anything else falls
/// back to xkb's canonical keysym name uppercased.
fn chord_key_token(sym: u32) -> Option<String> {
    // Canonical chord tokens. Match the form used by vernier and
    // the rest of the hyprcorrect UI so the recorded chord round-
    // trips cleanly and the chip renderer doesn't need a second
    // translation layer. Hyprland accepts the long xkb keysym
    // names (Escape, Return, BackSpace, ...) case-insensitively,
    // so the only tokens that need translation back to xkb names
    // at hyprctl-bind time are ESC and ENTER — handled in
    // `Chord::hyprland_key`.
    let named = match sym {
        0xff1b => Some("ESC"),            // Escape
        0xff0d | 0xff8d => Some("ENTER"), // Return / KP_Enter
        0xff09 => Some("TAB"),            // Tab
        0xff08 => Some("BACKSPACE"),      // BackSpace
        0xffff => Some("DELETE"),         // Delete
        0xff52 => Some("UP"),             // Up
        0xff54 => Some("DOWN"),           // Down
        0xff51 => Some("LEFT"),           // Left
        0xff53 => Some("RIGHT"),          // Right
        0x20 => Some("SPACE"),            // space
        0x2b => Some("PLUS"),             // +  (avoid colliding with the modifier separator)
        0x2d => Some("MINUS"),            // -
        0x3d => Some("EQUAL"),            // =
        _ => None,
    };
    if let Some(token) = named {
        return Some(token.to_string());
    }
    if (0x21..=0x7E).contains(&sym) {
        // Printable ASCII keysyms (letters, digits, punctuation) are
        // identical to their codepoint; lowercase letters get folded
        // up so `Chord::parse` round-trips.
        let ch = char::from_u32(sym)?.to_ascii_uppercase();
        return Some(ch.to_string());
    }
    let name = xkb::keysym_get_name(xkb::Keysym::from(sym));
    if name.is_empty() {
        return None;
    }
    Some(name.to_ascii_uppercase())
}

fn is_modifier_keysym(sym: u32) -> bool {
    (0xffe1..=0xffee).contains(&sym)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn duplicate_devices_must_each_release_their_modifiers() {
        let watch = ModsWatch::new();
        watch.update(0, MOD_CTRL | MOD_SHIFT);
        watch.update(1, MOD_CTRL | MOD_SHIFT);
        watch.update(0, 0);
        assert!(!watch.wait_clear(Duration::ZERO));
        watch.update(1, 0);
        assert!(watch.wait_clear(Duration::ZERO));
    }

    #[test]
    fn a_release_wakes_the_waiting_request() {
        let watch = Arc::new(ModsWatch::new());
        watch.update(0, MOD_SUPER);
        let waiting = watch.clone();
        let worker = thread::spawn(move || waiting.wait_clear(Duration::from_secs(1)));
        watch.update(0, 0);
        assert!(worker.join().unwrap());
    }
}
