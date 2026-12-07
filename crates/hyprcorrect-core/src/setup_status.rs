//! Bounded, versioned installer status shared by the native CLI and Preferences.
//! A successful status request means the checks ran, not that every check is ready.

use serde::{Deserialize, Serialize};

pub const MAX_WIRE_BYTES: usize = 16 * 1024;
const MAX_MESSAGE_CHARS: usize = 512;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Ready,
    Missing,
    Attention,
    Unavailable,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Check {
    pub state: State,
    pub message: String,
}

impl Check {
    pub fn new(state: State, message: impl AsRef<str>) -> Self {
        Self {
            state,
            message: message.as_ref().chars().take(MAX_MESSAGE_CHARS).collect(),
        }
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Snapshot {
    pub version: u8,
    pub desktop: Check,
    pub bash: Check,
    pub zsh: Check,
    pub tui_launchers: Check,
}

impl Snapshot {
    fn validate(&self) -> Result<(), String> {
        if self.version != 1 {
            return Err(
                "Unsupported setup status version; reopen Preferences after updating.".into(),
            );
        }
        for check in [&self.desktop, &self.bash, &self.zsh, &self.tui_launchers] {
            if check.message.len() > MAX_MESSAGE_CHARS * 4
                || check.message.chars().count() > MAX_MESSAGE_CHARS
            {
                return Err("Setup status message exceeds its limit.".into());
            }
        }
        Ok(())
    }

    pub fn encode(&self) -> Result<Vec<u8>, String> {
        self.validate()?;
        let bytes = serde_json::to_vec(self).map_err(|e| e.to_string())?;
        if bytes.len() > MAX_WIRE_BYTES {
            return Err("Setup status exceeds its size limit.".into());
        }
        Ok(bytes)
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, String> {
        if bytes.len() > MAX_WIRE_BYTES {
            return Err("Setup status exceeds its size limit.".into());
        }
        let status: Self = serde_json::from_slice(bytes).map_err(|e| e.to_string())?;
        status.validate()?;
        Ok(status)
    }

    pub fn details(&self) -> String {
        format!(
            "Desktop: {}\nBash: {}\nZsh: {}\nTUI launchers: {}",
            self.desktop.message, self.bash.message, self.zsh.message, self.tui_launchers.message
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_requires_the_exact_bounded_versioned_schema() {
        let mut report = Snapshot {
            version: 1,
            desktop: Check::new(State::Ready, "saved desktop setup is ready"),
            bash: Check::new(State::Missing, "no managed block"),
            zsh: Check::new(State::Unavailable, "cannot read profile"),
            tui_launchers: Check::new(State::Attention, "launchers need repair"),
        };
        let decoded = Snapshot::decode(&report.encode().unwrap()).unwrap();
        assert_eq!(decoded.desktop.state, State::Ready);
        assert_eq!(decoded.bash.state, State::Missing);
        assert_eq!(decoded.zsh.state, State::Unavailable);
        assert_eq!(decoded.tui_launchers.state, State::Attention);
        let mut exact = report.encode().unwrap();
        exact.resize(MAX_WIRE_BYTES, b' ');
        assert!(Snapshot::decode(&exact).is_ok());
        exact.push(b' ');
        assert!(Snapshot::decode(&exact).is_err());
        for bytes in [
            b"null".as_slice(),
            b"[]",
            b"true",
            b"1",
            b"{}",
            b"{",
            b"\"ready\"",
        ] {
            assert!(Snapshot::decode(bytes).is_err());
        }
        let mut value = serde_json::to_value(&report).unwrap();
        value["bash"]["state"] = "maybe".into();
        assert!(Snapshot::decode(&serde_json::to_vec(&value).unwrap()).is_err());
        value["bash"]["state"] = "ready".into();
        value["version"] = 2.into();
        assert!(Snapshot::decode(&serde_json::to_vec(&value).unwrap()).is_err());
        value["version"] = 1.into();
        value["bash"]["message"] = "x".repeat(MAX_MESSAGE_CHARS + 1).into();
        assert!(Snapshot::decode(&serde_json::to_vec(&value).unwrap()).is_err());
        assert!(Snapshot::decode(&vec![b' '; MAX_WIRE_BYTES + 1]).is_err());
        report.desktop.message = "\0".repeat(MAX_MESSAGE_CHARS);
        assert!(report.encode().unwrap().len() < MAX_WIRE_BYTES);
    }
}
