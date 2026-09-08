//! Shared, measured text positions for the two review cards.
//!
//! Word pairing comes from the diff. Placement comes from egui's actual font
//! layout, including fallback glyphs, punctuation, whitespace and display scale.
//! Alignment never adds characters to the editable text.

use std::ops::Range;
use std::sync::Arc;

use egui::text::{CCursor, LayoutJob};
use egui::{Color32, FontId, Galley, Pos2, Rect, Ui, Vec2};

use crate::worddiff;

pub(super) struct Text {
    pub leading: String,
    pub words: Vec<(String, String)>,
}

impl Text {
    pub fn parse(text: &str) -> Self {
        let mut result = Self {
            leading: String::new(),
            words: Vec::new(),
        };
        for (is_word, token) in worddiff::split_tokens(text) {
            if is_word {
                result.words.push((token, String::new()));
            } else if let Some((_, separator)) = result.words.last_mut() {
                *separator = token;
            } else {
                result.leading = token;
            }
        }
        result
    }
}

pub(super) struct Run {
    pub at: Pos2,
    pub galley: Arc<Galley>,
    pub chars: Range<usize>,
    pub word_chars: usize,
    word_bytes: usize,
}

impl Run {
    fn new(ui: &Ui, font: &FontId, word: &str, separator: &str, start: usize, width: f32) -> Self {
        let word_chars = word.chars().count();
        let text = format!("{word}{separator}");
        let mut job = LayoutJob::default();
        job.wrap.max_width = width;
        job.append(
            &text,
            0.0,
            egui::TextFormat {
                font_id: font.clone(),
                color: Color32::PLACEHOLDER,
                line_height: Some(ui.fonts(|fonts| fonts.row_height(font)) * 1.5),
                ..Default::default()
            },
        );
        Self {
            at: Pos2::ZERO,
            chars: start..start + text.chars().count(),
            word_chars,
            word_bytes: word.len(),
            galley: ui.fonts(|fonts| fonts.layout_job(job)),
        }
    }

    pub fn word(&self) -> &str {
        &self.galley.job.text[..self.word_bytes]
    }

    fn end(&self) -> Pos2 {
        self.galley
            .pos_from_cursor(CCursor::new(self.chars.len()))
            .min
    }

    pub fn paint(&self, ui: &Ui, origin: Pos2, color: Color32) {
        ui.painter()
            .galley(origin + self.at.to_vec2(), self.galley.clone(), color);
    }

    /// Leave the word to its TextEdit, painting just its attached separator.
    pub fn paint_separator(&self, ui: &Ui, origin: Pos2, color: Color32) {
        let mut job = (*self.galley.job).clone();
        let format = job.sections[0].format.clone();
        job.sections = vec![
            egui::text::LayoutSection {
                leading_space: 0.0,
                byte_range: 0..self.word_bytes,
                format: egui::TextFormat {
                    color: Color32::TRANSPARENT,
                    ..format.clone()
                },
            },
            egui::text::LayoutSection {
                leading_space: 0.0,
                byte_range: self.word_bytes..job.text.len(),
                format,
            },
        ];
        let galley = ui.fonts(|fonts| fonts.layout_job(job));
        ui.painter()
            .galley(origin + self.at.to_vec2(), galley, color);
    }
}

pub(super) struct Side {
    pub leading: Run,
    pub words: Vec<Run>,
}

impl Side {
    fn new(ui: &Ui, font: &FontId, text: Text, width: f32) -> Self {
        let leading = Run::new(ui, font, "", &text.leading, 0, width);
        let mut start = leading.chars.end;
        let words = text
            .words
            .into_iter()
            .map(|(word, separator)| {
                let run = Run::new(ui, font, &word, &separator, start, width);
                start = run.chars.end;
                run
            })
            .collect();
        Self { leading, words }
    }

    pub fn paint(&self, ui: &Ui, origin: Pos2, color: Color32) {
        for run in std::iter::once(&self.leading).chain(&self.words) {
            run.paint(ui, origin, color);
        }
    }

    pub fn caret(&self, raw_char: usize) -> Rect {
        // At a word boundary use the following word's position; at a space
        // use the real space immediately after the word, before any padding.
        let run = self
            .words
            .iter()
            .rev()
            .find(|run| run.chars.start <= raw_char)
            .unwrap_or(&self.leading);
        run.galley
            .pos_from_cursor(CCursor::new(raw_char.saturating_sub(run.chars.start)))
            .translate(run.at.to_vec2())
    }

