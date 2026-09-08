//! Text acquired from an editor, rather than reconstructed from key presses.
//!
//! Offsets here are UTF-8 bytes. Adapters must convert their native cursor
//! units at the boundary. A replacement carries its original snapshot so a
//! caller can reject it when the editor has changed during a provider call.

use std::ops::Range;

use crate::Buffer;

pub const MAX_TEXT_BYTES: usize = 32 * 1024;
pub const MAX_TARGET_BYTES: usize = 8 * 1024;
pub const MAX_FRAME_BYTES: usize = MAX_TEXT_BYTES + 32;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Boundary {
    Word,
    Sentence,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Word,
    Sentence,
    Review,
    ReviewLlm,
}

impl Action {
    pub fn boundary(self) -> Boundary {
        match self {
            Self::Word => Boundary::Word,
            _ => Boundary::Sentence,
        }
    }

    pub fn is_review(self) -> bool {
        matches!(self, Self::Review | Self::ReviewLlm)
    }

    pub fn terminal_key(self) -> &'static str {
        match self {
            Self::Word => "f",
            Self::Sentence => "g",
            Self::Review => "r",
            Self::ReviewLlm => "l",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Snapshot {
    pub text: String,
    pub cursor: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    pub snapshot: Snapshot,
    /// Text to correct, excluding punctuation/whitespace after the last word.
    pub range: Range<usize>,
}

impl Snapshot {
    pub fn new(text: String, cursor: usize) -> Result<Self, String> {
        if text.len() > MAX_TEXT_BYTES {
            return Err("input exceeds 32 KiB".into());
        }
        if !text.is_char_boundary(cursor) {
            return Err("cursor is outside the text or splits a UTF-8 character".into());
        }
        if text
            .chars()
            .any(|c| c.is_control() && c != '\n' && c != '\t')
        {
            return Err("input contains unsupported control characters".into());
        }
        Ok(Self { text, cursor })
    }

    /// Choose only text BEFORE the cursor. Newlines are hard boundaries, so
    /// a sentence correction cannot consume a prompt or a previous input line.
    pub fn target(&self, boundary: Boundary) -> Option<Target> {
        let before = &self.text[..self.cursor];
        let line_start = before.rfind('\n').map_or(0, |i| i + 1);
        let line = &before[line_start..];
        let buffer = Buffer::from_text(line.into(), line.len())?;
        let (text, trailing) = match boundary {
            Boundary::Word => {
                let word = buffer.word_at_caret()?;
                (word.word, word.trailing)
            }
            Boundary::Sentence => {
                let sentence = buffer.sentence_at_caret()?;
                (sentence.sentence, sentence.trailing)
            }
        };
        if text.len() > MAX_TARGET_BYTES {
            return None;
        }
        let end = self.cursor - trailing.len();
        let start = end - text.len();
        Some(Target {
            snapshot: self.clone(),
            range: start..end,
        })
    }

    /// Express a correction as a range ending at the original caret. Input
    /// methods insert at the caret, so include unchanged trailing punctuation
    /// and whitespace in the replacement rather than moving the cursor.
    pub fn edit_before_cursor<'a>(
        &self,
        desired: &'a Self,
    ) -> Result<(Range<usize>, &'a str), String> {
        if self.text[self.cursor..] != desired.text[desired.cursor..] {
            return Err("replacement would change text after the cursor".into());
        }
        let start = self.text[..self.cursor]
            .chars()
            .zip(desired.text[..desired.cursor].chars())
            .take_while(|(a, b)| a == b)
            .map(|(c, _)| c.len_utf8())
            .sum::<usize>();
        let replacement = &desired.text[start..desired.cursor];
        if self.cursor - start > MAX_TARGET_BYTES || replacement.len() > MAX_TARGET_BYTES {
            return Err("replacement range exceeds 8 KiB".into());
        }
        Ok((start..self.cursor, replacement))
    }
}

impl Target {
    pub fn original(&self) -> &str {
        &self.snapshot.text[self.range.clone()]
    }

