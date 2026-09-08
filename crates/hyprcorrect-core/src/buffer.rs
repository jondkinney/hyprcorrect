//! The keystroke buffer: a bounded, in-memory record of recently typed
//! text in the focused element. It lets hyprcorrect answer "what was the
//! last word?" without reading back from the focused application — which
//! is what makes correction work in terminals.
//!
//! See the "keystroke buffer" section of `DESIGN.md`.

/// Default cap on buffered characters — comfortably larger than any one
/// word or sentence. Older characters are dropped from the front.
const DEFAULT_CAPACITY: usize = 1024;

/// One unit of input fed to the [`Buffer`] by the platform capture layer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    /// A printable character was typed.
    Char(char),
    /// The Backspace key — delete the character before the caret.
    Backspace,
    /// Left arrow — move the caret left by one character within the
    /// buffer. Buffer contents are unchanged.
    MoveLeft,
    /// Right arrow — move the caret right by one character within the
    /// buffer.
    MoveRight,
    /// `Ctrl+Left` (word-jump) — move the caret to the start of the
    /// previous word (or the start of the current word if the caret
    /// sits inside one).
    WordLeft,
    /// `Ctrl+Right` — move the caret past the end of the next word
    /// (or the end of the current word if the caret sits inside one).
    WordRight,
    /// `Home` — move the caret to the start of the buffer. (The
    /// daemon's buffer holds at most one line — `Enter` still
    /// resets — so "line start" and "buffer start" coincide.)
    LineStart,
    /// `End` — move the caret to the end of the buffer.
    LineEnd,
    /// Anything we can't track precisely: Up/Down/Tab/Enter/Esc,
    /// Page Up/Down, focus change, mouse click, or any Ctrl/Alt/
    /// Super shortcut we haven't taught the buffer about. After one
    /// of these the buffer's contents and caret are no longer
    /// trustworthy, so the buffer clears itself. The [`ResetKind`]
    /// records which key caused it so the daemon can special-case
    /// the ones that confirm/navigate an emoji autocomplete in apps
    /// that render `:shortcode:`s as glyphs (see
    /// [`Buffer::accept_emoji_shortcode`]).
    Reset(ResetKind),
}

/// Which context-changing key produced a [`Key::Reset`]. Carried so the
/// daemon can tell an autocomplete *accept* (Enter/Tab) from a *navigate*
/// (Up/Down/PageUp/PageDown) or *cancel* (Esc) when deciding whether a
/// keypress in an emoji-rendering app should clear the buffer or commit
/// an emoji into it instead.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResetKind {
    Enter,
    Tab,
    Escape,
    Up,
    Down,
    PageUp,
    PageDown,
    Delete,
    Insert,
    /// Any other context-changing input that clears the buffer but is
    /// never part of an autocomplete interaction — a Ctrl/Alt/Super
    /// shortcut, a focus change, a mouse click. Always clears.
    Other,
}

/// The single-character stand-in the buffer stores where an app rendered
/// a typed `:shortcode:` as one emoji glyph (U+FFFC OBJECT REPLACEMENT
/// CHARACTER). It is one char — matching the one glyph on screen, so
/// backspace/delete counts stay aligned — is treated as a non-word hard
/// boundary by sentence/word detection (a correction never crosses it),
/// and is never re-emitted, so the user's real emoji is left untouched.
pub const EMOJI_MARKER: char = '\u{FFFC}';

/// The word at (or immediately to the left of) the caret, with the
/// metadata an emit-side replace needs to delete the right characters
/// before retyping. Returned by [`Buffer::word_at_caret`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WordAtCaret {
    /// The full word — both halves around the caret if the caret
    /// sits inside the word.
    pub word: String,
    /// Whitespace between the right edge of the word and the caret
    /// when the caret is in trailing whitespace, otherwise empty.
    pub trailing: String,
    /// How many characters of `word` sit BEFORE the caret. Emit
    /// uses this as the BackSpace count.
    pub chars_before_caret: usize,
    /// How many characters of `word` sit AFTER the caret. Emit
    /// uses this as the Delete-key count.
    pub chars_after_caret: usize,
}

/// A sentence in the buffer, located by [`Buffer::sentence_containing`].
/// Carries enough information for a caller holding an in-buffer byte
/// offset (e.g. a [`NearbyWord`]'s `byte_start`/`byte_end`) to map it
/// into sentence-relative bytes via subtraction.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sentence {
    /// The sentence's text, with surrounding whitespace trimmed.
    pub sentence: String,
    /// Byte offset of `sentence`'s first byte within the buffer's text.
    pub buffer_byte_start: usize,
    /// Byte offset one past `sentence`'s last byte within the buffer's
    /// text. Half-open range: `[buffer_byte_start, buffer_byte_end)`.
    pub buffer_byte_end: usize,
}

/// The sentence containing (or immediately to the left of) the caret,
/// with metadata for the emit-side replace. Returned by
/// [`Buffer::sentence_at_caret`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SentenceAtCaret {
    /// The full sentence — both halves around the caret if the
    /// caret sits inside the sentence.
    pub sentence: String,
    /// Whitespace between the right edge of the sentence and the
    /// caret when the caret is in trailing whitespace.
    pub trailing: String,
    /// How many characters of `sentence` sit BEFORE the caret.
    pub chars_before_caret: usize,
    /// How many characters of `sentence` sit AFTER the caret.
    pub chars_after_caret: usize,
}

