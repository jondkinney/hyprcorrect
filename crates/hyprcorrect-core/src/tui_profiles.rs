//! Declarative external-editor contracts shared by launchers and the PTY bridge.
//! User profiles are data, never shell snippets or executable adapters.

use crate::{Config, secure_fs};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

const BUILTINS: &str = include_str!("../tui-profiles.toml");
const MAX_FILE_BYTES: usize = 64 * 1024;
const MAX_PROFILES: usize = 64;

#[derive(Clone, Debug, Serialize)]
pub struct Profile {
    pub name: String,
    pub commands: Vec<String>,
    pub editor_keys: Vec<String>,
    pub editor_env: Vec<String>,
    pub automatic: bool,
    pub paste_delay_ms: u16,
    pub key_delay_ms: u16,
    pub handoff_timeout_ms: u16,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Document {
    version: u8,
    profiles: Vec<Patch>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Patch {
    name: String,
    commands: Option<Vec<String>>,
    editor_keys: Option<Vec<String>>,
    editor_env: Option<Vec<String>>,
    automatic: Option<bool>,
    paste_delay_ms: Option<u16>,
    key_delay_ms: Option<u16>,
    handoff_timeout_ms: Option<u16>,
}

#[derive(Debug, Serialize)]
pub struct Catalog {
    pub version: u8,
    pub profiles: Vec<Profile>,
}

pub fn path() -> Result<PathBuf, String> {
    Config::path()
        .map(|p| p.with_file_name("tui-profiles.toml"))
        .map_err(|e| e.to_string())
}

impl Catalog {
    pub fn load() -> Result<Self, String> {
        Self::load_at(&path()?)
    }

    pub fn load_at(path: &Path) -> Result<Self, String> {
        let file = secure_fs::read_limited(path, MAX_FILE_BYTES).map_err(|e| e.to_string())?;
        let text = file
            .as_ref()
            .map(|f| std::str::from_utf8(&f.bytes).map_err(|_| "TUI profiles must be UTF-8"))
            .transpose()?;
        Self::parse(text)
    }

    fn parse(overrides: Option<&str>) -> Result<Self, String> {
        let mut catalog = Self {
            version: 1,
            profiles: Vec::new(),
        };
        for text in [Some(BUILTINS), overrides].into_iter().flatten() {
            if text.len() > MAX_FILE_BYTES {
                return Err("TUI profile file exceeds 64 KiB".into());
            }
            // Avoid rendering untrusted TOML excerpts/control bytes in a terminal.
            let doc: Document =
                toml::from_str(text).map_err(|_| "invalid TUI profile TOML or unknown field")?;
            if doc.version != 1 || doc.profiles.len() > MAX_PROFILES {
                return Err("TUI profiles require version = 1 and at most 64 profiles".into());
            }
            let mut names = BTreeSet::new();
            for patch in doc.profiles {
                if !identifier(&patch.name) || !names.insert(patch.name.clone()) {
                    return Err("invalid or duplicate TUI profile name".into());
                }
                let index = catalog.profiles.iter().position(|p| p.name == patch.name);
                let mut profile = index
                    .map(|i| catalog.profiles[i].clone())
                    .unwrap_or_else(|| Profile {
                        name: patch.name,
                        commands: Vec::new(),
                        editor_keys: Vec::new(),
                        editor_env: vec!["VISUAL".into(), "EDITOR".into()],
                        automatic: true,
                        paste_delay_ms: 80,
                        key_delay_ms: 60,
                        handoff_timeout_ms: 3000,
                    });
                macro_rules! replace {
                    ($($field:ident),*) => { $(if let Some(value) = patch.$field { profile.$field = value; })* };
                }
                replace!(
                    commands,
                    editor_keys,
                    editor_env,
                    automatic,
                    paste_delay_ms,
                    key_delay_ms,
                    handoff_timeout_ms
                );
                profile.validate()?;
                if let Some(index) = index {
                    catalog.profiles[index] = profile;
                } else {
                    catalog.profiles.push(profile);
                }
            }
        }
        if catalog.profiles.len() > MAX_PROFILES {
            return Err("at most 64 TUI profiles are supported".into());
        }
        let mut commands = BTreeSet::new();
        for profile in catalog.profiles.iter().filter(|p| p.automatic) {
            for command in &profile.commands {
                if !commands.insert(command) {
                    return Err(format!("multiple automatic TUI profiles claim {command}"));
                }
            }
        }
        if commands.len() > 128 {
            return Err("at most 128 automatic TUI commands are supported".into());
        }
        Ok(catalog)
    }

    pub fn named(&self, name: &str) -> Option<&Profile> {
        self.profiles.iter().find(|p| p.name == name)
    }

    pub fn for_command(&self, command: &str) -> Option<&Profile> {
        let name = Path::new(command).file_name()?.to_str()?;
        self.profiles
            .iter()
            .find(|p| p.automatic && p.commands.iter().any(|c| c == name))
    }

    pub fn automatic_commands(&self) -> Vec<&str> {
        self.profiles
            .iter()
            .filter(|p| p.automatic)
            .flat_map(|p| p.commands.iter().map(String::as_str))
            .collect()
    }
}

impl Profile {
    pub fn custom(keys: Vec<String>) -> Result<Self, String> {
        let profile = Self {
            name: "custom".into(),
            commands: vec!["custom".into()],
            editor_keys: keys,
            editor_env: vec!["VISUAL".into(), "EDITOR".into()],
            automatic: false,
            paste_delay_ms: 80,
            key_delay_ms: 60,
            handoff_timeout_ms: 3000,
        };
        profile.validate()?;
        Ok(profile)
    }

    fn validate(&self) -> Result<(), String> {
        if !(1..=8).contains(&self.commands.len())
            || self.commands.iter().any(|c| !command_name(c))
            || self.commands.iter().collect::<BTreeSet<_>>().len() != self.commands.len()
        {
            return Err("a TUI profile needs 1–8 distinct, safe command names".into());
        }
        if !(1..=4).contains(&self.editor_keys.len()) {
            return Err("editor_keys must contain 1–4 sequential keys".into());
        }
        for key in &self.editor_keys {
            encode_key(key)?;
        }
        if !(1..=4).contains(&self.editor_env.len())
            || self.editor_env.iter().any(|e| !editor_variable(e))
            || self.editor_env.iter().collect::<BTreeSet<_>>().len() != self.editor_env.len()
        {
            return Err(
                "editor_env needs 1–4 distinct EDITOR, VISUAL or APP_EDITOR variables".into(),
            );
        }
        if !(20..=1000).contains(&self.paste_delay_ms)
            || !(10..=500).contains(&self.key_delay_ms)
            || !(500..=10000).contains(&self.handoff_timeout_ms)
        {
            return Err(
                "TUI timing outside bounds: paste 20–1000, key 10–500, handoff 500–10000 ms".into(),
            );
        }
        Ok(())
    }

    pub fn wire(&self, command: &str) -> Result<String, String> {
        self.validate()?;
        validate_program(command)?;
        let keys: Vec<Vec<u8>> = self
            .editor_keys
            .iter()
            .map(|k| encode_key(k))
            .collect::<Result<_, _>>()?;
        serde_json::to_string(&serde_json::json!({
            "version": 1, "command": command, "editor_keys": keys, "editor_env": self.editor_env,
            "paste_delay_ms": self.paste_delay_ms, "key_delay_ms": self.key_delay_ms,
            "handoff_timeout_ms": self.handoff_timeout_ms,
        }))
        .map_err(|e| e.to_string())
    }
}

pub fn validate_program(command: &str) -> Result<(), String> {
    if command.is_empty()
        || command.len() > 4096
        || command.starts_with('-')
        || command.chars().any(char::is_control)
    {
        return Err("invalid TUI executable path or name".into());
    }
    Ok(())
}

fn identifier(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && s.as_bytes()[0].is_ascii_lowercase()
        && s.bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"_-".contains(&b))
}

fn command_name(s: &str) -> bool {
    identifier(s)
        && !matches!(
            s,
            "hyprcorrect"
                | "htui"
                | "hcodex"
                | "hclaude"
                | "hkimi"
                | "if"
                | "then"
                | "else"
                | "elif"
                | "fi"
                | "case"
                | "esac"
                | "for"
                | "select"
                | "while"
                | "until"
                | "do"
                | "done"
                | "in"
                | "function"
                | "time"
                | "coproc"
                | "repeat"
                | "foreach"
                | "end"
                | "alias"
                | "unalias"
                | "typeset"
                | "declare"
                | "local"
                | "export"
                | "readonly"
                | "unset"
                | "command"
                | "builtin"
                | "exec"
                | "eval"
                | "source"
                | "return"
                | "exit"
                | "break"
                | "continue"
                | "read"
                | "printf"
                | "echo"
                | "test"
                | "true"
                | "false"
                | "set"
                | "shift"
                | "trap"
                | "cd"
                | "pwd"
                | "umask"
                | "hash"
                | "bind"
                | "enable"
                | "help"
                | "history"
                | "jobs"
                | "fg"
                | "bg"
                | "wait"
                | "kill"
                | "disown"
                | "suspend"
                | "ulimit"
                | "complete"
                | "compgen"
                | "compopt"
                | "getopts"
                | "shopt"
                | "mapfile"
                | "readarray"
                | "sh"
                | "bash"
                | "zsh"
                | "env"
                | "sudo"
        )
}

fn editor_variable(s: &str) -> bool {
    matches!(s, "VISUAL" | "EDITOR")
        || (s.len() <= 64
            && s.len() > 7
            && s.ends_with("_EDITOR")
            && s.as_bytes()[0].is_ascii_uppercase()
            && !s.starts_with("HYPRCORRECT_")
            && s.bytes()
                .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_'))
}

/// Portable terminal keys; never accept a submission, EOF, or interrupt key.
fn encode_key(key: &str) -> Result<Vec<u8>, String> {
    let lower = key.to_ascii_lowercase();
    let (alt, rest) = lower
        .strip_prefix("alt+")
        .map_or((false, lower.as_str()), |k| (true, k));
    let data = if let Some(letter) = rest.strip_prefix("ctrl+") {
        if letter.len() != 1
            || !letter.as_bytes()[0].is_ascii_lowercase()
            || matches!(letter, "c" | "d" | "j" | "m")
        {
            return Err("editor key must be a non-submitting Ctrl+letter".into());
        }
        vec![letter.as_bytes()[0] - b'a' + 1]
    } else if let Some(number) = rest
        .strip_prefix('f')
        .and_then(|n| n.parse::<u8>().ok())
        .filter(|n| (1..=12).contains(n))
    {
        match number {
            1..=4 => vec![27, b'O', b'P' + number - 1],
            _ => format!(
                "\x1b[{}~",
                [15, 17, 18, 19, 20, 21, 23, 24][usize::from(number - 5)]
            )
            .into_bytes(),
        }
    } else if rest.len() == 1 && rest.as_bytes()[0].is_ascii_alphanumeric() {
        // Preserve an uppercase leader suffix.
        vec![*key.as_bytes().last().unwrap()]
    } else {
        return Err(
            "unsupported editor key; use Ctrl+letter, Alt+letter, F1–F12 or a letter/digit".into(),
        );
    };
    Ok(if alt { [vec![27], data].concat() } else { data })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profiles_share_commands_only_when_explicit_and_overrides_merge() {
        let catalog = Catalog::parse(Some("version=1\n[[profiles]]\nname='opencode'\neditor_keys=['ctrl+y']\n[[profiles]]\nname='codex'\nautomatic=false")).unwrap();
        assert!(catalog.for_command("codex").is_none());
        assert_eq!(catalog.for_command("/opt/kimi").unwrap().name, "kimi");
        assert_eq!(catalog.named("kimi-cli").unwrap().editor_keys, ["ctrl+o"]);
        let p = catalog.for_command("opencode").unwrap();
        assert_eq!(p.editor_keys, ["ctrl+y"]);
        assert_eq!(p.editor_env, ["VISUAL", "EDITOR"]);
    }

    #[test]
    fn custom_profiles_extend_catalog_without_code_and_encode_sequences() {
        let catalog = Catalog::parse(Some("version=1\n[[profiles]]\nname='example'\ncommands=['example','example-cli']\neditor_keys=['ctrl+x','E']\neditor_env=['EXAMPLE_EDITOR','VISUAL']")).unwrap();
        let p = catalog.for_command("example-cli").unwrap();
        let wire: serde_json::Value =
            serde_json::from_str(&p.wire("/opt/example-cli").unwrap()).unwrap();
        assert_eq!(wire["editor_keys"], serde_json::json!([[24], [69]]));
        assert_eq!(wire["command"], "/opt/example-cli");
        assert_eq!(encode_key("alt+ctrl+e").unwrap(), b"\x1b\x05");
        assert_eq!(encode_key("F4").unwrap(), b"\x1bOS");
    }

    #[test]
    fn reject_ambiguous_unsafe_unbounded_and_unknown_configuration() {
        for text in [
            "version=2\nprofiles=[]",
            "version=1\nprofiles=[]\nunknown=1",
            "version=1\n[[profiles]]\nname='codex'\nunknown=1",
            "version=1\n[[profiles]]\nname='codex'\n[[profiles]]\nname='codex'",
            "version=1\n[[profiles]]\nname='claude'\ncommands=['codex']",
            "version=1\n[[profiles]]\nname='codex'\neditor_env=['PATH']",
            "version=1\n[[profiles]]\nname='codex'\neditor_keys=[]",
            "version=1\n[[profiles]]\nname='codex'\npaste_delay_ms=0",
            "version=1\n[[profiles]]\nname='codex'\nhandoff_timeout_ms=60000",
        ] {
            assert!(Catalog::parse(Some(text)).is_err(), "{text}");
        }
        for command in [
            "../codex",
            "$(id)",
            "some command",
            "bash",
            "htui",
            "if",
            "a\nx",
            "a:b",
        ] {
            assert!(!command_name(command), "{command}");
        }
        for key in [
            "enter",
            "ctrl+m",
            "ctrl+j",
            "ctrl+c",
            "ctrl+d",
            "alt+ctrl+m",
            "\n",
            "super+f",
            "ctrl+xx",
            "f99",
        ] {
            assert!(encode_key(key).is_err(), "{key}");
        }
        assert!(Catalog::parse(Some(&" ".repeat(MAX_FILE_BYTES + 1))).is_err());
    }
}
