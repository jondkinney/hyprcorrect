//! Core logic for hyprcorrect: configuration, the keystroke buffer,
//! replacement planning, and the correction-provider interface.
//!
//! This crate has no GUI or platform dependencies. See `DESIGN.md` at
//! the repository root for the architecture.

#[cfg(target_os = "linux")]
pub mod agent_launchers;
pub mod bounded_process;
pub mod buffer;
pub mod chord;
pub mod config;
pub mod definitions;
#[cfg(target_os = "linux")]
pub mod desktop_setup;
mod http;
pub mod input;
pub mod languagetool;
pub mod llm;
pub mod providers;
pub mod replace;
pub mod runtime;
pub mod secrets;
pub mod secure_fs;
#[cfg(target_os = "linux")]
pub mod setup_status;
#[cfg(unix)]
pub mod shell_setup;
#[cfg(target_os = "linux")]
pub mod tui_profiles;

pub use buffer::{
    Buffer, EMOJI_MARKER, Key, NearbyWord, ResetKind, Sentence, SentenceAtCaret, WordAtCaret,
};
pub use chord::{Chord, ChordError};
pub use config::{
    Behavior, Config, ConfigError, DefinitionSource, Hotkeys, LanguageToolConfig, LlmConfig,
    Privacy, ProviderId, Providers, ResetKeys,
};
pub use definitions::{define, define_online};
pub use languagetool::{LanguageToolError, LanguageToolProvider};
pub use llm::{LlmError, LlmProvider};
pub use providers::{Context, Correction, CorrectionProvider, OfflineProvider};
pub use replace::{Edit, EmitOp, plan_sentence_replacement, plan_word_replacement};

/// hyprcorrect's version string, surfaced by the CLI and the About pane.
pub fn version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}