/// A word the buffer holds *near* (but not necessarily at) the
/// caret, with the offset metadata needed to navigate there and
/// replace it. Returned by [`Buffer::words_near_caret`]; the
/// corrector uses these to recover when the buffer caret has
/// drifted a few chars from the visible cursor (held auto-repeat,
/// mouse click, etc.) and the picked word_at_caret turns out to
/// be fine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NearbyWord {
    /// The word itself.
    pub word: String,
    /// Byte position of the word's START in the buffer's text.
    pub byte_start: usize,
    /// Byte position one past the word's END in the buffer's text.
    pub byte_end: usize,
    /// Signed chars from the buffer caret to the END of this word
    /// (`byte_end`). Positive when the word ends to the RIGHT of
    /// the caret, negative to the LEFT, zero when the caret sits
    /// exactly at the word's end. Emit uses this to compute
    /// Right/Left arrows before deleting the word.
    pub caret_offset_chars: i32,
}

/// A bounded record of recently typed text in the focused element.
///
/// Carries a `caret` byte offset into `text`. Char/Backspace operate
/// at the caret; MoveLeft/MoveRight slide the caret without changing
/// the text. `last_word` / `last_sentence` extract from the text
/// *behind* the caret, so navigating left into already-typed text and
/// hitting the correction chord still operates on the right region.
#[derive(Debug, Clone)]
pub struct Buffer {
    text: String,
    /// Byte offset into `text`. Invariant: always at a UTF-8 char
    /// boundary, `0 <= caret <= text.len()`.
    caret: usize,
    capacity: usize,
    revision: u64,
}

impl Default for Buffer {
    fn default() -> Self {
        Self::with_capacity(DEFAULT_CAPACITY)
    }
}

impl Buffer {
    /// Seed a buffer from an authoritative, already bounded editor snapshot.
    /// Unlike replaying characters this is linear in the snapshot size.
    pub fn from_text(text: String, caret: usize) -> Option<Self> {
        if !text.is_char_boundary(caret) {
            return None;
        }
        let capacity = text.chars().count().max(DEFAULT_CAPACITY);
        Some(Self {
            text,
            caret,
            capacity,
            revision: 0,
        })
    }

    /// Create a buffer holding at most `capacity` characters (at least 1).
    pub fn with_capacity(capacity: usize) -> Self {
        Self {
            text: String::new(),
            caret: 0,
            capacity: capacity.max(1),
            revision: 0,
        }
    }

    /// Feed one unit of input to the buffer.
    pub fn push(&mut self, key: Key) {
        self.revision = self.revision.wrapping_add(1);
        match key {
            Key::Char(c) => {
                self.text.insert(self.caret, c);
                self.caret += c.len_utf8();
                self.trim_to_capacity();
            }
            Key::Backspace => {
                if self.caret == 0 {
                    return;
                }
                let prev = prev_char_boundary(&self.text, self.caret);
                self.text.drain(prev..self.caret);
                self.caret = prev;
            }
            Key::MoveLeft => {
                if self.caret == 0 {
                    return;
                }
                self.caret = prev_char_boundary(&self.text, self.caret);
            }
            Key::MoveRight => {
                if self.caret >= self.text.len() {
                    return;
                }
                self.caret = next_char_boundary(&self.text, self.caret);
            }
            Key::WordLeft => {
                self.caret = prev_word_boundary(&self.text, self.caret);
            }
            Key::WordRight => {
                self.caret = next_word_boundary(&self.text, self.caret);
            }
            Key::LineStart => {
                self.caret = 0;
            }
            Key::LineEnd => {
                self.caret = self.text.len();
            }
            Key::Reset(_) => {
                self.text.clear();
                self.caret = 0;
            }
        }
    }

    /// Whether the text immediately before the caret is an in-progress
    /// emoji shortcode — a `:` followed by one or more shortcode chars
    /// (alphanumerics, `_`, `+`, `-`) with no closing colon yet, e.g.
    /// `:poo`. That's the buffer signature of an open `:shortcode`
    /// autocomplete, so the daemon knows a reset key here is the user
    /// driving the picker rather than ending a sentence.
    pub fn has_emoji_shortcode_tail(&self) -> bool {
        self.shortcode_tail_start().is_some()
    }

    /// Replace an in-progress emoji shortcode tail (`:poo`) before the
    /// caret with the single [`EMOJI_MARKER`] char — what we do when the
    /// user confirms the autocomplete (the app swaps the shortcode for a
    /// glyph we never see). Returns `false` (leaving the buffer
    /// untouched) when there's no shortcode tail to commit.
    pub fn accept_emoji_shortcode(&mut self) -> bool {
        let Some(start) = self.shortcode_tail_start() else {
            return false;
        };
        self.revision = self.revision.wrapping_add(1);
        let mut marker = [0u8; 4];
        self.text
            .replace_range(start..self.caret, EMOJI_MARKER.encode_utf8(&mut marker));
        self.caret = start + EMOJI_MARKER.len_utf8();
        true
    }

    /// Byte offset of the `:` that opens an in-progress shortcode ending
    /// at the caret, or `None` when the text before the caret isn't a
    /// `:`-plus-shortcode-chars run.
    fn shortcode_tail_start(&self) -> Option<usize> {
        let before = &self.text[..self.caret];
        let run: usize = before
            .chars()
            .rev()
            .take_while(|&c| is_shortcode_char(c))
            .map(char::len_utf8)
            .sum();
        if run == 0 {
            return None;
        }
        let colon = self.caret - run;
        // A `:` must sit immediately before the run.
        if colon == 0 || !self.text[..colon].ends_with(':') {
            return None;
        }
        Some(colon - ':'.len_utf8())
    }

