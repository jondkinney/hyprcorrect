//! Linux / Wayland platform backend.
//!
//! - Keyboard state: `evdev` modifiers and explicit shortcut recording.
//! - Input: directed Hyprland shortcuts to editor-owned input adapters.
//! - Hotkeys: an inline `hyprctl keyword bind` whose `exec` raises
//!   `SIGUSR1` on the daemon. (Hyprland-specific by design; the
//!   `GlobalShortcuts` portal is the planned cross-compositor route —
//!   see `DESIGN.md`.)
//! - Focus: Hyprland's IPC event socket (`.socket2.sock`).
//! - Tray: `ksni`.
//!
//! Implemented from milestone M1. See `DESIGN.md`.

pub mod capture;
pub mod chord_capture;
pub mod companion;
pub mod emit;
pub mod focus;
pub mod hotkey;
pub mod tray;
pub mod window_rules;