    pub fn range_rects(&self, chars: Range<usize>) -> Vec<Rect> {
        let mut rects = Vec::new();
        for run in std::iter::once(&self.leading).chain(&self.words) {
            let mut start = run.chars.start;
            for row in &run.galley.rows {
                let mut rect = Rect::NOTHING;
                for (i, glyph) in row.glyphs.iter().enumerate() {
                    if chars.contains(&(start + i)) {
                        let at = run.at + row.pos.to_vec2() + egui::vec2(glyph.pos.x, 0.0);
                        rect |= Rect::from_min_size(
                            at,
                            egui::vec2(glyph.advance_width, glyph.font_height),
                        );
                    }
                }
                if rect.is_positive() {
                    rects.push(rect);
                }
                start += row.glyphs.len() + usize::from(row.ends_with_newline);
            }
        }
        rects
    }
}

pub(super) struct Layout {
    pub original: Side,
    pub corrected: Side,
    pub original_changes: Vec<Range<usize>>,
    pub size: Vec2,
}

impl Layout {
    pub fn new(
        ui: &Ui,
        font: &FontId,
        original: Text,
        corrected: Text,
        pairing: Option<&worddiff::AlignLayout>,
        width: f32,
    ) -> Self {
        let width = width.max(1.0);
        let mut original = Side::new(ui, font, original, width);
        let mut corrected = Side::new(ui, font, corrected, width);
        let mut original_changes = Vec::new();
        let pitch = ui.fonts(|fonts| fonts.row_height(font)) * 1.5;
        let mut size = egui::vec2(width, pitch);
        let mut cursor = Pos2::ZERO;
        let mut bottom = pitch;
        let mut place = |left: Option<&mut Run>, right: Option<&mut Run>| {
            let mut runs: Vec<&mut Run> = left.into_iter().chain(right).collect();
            let extent = runs.iter().map(|r| r.galley.size().x).fold(0.0, f32::max);
            if cursor.x > 0.0 && cursor.x + extent > width + 0.01 {
                cursor = egui::pos2(0.0, bottom);
            }
            let end_y = runs.iter().map(|r| r.end().y).fold(0.0, f32::max);
            let end_x = runs
                .iter()
                .filter(|r| (r.end().y - end_y).abs() < 0.01)
                .map(|r| r.end().x)
                .fold(0.0, f32::max);
            for run in &mut runs {
                run.at = cursor;
                size.y = size.y.max(cursor.y + run.galley.size().y);
            }
            bottom = bottom.max(size.y);
            cursor = if end_y > 0.0 {
                egui::pos2(end_x, cursor.y + end_y)
            } else {
                cursor + egui::vec2(end_x, 0.0)
            };
        };
        place(Some(&mut original.leading), Some(&mut corrected.leading));
        if let Some(pairing) = pairing {
            let mut left = vec![None; pairing.col_widths.len()];
            let mut right = left.clone();
            for (i, &col) in pairing.orig_cols.iter().enumerate() {
                left[col] = Some(i);
            }
            for (i, &col) in pairing.corr_cols.iter().enumerate() {
                right[col] = Some(i);
            }
            for (left, right) in left.into_iter().zip(right) {
                if let Some(run) = left.and_then(|i| original.words.get(i))
                    && right.and_then(|i| corrected.words.get(i)).map(Run::word) != Some(run.word())
                {
                    original_changes.push(run.chars.start..run.chars.start + run.word_chars);
                }
                place(
                    left.and_then(|i| original.words.get_mut(i)),
                    right.and_then(|i| corrected.words.get_mut(i)),
                );
            }
        }
        Self {
            original,
            corrected,
            original_changes,
            size,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn inspect(
        original: &str,
        corrected: &str,
        width: f32,
        scale: f32,
        font: FontId,
        mut check: impl FnMut(&Layout),
    ) {
        let ctx = egui::Context::default();
        ctx.set_pixels_per_point(scale);
        let _ = ctx.run(egui::RawInput::default(), |ctx| {
            egui::CentralPanel::default().show(ctx, |ui| {
                let pairing = worddiff::align(original, corrected);
                let layout = Layout::new(
                    ui,
                    &font,
                    Text::parse(original),
                    Text::parse(corrected),
                    pairing.as_ref(),
                    width,
                );
                for (source, side) in [(original, &layout.original), (corrected, &layout.corrected)]
                {
                    let rendered: String = std::iter::once(&side.leading)
                        .chain(&side.words)
                        .map(|run| run.galley.job.text.as_str())
                        .collect();
                    assert_eq!(rendered, source, "alignment must not invent or drop text");
                    for index in 0..=source.chars().count() {
                        let caret = side.caret(index);
                        assert!(caret.min.is_finite() && caret.min.x >= 0.0 && caret.min.y >= 0.0);
                    }
                }
                if let Some(pairing) = &pairing {
                    for (i, col) in pairing.orig_cols.iter().enumerate() {
                        if let Some(j) = pairing.corr_cols.iter().position(|c| c == col) {
                            // Compare the actual rendered text's caret positions,
                            // including font layout offsets, on both sides.
                            let left = layout
                                .original
                                .caret(layout.original.words[i].chars.start)
                                .min;
                            let right = layout
                                .corrected
                                .caret(layout.corrected.words[j].chars.start)
                                .min;
                            assert!(
                                (left - right).length() < 0.01,
                                "{original:?} / {corrected:?}: {left:?} != {right:?}"
                            );
                        }
                    }
                }
                check(&layout);
            });
        });
    }

    #[test]
    fn punctuation_unicode_and_wrapping_share_rendered_word_positions_at_each_scale() {
        for (original, corrected) in [
            ("Das gooda", "That's good "),
            ("Das gooda", "That’s good."),
            ("But what'did jew do?", "But what'd Jew do?"),
            ("“Das gooda”", "That's good."),
            ("well i think", "well, I think"),
            ("hello,world", "hello world"),
            ("cafe\u{301} ☕ 世界 next", "café 🙂 世 next"),
            ("the   quick\tfox", "the quick fox"),
            ("the fox", "the quick brown fox"),
            ("the quick brown fox", "the fox"),
            ("one two three", "one\n  two three"),
            ("(\n one two)", "“one two”"),
            ("", "🙂!?\n"),
            ("...", ""),
            ("averyveryverylongword next", "a next"),
        ] {
            for width in [80.0, 240.0, 800.0] {
                for scale in [1.0, 1.25, 1.5, 2.0] {
                    for font in [FontId::monospace(16.0), FontId::proportional(16.0)] {
                        inspect(original, corrected, width, scale, font, |_| {});
                    }
                }
            }
        }
    }

    #[test]
    fn uses_rendered_width_instead_of_character_count() {
        inspect(
            "WWW next",
            "iiiiii next",
            800.0,
            1.25,
            FontId::proportional(16.0),
            |layout| {
                let left = &layout.original.words[0];
                let right = &layout.corrected.words[0];
                assert!(left.galley.size().x > right.galley.size().x);
                let next = layout.corrected.words[1].at;
                assert!((next.x - left.end().x).abs() < 0.01);
                assert_eq!(next.y, 0.0);
            },
        );
    }

    #[test]
    fn caret_stays_tight_to_shortened_word_and_end_of_text() {
        inspect(
            "investigate thiiiiing",
            "investi thing",
            800.0,
            1.0,
            FontId::monospace(16.0),
            |layout| {
                let first = &layout.corrected.words[0];
                let space = layout.corrected.caret(7).min;
                let after_word = first.galley.pos_from_cursor(CCursor::new(7)).min;
                assert_eq!(space, first.at + after_word.to_vec2());
                assert!(space.x < layout.corrected.words[1].at.x);
                let last = &layout.corrected.words[1];
                assert_eq!(
                    layout.corrected.caret(13).min,
                    last.at + last.end().to_vec2()
                );
                assert!(layout.corrected.caret(13).min.x < layout.original.caret(20).min.x);
            },
        );
    }

    #[test]
    fn newline_and_soft_wrap_share_one_break_without_duplicate_blank_lines() {
        inspect(
            "one two",
            "one\ntwo",
            800.0,
            1.0,
            FontId::monospace(16.0),
            |layout| {
                let run = &layout.corrected.words[0];
                assert_eq!(layout.corrected.words[1].at, run.end());
                assert_eq!(run.galley.rows.len(), 2);
                assert_eq!(layout.original.words[1].at, run.end());
            },
        );
        inspect(
            "one two three",
            "one two three",
            70.0,
            1.0,
            FontId::monospace(16.0),
            |layout| {
                let words = &layout.corrected.words;
                assert!(words[1].at.y > words[0].at.y);
                assert!((words[2].at.y - 2.0 * words[1].at.y).abs() < 0.01);
                assert_eq!(words[1].at.x, 0.0);
            },
        );
    }
}