    /// Clear the buffer.
    pub fn clear(&mut self) {
        self.revision = self.revision.wrapping_add(1);
        self.text.clear();
        self.caret = 0;
    }

    /// `true` when the buffer holds no text.
    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    /// The full buffered text, oldest character first.
    pub fn text(&self) -> &str {
        &self.text
    }

    /// The buffered text up to the caret — the part the daemon
    /// treats as "what sits behind the cursor right now."
    pub fn text_before_caret(&self) -> &str {
        &self.text[..self.caret]
    }

    /// The last sentence in the buffer with the whitespace that
    /// follows it, or `None` when the buffer holds no sentence
    /// (empty / only whitespace).
    ///
    /// "Sentence" means the run of text bounded by sentence-enders
    /// (`.`/`!`/`?`). The buffer's final sentence-ender, if any, is
    /// included — so pressing the chord right after typing
    /// `"The quick brown fox."` operates on `"The quick brown fox."`
    /// rather than no-opping. If the buffer doesn't end with an
    /// ender the sentence is the in-progress text after the previous
    /// one.
    pub fn sentence_at_caret(&self) -> Option<SentenceAtCaret> {
        let caret = self.caret;
        let s = self.sentence_containing(caret)?;
        let caret_in_range = caret.clamp(s.buffer_byte_start, s.buffer_byte_end);
        let chars_before = self.text[s.buffer_byte_start..caret_in_range]
            .chars()
            .count();
        let chars_after = self.text[caret_in_range..s.buffer_byte_end].chars().count();
        // Trailing whitespace between the sentence's right edge and
        // the caret. Present only when the caret has walked past the
        // sentence into trailing space.
        let trailing = if caret > s.buffer_byte_end {
            self.text[s.buffer_byte_end..caret].to_string()
        } else {
            String::new()
        };
        Some(SentenceAtCaret {
            sentence: s.sentence,
            trailing,
            chars_before_caret: chars_before,
            chars_after_caret: chars_after,
        })
    }

    /// The sentence in the buffer that contains `byte_offset`, plus
    /// the sentence's byte range within `self.text` — caller can
    /// subtract `buffer_byte_start` from any in-buffer byte position
    /// to land in sentence-relative bytes.
    ///
    /// Same "split on `.!?`, trim whitespace, prefer the later range
    /// at a boundary" semantics as [`Self::sentence_at_caret`]; that
    /// method projects this result onto the caret.
    pub fn sentence_containing(&self, byte_offset: usize) -> Option<Sentence> {
        let text = &self.text;
        if text.is_empty() {
            return None;
        }
        // Build the buffer's sentence ranges as `[start, end)` byte
        // offsets, where `end` is the position AFTER the closing
        // ender (or text.len() for an in-progress trailing sentence).
        let mut ranges: Vec<(usize, usize)> = Vec::new();
        let mut start = 0;
        for (i, c) in text.char_indices() {
            if matches!(c, '.' | '!' | '?') {
                ranges.push((start, i + c.len_utf8()));
                start = i + c.len_utf8();
            }
        }
        if start < text.len() {
            ranges.push((start, text.len()));
        }
        if ranges.is_empty() {
            return None;
        }
        // Pick the latest range that contains `byte_offset`. When
        // it sits exactly on a boundary (`offset == end`) the later
        // range wins; if that later range is whitespace-only the
        // offset is really in the previous sentence's trailing
        // whitespace, so step back one.
        let mut idx = ranges
            .iter()
            .rposition(|&(s, e)| s <= byte_offset && byte_offset <= e)?;
        if text[ranges[idx].0..ranges[idx].1].trim().is_empty() && idx > 0 {
            idx -= 1;
        }
        let (range_start, range_end) = ranges[idx];
        let raw = &text[range_start..range_end];
        let leading_ws = raw.len() - raw.trim_start().len();
        let sentence_start = range_start + leading_ws;
        let sentence_end = range_start + raw.trim_end().len();
        if sentence_start >= sentence_end {
            return None;
        }
        Some(Sentence {
            sentence: text[sentence_start..sentence_end].to_string(),
            buffer_byte_start: sentence_start,
            buffer_byte_end: sentence_end,
        })
    }