    pub fn replace(&self, current: &Snapshot, replacement: &str) -> Result<Snapshot, String> {
        if current != &self.snapshot {
            return Err("text or cursor changed; correction cancelled".into());
        }
        if replacement.len() > MAX_TARGET_BYTES {
            return Err("replacement exceeds 8 KiB".into());
        }
        let mut text = current.text.clone();
        text.replace_range(self.range.clone(), replacement);
        let cursor = current.cursor - self.range.len() + replacement.len();
        Snapshot::new(text, cursor)
    }
}

/// Shell wire format: ASCII cursor offset, NUL, UTF-8 input, NUL. Text is
/// never executable shell syntax and never travels in argv/environment.
pub fn decode_frame(bytes: &[u8], character_cursor: bool) -> Result<Snapshot, String> {
    if bytes.len() > MAX_FRAME_BYTES {
        return Err("input frame exceeds its size limit".into());
    }
    let mut fields = bytes.split(|b| *b == 0);
    let cursor = fields.next().ok_or("missing cursor")?;
    if cursor.is_empty() || cursor.len() > 10 || !cursor.iter().all(u8::is_ascii_digit) {
        return Err("invalid cursor".into());
    }
    let cursor: usize = std::str::from_utf8(cursor)
        .map_err(|_| "invalid cursor")?
        .parse()
        .map_err(|_| "invalid cursor")?;
    let text = std::str::from_utf8(fields.next().ok_or("missing text")?)
        .map_err(|_| "input is not UTF-8")?;
    if fields.next() != Some(&[][..]) || fields.next().is_some() {
        return Err("expected exactly cursor-NUL-text-NUL".into());
    }
    let cursor = if character_cursor {
        char_to_byte(text, cursor).ok_or("cursor is outside the text")?
    } else {
        cursor
    };
    Snapshot::new(text.to_string(), cursor)
}

pub fn encode_frame(snapshot: &Snapshot, character_cursor: bool) -> Vec<u8> {
    let cursor = if character_cursor {
        snapshot.text[..snapshot.cursor].chars().count()
    } else {
        snapshot.cursor
    };
    let mut out = format!("{cursor}\0").into_bytes();
    out.extend_from_slice(snapshot.text.as_bytes());
    out.push(0);
    out
}

pub fn char_to_byte(text: &str, offset: usize) -> Option<usize> {
    text.char_indices()
        .map(|(i, _)| i)
        .chain(std::iter::once(text.len()))
        .nth(offset)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn editor_range_edits_preserve_suffix_and_validate_utf8_offsets() {
        let original = Snapshot::new("😀 teh,  tail".into(), "😀 teh,  ".len()).unwrap();
        let target = original.target(Boundary::Word).unwrap();
        let desired = target.replace(&original, "those").unwrap();
        let (range, replacement) = original.edit_before_cursor(&desired).unwrap();
        let mut actual = original.text.clone();
        actual.replace_range(range, replacement);
        assert_eq!(actual, desired.text);
        assert_eq!(&desired.text[desired.cursor..], "tail");
        let wrong = Snapshot::new("😀 those,  wrong".into(), desired.cursor).unwrap();
        assert!(original.edit_before_cursor(&wrong).is_err());
    }

    #[test]
    fn replacement_preserves_repeated_words_punctuation_and_text_after_cursor() {
        let snapshot = Snapshot::new("teh one teh,  suffix".into(), 14).unwrap();
        let target = snapshot.target(Boundary::Word).unwrap();
        assert_eq!(target.original(), "teh");
        assert_eq!(
            target.replace(&snapshot, "the").unwrap().text,
            "teh one the,  suffix"
        );
    }

    #[test]
    fn sentence_stops_at_cursor_and_previous_sentence_or_newline() {
        for (text, cursor, expected) in [
            ("First.  Teh second part later", 18, "Teh second"),
            ("previous line\nTeh next.", 23, "Teh next."),
        ] {
            let snapshot = Snapshot::new(text.into(), cursor).unwrap();
            assert_eq!(
                snapshot.target(Boundary::Sentence).unwrap().original(),
                expected
            );
        }
    }

    #[test]
    fn editing_or_moving_cursor_invalidates_a_pending_replacement() {
        let snapshot = Snapshot::new("teh rest".into(), 3).unwrap();
        let target = snapshot.target(Boundary::Word).unwrap();
        for current in [
            Snapshot::new("teh rests".into(), 3).unwrap(),
            Snapshot::new(snapshot.text.clone(), 4).unwrap(),
        ] {
            assert!(target.replace(&current, "the").is_err());
        }
    }

    #[test]
    fn replacement_length_adjusts_the_cursor_and_preserves_the_suffix() {
        let snapshot = Snapshot::new("cafe,  rest".into(), 7).unwrap();
        let target = snapshot.target(Boundary::Word).unwrap();
        let result = target.replace(&snapshot, "cafés").unwrap();
        assert_eq!(result.text, "cafés,  rest");
        assert_eq!(result.cursor, "cafés,  ".len());
        assert_eq!(&result.text[result.cursor..], "rest");
    }

    #[test]
    fn unicode_cursor_units_round_trip_without_losing_newlines() {
        let bytes = "6\0café x\n\0".as_bytes();
        let chars = "5\0café x\n\0".as_bytes();
        let snapshot = decode_frame(bytes, false).unwrap();
        assert_eq!(snapshot, decode_frame(chars, true).unwrap());
        assert_eq!(encode_frame(&snapshot, false), bytes);
        assert_eq!(encode_frame(&snapshot, true), chars);
    }

    #[test]
    fn malformed_and_oversized_requests_fail_before_correction() {
        for bytes in [
            b"1\0x".as_slice(),
            b"-1\0x\0",
            b"9\0x\0",
            b"0\0x\0extra",
            b"0\0\xff\0",
            b"0\0\x1b\0",
        ] {
            assert!(decode_frame(bytes, false).is_err());
        }
        assert!(Snapshot::new("é".into(), 1).is_err());
        assert!(Snapshot::new("a".repeat(MAX_TEXT_BYTES + 1), 0).is_err());
        assert!(Snapshot::new("a".repeat(MAX_TEXT_BYTES), MAX_TEXT_BYTES).is_ok());
    }
}