    /// The word at (or immediately left of) the caret. Decides by
    /// looking at the char immediately BEFORE the caret:
    /// - If it's a word char, the caret is in / at the end of a
    ///   word; expand both directions.
    /// - If it's whitespace (or the caret is at position 0), pick
    ///   the previous word — matches the "fix the word your cursor
    ///   just passed" mental model.
    ///
    /// Returns `None` when there's no word to operate on.
    pub fn word_at_caret(&self) -> Option<WordAtCaret> {
        let caret = self.caret;
        let text = &self.text;

        let prev_is_word = text[..caret].chars().next_back().is_some_and(is_word_char);
        if prev_is_word {
            // Caret sits in or at the end of a word — expand both ways.
            let right_span: usize = text[caret..]
                .chars()
                .take_while(|&c| is_word_char(c))
                .map(char::len_utf8)
                .sum();
            let left_span: usize = text[..caret]
                .chars()
                .rev()
                .take_while(|&c| is_word_char(c))
                .map(char::len_utf8)
                .sum();
            let word_start = caret - left_span;
            let word_end = caret + right_span;
            if word_start == word_end {
                return None;
            }
            return Some(WordAtCaret {
                word: text[word_start..word_end].to_string(),
                trailing: String::new(),
                chars_before_caret: text[word_start..caret].chars().count(),
                chars_after_caret: text[caret..word_end].chars().count(),
            });
        }
        // Caret follows whitespace or punctuation, or sits at
        // position 0. Look LEFT for the previous word, skipping
        // anything that isn't a word char (commas, periods,
        // whitespace, …) so the captured "trailing" carries the
        // punctuation back through the replacement intact.
        let before = &text[..caret];
        let trimmed_right = before.trim_end_matches(|c: char| !is_word_char(c));
        if trimmed_right.is_empty() {
            return None;
        }
        let word_chars: usize = trimmed_right
            .chars()
            .rev()
            .take_while(|&c| is_word_char(c))
            .map(char::len_utf8)
            .sum();
        if word_chars == 0 {
            return None;
        }
        let word_end = trimmed_right.len();
        let word_start = word_end - word_chars;
        Some(WordAtCaret {
            word: text[word_start..word_end].to_string(),
            trailing: text[word_end..caret].to_string(),
            chars_before_caret: text[word_start..word_end].chars().count(),
            chars_after_caret: 0,
        })
    }

    /// Mirror an external edit that happens AROUND the caret: delete
    /// `backspaces` characters going LEFT and `deletes` characters
    /// going RIGHT, then insert at the caret. Called after the
    /// emulation layer fires `BackSpace × N` + `Delete × M` + the
    /// replacement text.
    pub fn apply_around_caret(&mut self, backspaces: usize, deletes: usize, insert: &str) {
        self.revision = self.revision.wrapping_add(1);
        for _ in 0..backspaces {
            if self.caret == 0 {
                break;
            }
            let prev = prev_char_boundary(&self.text, self.caret);
            self.text.drain(prev..self.caret);
            self.caret = prev;
        }
        for _ in 0..deletes {
            if self.caret >= self.text.len() {
                break;
            }
            let next = next_char_boundary(&self.text, self.caret);
            self.text.drain(self.caret..next);
        }
        self.text.insert_str(self.caret, insert);
        self.caret += insert.len();
        self.trim_to_capacity();
    }

    /// Mirror an end-of-caret edit (no right-side deletes). Shim
    /// over [`apply_around_caret`] so end-of-text call-sites stay
    /// readable.
    pub fn apply(&mut self, backspaces: usize, insert: &str) {
        self.apply_around_caret(backspaces, 0, insert);
    }

    /// Current caret position as a byte offset into [`Self::text`].
    /// Used by the nearby-word fallback to compute the signed
    /// distance from the caret to a candidate replacement target.
    pub fn caret(&self) -> usize {
        self.caret
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Mirror an edit that happens at an arbitrary byte range —
    /// `byte_start..byte_end` is replaced with `insert`, and the
    /// caret lands at `byte_start + insert.len()`. Callers must acquire
    /// and verify this range from the editor before using it to emit.
    pub fn apply_at_word(&mut self, byte_start: usize, byte_end: usize, insert: &str) {
        self.revision = self.revision.wrapping_add(1);
        debug_assert!(byte_start <= byte_end && byte_end <= self.text.len());
        self.text.replace_range(byte_start..byte_end, insert);
        self.caret = byte_start + insert.len();
        self.trim_to_capacity();
    }

    /// Enumerate every word in the buffer, ordered by char distance
    /// from the caret (nearest first). The corrector uses this as
    /// a fallback when `word_at_caret`'s primary pick comes back
    /// "fine" — buffer caret can drift a few chars from the
    /// visible cursor on long auto-repeats or mouse clicks, so
    /// scanning a small window around the caret recovers the
    /// real typo the user meant to fix.
    pub fn words_near_caret(&self) -> Vec<NearbyWord> {
        let text = &self.text;
        let caret = self.caret;
        let mut out: Vec<NearbyWord> = Vec::new();
        let mut current_start: Option<usize> = None;
        for (i, c) in text.char_indices() {
            if is_word_char(c) {
                if current_start.is_none() {
                    current_start = Some(i);
                }
            } else if let Some(start) = current_start.take() {
                out.push(make_nearby_word(text, caret, start, i));
            }
        }
        if let Some(start) = current_start {
            out.push(make_nearby_word(text, caret, start, text.len()));
        }
        out.sort_by_key(|nw| nw.caret_offset_chars.abs());
        out
    }

    /// Drop characters from the front until the buffer fits `capacity`.
    /// Shifts the caret back by the same number of bytes so the
    /// before/after caret split stays consistent.
    fn trim_to_capacity(&mut self) {
        while self.text.chars().count() > self.capacity {
            let first = self.text.chars().next().map_or(0, char::len_utf8);
            self.text.drain(..first);
            self.caret = self.caret.saturating_sub(first);
        }
    }
}

/// Return the byte offset of the char that ENDS at `pos` in `s`.
/// `pos` must be > 0 and a char boundary.
fn prev_char_boundary(s: &str, pos: usize) -> usize {
    s[..pos].char_indices().next_back().map_or(0, |(i, _)| i)
}

/// Return the byte offset that ENDS the char STARTING at `pos` in `s`.
/// `pos` must be < `s.len()` and a char boundary.
fn next_char_boundary(s: &str, pos: usize) -> usize {
    s[pos..].chars().next().map_or(pos, |c| pos + c.len_utf8())
}

/// Build a `NearbyWord` for the word at `[start, end)` in `text`,
/// computing the signed char distance from `caret` to `end`.
fn make_nearby_word(text: &str, caret: usize, start: usize, end: usize) -> NearbyWord {
    let caret_offset_chars = if end >= caret {
        text[caret..end].chars().count() as i32
    } else {
        -(text[end..caret].chars().count() as i32)
    };
    NearbyWord {
        word: text[start..end].to_string(),
        byte_start: start,
        byte_end: end,
        caret_offset_chars,
    }
}

/// The "word char" rule for `word_at_caret`. Alphanumerics plus
/// apostrophe — so contractions like `don't` stay one word, but
/// commas, periods, quotes, and brackets are word boundaries. This
/// rule is intentionally stricter than the navigation rule below:
/// when we pick a word to send to the spell-checker/LLM we want it
/// clean of punctuation, even if the user's editor would consider
/// the punctuation part of the same nav-word.
pub(crate) fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '\''
}

/// Characters allowed in an emoji `:shortcode:` body (between the
/// colons) — alphanumerics plus `_`, `+`, `-` so Slack/Discord custom
/// names like `:thumbs_up:`, `:c++:`, `:my-custom-thing:` are matched.
fn is_shortcode_char(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '_' | '+' | '-')
}

/// The "word char" rule for `Ctrl+Left` / `Ctrl+Right` caret
/// tracking. Looser than [`is_word_char`]: also includes `.`,
/// `-`, `_` so runs like `deal...do`, `well-known`, and
/// `snake_case_var` count as a single nav-word — that matches
/// what most shells and terminals do for `Ctrl+arrow` (zsh's
/// default `WORDCHARS` includes all three, and bash's
/// readline-bound `forward-word` does similar). Keeping nav and
/// lookup separate lets the buffer's caret stay in step with the
/// editor without dragging punctuation into the word we hand to
/// the corrector.
fn is_nav_word_char(c: char) -> bool {
    is_word_char(c) || matches!(c, '.' | '-' | '_')
}

/// Where the caret lands on `Ctrl+Left`. Walk past any non-word
/// chars immediately to the caret's left, then to the start of
/// the next word over.
fn prev_word_boundary(s: &str, from: usize) -> usize {
    let left = &s[..from];
    let trim: usize = left
        .chars()
        .rev()
        .take_while(|&c| !is_nav_word_char(c))
        .map(char::len_utf8)
        .sum();
    let trimmed_end = left.len() - trim;
    let word_chars: usize = left[..trimmed_end]
        .chars()
        .rev()
        .take_while(|&c| is_nav_word_char(c))
        .map(char::len_utf8)
        .sum();
    trimmed_end - word_chars
}

/// Where the caret lands on `Ctrl+Right`. Walk past any non-word
/// chars to the caret's right, then past the end of that word.
fn next_word_boundary(s: &str, from: usize) -> usize {
    let right = &s[from..];
    let skip: usize = right
        .chars()
        .take_while(|&c| !is_nav_word_char(c))
        .map(char::len_utf8)
        .sum();
    let word_chars: usize = right[skip..]
        .chars()
        .take_while(|&c| is_nav_word_char(c))
        .map(char::len_utf8)
        .sum();
    from + skip + word_chars
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Feed each character of `s` to the buffer as a `Char` key.
    fn type_str(buf: &mut Buffer, s: &str) {
        for c in s.chars() {
            buf.push(Key::Char(c));
        }
    }

    #[test]
    fn empty_buffer_has_no_word() {
        let buf = Buffer::default();
        assert!(buf.is_empty());
        assert_eq!(buf.word_at_caret(), None);
    }

    #[test]
    fn word_at_caret_at_end_of_word() {
        let mut buf = Buffer::default();
        type_str(&mut buf, "vernuer");
        let at = buf.word_at_caret().unwrap();
        assert_eq!(at.word, "vernuer");
        assert_eq!(at.trailing, "");
        assert_eq!(at.chars_before_caret, 7);
        assert_eq!(at.chars_after_caret, 0);
    }

    #[test]
    fn word_at_caret_in_trailing_whitespace_picks_the_left_word() {
        let mut buf = Buffer::default();
        type_str(&mut buf, "vernuer ");
        let at = buf.word_at_caret().unwrap();
        assert_eq!(at.word, "vernuer");
        assert_eq!(at.trailing, " ");
        assert_eq!(at.chars_before_caret, 7);
        assert_eq!(at.chars_after_caret, 0);
    }

    #[test]
    fn word_at_caret_inside_word_expands_both_directions() {
        let mut buf = Buffer::default();
        type_str(&mut buf, "vernuer");
        // Land the caret between "ver" and "nuer".
        for _ in 0..4 {
            buf.push(Key::MoveLeft);
        }
        let at = buf.word_at_caret().unwrap();
        assert_eq!(at.word, "vernuer");
        assert_eq!(at.chars_before_caret, 3);
        assert_eq!(at.chars_after_caret, 4);
    }

    #[test]
    fn word_at_caret_picks_the_final_word() {
        let mut buf = Buffer::default();
        type_str(&mut buf, "the quick vernuer ");
        let at = buf.word_at_caret().unwrap();
        assert_eq!(at.word, "vernuer");
    }

    #[test]
    fn all_whitespace_has_no_word_at_caret() {
        let mut buf = Buffer::default();
        type_str(&mut buf, "   ");
        assert_eq!(buf.word_at_caret(), None);
    }

    #[test]
    fn word_at_caret_handles_multibyte_chars() {
        let mut buf = Buffer::default();
        type_str(&mut buf, "café ");
        let at = buf.word_at_caret().unwrap();
        assert_eq!(at.word, "café");
        assert_eq!(at.chars_before_caret, 4);
    }

    #[test]
    fn backspace_removes_the_last_character() {
        let mut buf = Buffer::default();
        type_str(&mut buf, "vernuer");
        buf.push(Key::Backspace);
        assert_eq!(buf.text(), "vernue");
    }

    #[test]
    fn backspace_on_empty_buffer_is_a_no_op() {
        let mut buf = Buffer::default();
        buf.push(Key::Backspace);
        assert!(buf.is_empty());
    }

    #[test]
    fn reset_clears_the_buffer() {
        let mut buf = Buffer::default();
        type_str(&mut buf, "vernuer ");
        buf.push(Key::Reset(ResetKind::Enter));
        assert!(buf.is_empty());
        assert_eq!(buf.word_at_caret(), None);
    }

    #[test]
    fn accept_emoji_shortcode_swaps_the_tail_for_one_marker() {
        let mut buf = Buffer::default();
        type_str(&mut buf, "had a :poo");
        assert!(buf.has_emoji_shortcode_tail());
        assert!(buf.accept_emoji_shortcode());
        // ":poo" (4 chars) collapses to one marker char.
        assert_eq!(buf.text(), "had a \u{FFFC}");
        assert_eq!(buf.caret(), buf.text().len());
        // Continue typing after the committed emoji.
        type_str(&mut buf, " stuffz");
        assert_eq!(buf.text(), "had a \u{FFFC} stuffz");
    }

    #[test]
    fn accept_emoji_shortcode_noops_without_a_tail() {
        let mut buf = Buffer::default();
        type_str(&mut buf, "plain words");
        assert!(!buf.has_emoji_shortcode_tail());
        assert!(!buf.accept_emoji_shortcode());
        assert_eq!(buf.text(), "plain words");
        // A bare colon, or a colon already closed, isn't an in-progress tail.
        let mut buf2 = Buffer::default();
        type_str(&mut buf2, "ratio: ");
        assert!(!buf2.has_emoji_shortcode_tail());
    }

    #[test]
    fn a_committed_emoji_stays_in_the_sentence() {
        // The marker is carried *inside* the sentence (one char, like the
        // one on-screen glyph) so the whole line — both halves around the
        // emoji — is reviewed together; the apply later steps over it.
        let mut buf = Buffer::default();
        type_str(&mut buf, "the mixxup we had :poo");
        buf.accept_emoji_shortcode();
        type_str(&mut buf, " and stuffz");
        let at = buf.sentence_at_caret().expect("a sentence at the caret");
        assert_eq!(at.sentence, "the mixxup we had \u{FFFC} and stuffz");
        // The marker is one char and a non-word boundary, so the words on
        // either side stay distinct.
        assert!(at.sentence.contains(EMOJI_MARKER));
    }

    #[test]
    fn buffer_is_bounded_by_capacity() {
        let mut buf = Buffer::with_capacity(5);
        type_str(&mut buf, "abcdefgh");
        assert_eq!(buf.text(), "defgh");
    }

    #[test]
    fn sentence_at_caret_after_an_ender() {
        let mut buf = Buffer::default();
        type_str(&mut buf, "Hello there. how are you ");
        let at = buf.sentence_at_caret().unwrap();
        assert_eq!(at.sentence, "how are you");
        assert_eq!(at.trailing, " ");
        assert_eq!(at.chars_after_caret, 0);
    }

    #[test]
    fn sentence_at_caret_when_no_ender_yet() {
        let mut buf = Buffer::default();
        type_str(&mut buf, "the quick brown fox");
        let at = buf.sentence_at_caret().unwrap();
        assert_eq!(at.sentence, "the quick brown fox");
        assert_eq!(at.trailing, "");
    }

    #[test]
    fn sentence_at_caret_with_multiple_enders_picks_current() {
        let mut buf = Buffer::default();
        type_str(&mut buf, "Hi! Hello there. How are yu");
        let at = buf.sentence_at_caret().unwrap();
        assert_eq!(at.sentence, "How are yu");
    }

    #[test]
    fn sentence_at_caret_includes_the_trailing_ender() {
        let mut buf = Buffer::default();
        type_str(&mut buf, "Hello there.");
        let at = buf.sentence_at_caret().unwrap();
        assert_eq!(at.sentence, "Hello there.");
    }

    #[test]
    fn sentence_at_caret_picks_the_final_of_multiple_complete_sentences() {
        let mut buf = Buffer::default();
        type_str(&mut buf, "First sentence. Second sentence!");
        let at = buf.sentence_at_caret().unwrap();
        assert_eq!(at.sentence, "Second sentence!");
    }

    #[test]
    fn sentence_at_caret_after_complete_one_then_trailing_ws() {
        let mut buf = Buffer::default();
        type_str(&mut buf, "Hello there.   ");
        let at = buf.sentence_at_caret().unwrap();
        assert_eq!(at.sentence, "Hello there.");
        assert_eq!(at.trailing, "   ");
    }

    #[test]
    fn sentence_at_caret_returns_none_for_whitespace_only() {
        let mut buf = Buffer::default();
        type_str(&mut buf, "   ");
        assert!(buf.sentence_at_caret().is_none());
    }

    #[test]
    fn sentence_at_caret_in_middle_spans_both_sides() {
        let mut buf = Buffer::default();
        type_str(&mut buf, "the quick brown fox jumps");
        // Land caret after "brown".
        for _ in 0..10 {
            buf.push(Key::MoveLeft);
        }
        let at = buf.sentence_at_caret().unwrap();
        assert_eq!(at.sentence, "the quick brown fox jumps");
        assert_eq!(at.chars_before_caret, 15);
        assert_eq!(at.chars_after_caret, 10);
    }

    #[test]
    fn sentence_containing_returns_the_active_sentence_with_buffer_offsets() {
        let mut buf = Buffer::default();
        type_str(&mut buf, "Hello world. The quick brown fox.");
        // Find "fox" via the buffer's own text rather than a
        // hand-counted offset — the contract under test is the
        // "subtract buffer_byte_start to land in sentence-relative
        // bytes" mapping, not arithmetic.
        let fox_buf_start = buf.text().find("fox").unwrap();
        let fox_buf_end = fox_buf_start + "fox".len();
        let s = buf.sentence_containing(fox_buf_start).unwrap();
        assert_eq!(s.sentence, "The quick brown fox.");
        assert_eq!(s.buffer_byte_start, 13);
        assert_eq!(s.buffer_byte_end, 33);
        let start_in_sentence = fox_buf_start - s.buffer_byte_start;
        let end_in_sentence = fox_buf_end - s.buffer_byte_start;
        assert_eq!(&s.sentence[start_in_sentence..end_in_sentence], "fox");
    }

    #[test]
    fn sentence_containing_picks_first_sentence_for_offset_in_it() {
        let mut buf = Buffer::default();
        type_str(&mut buf, "Hello world. The quick brown fox.");
        let s = buf.sentence_containing(3).unwrap();
        assert_eq!(s.sentence, "Hello world.");
        assert_eq!(s.buffer_byte_start, 0);
        assert_eq!(s.buffer_byte_end, 12);
    }

    #[test]
    fn sentence_containing_returns_none_for_whitespace_only_buffer() {
        let mut buf = Buffer::default();
        type_str(&mut buf, "   ");
        assert!(buf.sentence_containing(1).is_none());
    }

    #[test]
    fn sentence_containing_steps_back_from_inter_sentence_whitespace() {
        let mut buf = Buffer::default();
        type_str(&mut buf, "Hello world. ");
        // Position the offset just after the trailing space — the
        // boundary-stepping logic should keep us in the only real
        // sentence rather than returning whitespace.
        let s = buf.sentence_containing(13).unwrap();
        assert_eq!(s.sentence, "Hello world.");
    }

    #[test]
    fn apply_mirrors_a_correction_at_end() {
        let mut buf = Buffer::default();
        type_str(&mut buf, "vernuer ");
        buf.apply(8, "veneer ");
        assert_eq!(buf.text(), "veneer ");
        assert_eq!(buf.word_at_caret().unwrap().word, "veneer");
    }

    #[test]
    fn apply_around_caret_mirrors_a_mid_word_fix() {
        let mut buf = Buffer::default();
        type_str(&mut buf, "vernuer trailing");
        // Park caret right after "vernuer".
        for _ in 0..9 {
            buf.push(Key::MoveLeft);
        }
        // Mid-word edit emitting BackSpace × 3 + Delete × 4 + "veneer":
        // pretend caret was between "ver" and "nuer" instead of after
        // "vernuer". Functionally checks the both-sides drain.
        for _ in 0..4 {
            buf.push(Key::MoveLeft);
        }
        buf.apply_around_caret(3, 4, "veneer");
        assert_eq!(buf.text(), "veneer trailing");
    }

    #[test]
    fn move_left_walks_caret_back_without_clearing_text() {
        let mut buf = Buffer::default();
        type_str(&mut buf, "hello world");
        for _ in 0..6 {
            buf.push(Key::MoveLeft);
        }
        assert_eq!(buf.text(), "hello world");
        assert_eq!(buf.text_before_caret(), "hello");
    }

    #[test]
    fn typing_after_move_left_inserts_at_caret() {
        let mut buf = Buffer::default();
        type_str(&mut buf, "helloworld");
        for _ in 0..5 {
            buf.push(Key::MoveLeft);
        }
        type_str(&mut buf, " ");
        assert_eq!(buf.text(), "hello world");
    }

    #[test]
    fn backspace_after_move_left_removes_the_char_before_caret() {
        let mut buf = Buffer::default();
        type_str(&mut buf, "hello world");
        for _ in 0..6 {
            buf.push(Key::MoveLeft);
        }
        buf.push(Key::Backspace);
        assert_eq!(buf.text(), "hell world");
    }

    #[test]
    fn move_right_at_end_is_a_no_op() {
        let mut buf = Buffer::default();
        type_str(&mut buf, "abc");
        buf.push(Key::MoveRight);
        assert_eq!(buf.text_before_caret(), "abc");
    }

    #[test]
    fn move_left_at_start_is_a_no_op() {
        let mut buf = Buffer::default();
        type_str(&mut buf, "abc");
        for _ in 0..10 {
            buf.push(Key::MoveLeft);
        }
        assert_eq!(buf.text_before_caret(), "");
        assert_eq!(buf.text(), "abc");
    }

    #[test]
    fn line_start_and_line_end_jump_to_the_edges() {
        let mut buf = Buffer::default();
        type_str(&mut buf, "hello world");
        buf.push(Key::LineStart);
        assert_eq!(buf.text_before_caret(), "");
        buf.push(Key::LineEnd);
        assert_eq!(buf.text_before_caret(), "hello world");
    }

    #[test]
    fn word_left_jumps_to_previous_word_start() {
        let mut buf = Buffer::default();
        type_str(&mut buf, "the quick brown fox");
        buf.push(Key::WordLeft);
        assert_eq!(buf.text_before_caret(), "the quick brown ");
        buf.push(Key::WordLeft);
        assert_eq!(buf.text_before_caret(), "the quick ");
        buf.push(Key::WordLeft);
        assert_eq!(buf.text_before_caret(), "the ");
        buf.push(Key::WordLeft);
        assert_eq!(buf.text_before_caret(), "");
    }

    #[test]
    fn word_right_jumps_to_next_word_end() {
        let mut buf = Buffer::default();
        type_str(&mut buf, "the quick brown fox");
        buf.push(Key::LineStart);
        buf.push(Key::WordRight);
        assert_eq!(buf.text_before_caret(), "the");
        buf.push(Key::WordRight);
        assert_eq!(buf.text_before_caret(), "the quick");
    }

    #[test]
    fn word_left_from_mid_word_lands_at_word_start() {
        let mut buf = Buffer::default();
        type_str(&mut buf, "hello world");
        for _ in 0..3 {
            buf.push(Key::MoveLeft);
        }
        // caret is between "wo" and "rld"
        assert_eq!(buf.text_before_caret(), "hello wo");
        buf.push(Key::WordLeft);
        assert_eq!(buf.text_before_caret(), "hello ");
    }

    #[test]
    fn ctrl_left_skips_commas_like_a_typical_editor() {
        let mut buf = Buffer::default();
        type_str(&mut buf, "hello, world");
        buf.push(Key::WordLeft);
        assert_eq!(buf.text_before_caret(), "hello, ");
        buf.push(Key::WordLeft);
        // Should land at start of "hello", not start of "hello,"
        // — punctuation isn't part of the word.
        assert_eq!(buf.text_before_caret(), "");
    }

    #[test]
    fn word_at_caret_excludes_trailing_punctuation() {
        let mut buf = Buffer::default();
        type_str(&mut buf, "recieve,");
        let at = buf.word_at_caret().expect("word at caret");
        assert_eq!(at.word, "recieve");
        assert_eq!(at.trailing, ",");
    }

    #[test]
    fn word_at_caret_keeps_apostrophes_for_contractions() {
        let mut buf = Buffer::default();
        type_str(&mut buf, "don't");
        let at = buf.word_at_caret().expect("word at caret");
        assert_eq!(at.word, "don't");
    }

    #[test]
    fn ctrl_right_skips_dot_runs_as_one_nav_word() {
        // "deal...do you" — zsh and most shells treat "deal...do"
        // as one Ctrl+Right hop because `.` is in WORDCHARS.
        // Our nav-word definition has to match or the buffer's
        // caret drifts on every dot-joined run.
        let mut buf = Buffer::default();
        type_str(&mut buf, "deal...do you");
        buf.push(Key::LineStart);
        buf.push(Key::WordRight);
        assert_eq!(buf.text_before_caret(), "deal...do");
        buf.push(Key::WordRight);
        assert_eq!(buf.text_before_caret(), "deal...do you");
    }

    #[test]
    fn word_at_caret_does_not_pull_dot_neighbors_in() {
        // Even though Ctrl+arrow nav treats `deal...do` as one
        // nav-word, `word_at_caret` must still return just `do`
        // so the corrector doesn't try to fix `deal...do`.
        let mut buf = Buffer::default();
        type_str(&mut buf, "deal...do");
        let at = buf.word_at_caret().expect("word at caret");
        assert_eq!(at.word, "do");
    }

    #[test]
    fn words_near_caret_orders_by_char_distance() {
        let mut buf = Buffer::default();
        type_str(&mut buf, "the quick brown fox");
        // caret is at end. Nearest word is "fox" (distance 0).
        let nearby = buf.words_near_caret();
        let just_words: Vec<&str> = nearby.iter().map(|nw| nw.word.as_str()).collect();
        assert_eq!(just_words, vec!["fox", "brown", "quick", "the"]);
        assert_eq!(nearby[0].caret_offset_chars, 0);
        // "brown" ends 4 chars left of "fox"'s end (one space + "fox").
        assert_eq!(nearby[1].caret_offset_chars, -4);
    }

    #[test]
    fn words_near_caret_walks_outward_from_mid_buffer_caret() {
        let mut buf = Buffer::default();
        type_str(&mut buf, "the quick brown fox");
        // Move caret back to between "quick" and "brown".
        for _ in 0..("brown fox".len()) {
            buf.push(Key::MoveLeft);
        }
        assert_eq!(buf.text_before_caret(), "the quick ");
        let nearby = buf.words_near_caret();
        // "quick" ends 1 char left, "brown" ends 5 chars right.
        assert_eq!(nearby[0].word, "quick");
        assert_eq!(nearby[0].caret_offset_chars, -1);
        assert_eq!(nearby[1].word, "brown");
        assert_eq!(nearby[1].caret_offset_chars, 5);
    }

    #[test]
    fn apply_at_word_replaces_and_sets_caret() {
        let mut buf = Buffer::default();
        type_str(&mut buf, "the quick brown fox");
        // Replace "brown" (bytes 10..15) with "red". Caret should
        // land at 10 + 3 = 13.
        buf.apply_at_word(10, 15, "red");
        assert_eq!(buf.text(), "the quick red fox");
        assert_eq!(buf.caret(), 13);
    }
}
