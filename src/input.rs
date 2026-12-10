use std::{borrow::Cow, time::Instant};

use unicode_segmentation::UnicodeSegmentation;

use crate::{
    Mode, Timing,
    text_layout::TextLayout,
    translation::{decode, encode_text, normalize_morse_tokens},
};

pub(crate) enum InputState {
    Keying(MorseInput),
    Typing(TextInput),
}

impl InputState {
    pub(crate) fn new(mode: Mode) -> Self {
        match mode {
            Mode::MorseToText => Self::Keying(MorseInput::default()),
            Mode::TextToMorse => Self::Typing(TextInput::default()),
        }
    }

    pub(crate) fn mode(&self) -> Mode {
        match self {
            Self::Keying(_) => Mode::MorseToText,
            Self::Typing(_) => Mode::TextToMorse,
        }
    }

    pub(crate) fn keying(&self) -> Keying {
        match self {
            Self::Keying(input) => input.keying,
            Self::Typing(_) => Keying::Idle,
        }
    }

    pub(crate) fn toggle(&mut self) {
        *self = match self {
            Self::Keying(input) => {
                input.commit_pending();
                Self::Typing(TextInput::new(std::mem::take(&mut input.text)))
            }
            Self::Typing(input) => {
                let mut morse = std::mem::take(&mut input.morse);
                if !morse.is_empty() {
                    morse.push(' ');
                }
                Self::Keying(MorseInput {
                    pending_start: morse.len(),
                    morse,
                    text: std::mem::take(&mut input.text),
                    ..MorseInput::default()
                })
            }
        };
    }

    pub(crate) fn text(&self) -> Cow<'_, str> {
        match self {
            Self::Keying(input) => input.displayed_text(),
            Self::Typing(input) => Cow::Borrowed(&input.text),
        }
    }

    pub(crate) fn morse(&self) -> &str {
        match self {
            Self::Keying(input) => &input.morse,
            Self::Typing(input) => &input.morse,
        }
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub(crate) enum Keying {
    #[default]
    Idle,
    Down {
        since: Instant,
    },
    Waiting {
        since: Instant,
        letter_ended: bool,
    },
}

#[derive(Default)]
pub(crate) struct MorseInput {
    morse: String,
    text: String,
    // The uncommitted letter is the suffix starting here.
    pending_start: usize,
    keying: Keying,
}

impl MorseInput {
    pub(crate) fn press(&mut self) {
        self.keying = Keying::Down {
            since: Instant::now(),
        };
    }

    pub(crate) fn release(&mut self, timing: Timing) -> bool {
        let Keying::Down { since } = self.keying else {
            return false;
        };
        let now = Instant::now();
        let signal = if now - since < timing.dah_threshold {
            '.'
        } else {
            '-'
        };
        self.morse.push(signal);
        self.keying = Keying::Waiting {
            since: now,
            letter_ended: false,
        };
        true
    }

    pub(crate) fn tick(&mut self, timing: Timing) -> bool {
        let Keying::Waiting {
            since,
            letter_ended,
        } = self.keying
        else {
            return false;
        };
        let gap = since.elapsed();
        if !letter_ended && gap >= timing.letter_gap_threshold {
            self.commit_pending();
            self.keying = Keying::Waiting {
                since,
                letter_ended: true,
            };
        }
        if gap >= timing.word_gap_threshold {
            self.append_token("/");
            self.keying = Keying::Idle;
            return true;
        }
        false
    }

    pub(crate) fn paste(&mut self, pasted: &str) -> bool {
        let pasted = pasted.replace("\r\n", "\n").replace('\r', "\n");
        if !pasted.contains('\n') && normalize_morse_tokens(&pasted).is_empty() {
            return false;
        }
        self.commit_pending();
        self.keying = Keying::Idle;

        for (index, line) in pasted.split('\n').enumerate() {
            if index > 0 {
                self.morse.truncate(self.morse.trim_end_matches(' ').len());
                self.morse.push('\n');
                self.text.push('\n');
                self.pending_start = self.morse.len();
            }
            let tokens = normalize_morse_tokens(line);
            if !tokens.is_empty()
                && !self.morse.is_empty()
                && !self.text.ends_with(char::is_whitespace)
            {
                self.append_token("/");
            }
            for token in tokens {
                self.append_token(&token);
            }
        }
        true
    }

    pub(crate) fn delete_word(&mut self) {
        let pending_new_word = !self.pending().is_empty()
            && self.morse[..self.pending_start].ends_with("/ ")
            && self.text.ends_with(char::is_whitespace);
        delete_last_word(&mut self.morse, "/ ");
        if !pending_new_word {
            delete_last_text_word(&mut self.text);
        }
        self.pending_start = self.morse.len();
        self.keying = Keying::Idle;
    }

    pub(crate) fn clear(&mut self) {
        *self = Self::default();
    }

    fn commit_pending(&mut self) {
        if self.pending_start < self.morse.len() {
            let decoded = decode(self.pending());
            self.text.push(decoded);
            self.morse.push(' ');
            self.pending_start = self.morse.len();
        }
    }

    fn append_token(&mut self, token: &str) {
        self.morse.push_str(token);
        self.commit_pending();
    }

    fn pending(&self) -> &str {
        &self.morse[self.pending_start..]
    }

    fn displayed_text(&self) -> Cow<'_, str> {
        let pending = self.pending();
        if pending.is_empty() {
            Cow::Borrowed(&self.text)
        } else {
            let mut text = self.text.clone();
            text.push(decode(pending));
            Cow::Owned(text)
        }
    }
}

#[derive(Default)]
pub(crate) struct TextInput {
    text: String,
    morse: String,
    cursor: usize,
    preferred_column: Option<usize>,
}

pub(crate) enum TextEdit<'a> {
    Insert(char),
    Backspace,
    Delete,
    DeleteWord,
    Clear,
    Paste(&'a str),
}

impl TextInput {
    fn new(text: String) -> Self {
        let morse = encode_text(&text);
        let cursor = text.len();
        Self {
            text,
            morse,
            cursor,
            preferred_column: None,
        }
    }

    pub(crate) fn edit(&mut self, edit: TextEdit<'_>) -> bool {
        let mut changed = true;
        match edit {
            TextEdit::Insert(ch) => {
                self.text.insert(self.cursor, ch);
                self.cursor += ch.len_utf8();
            }
            TextEdit::Backspace => {
                if let Some((start, _)) =
                    self.text[..self.cursor].grapheme_indices(true).next_back()
                {
                    self.text.drain(start..self.cursor);
                    self.cursor = start;
                } else {
                    changed = false;
                }
            }
            TextEdit::Delete => {
                if let Some(grapheme) = self.text[self.cursor..].graphemes(true).next() {
                    self.text.drain(self.cursor..self.cursor + grapheme.len());
                } else {
                    changed = false;
                }
            }
            TextEdit::DeleteWord => {
                let start = word_start(&self.text[..self.cursor]);
                changed = start != self.cursor;
                self.text.drain(start..self.cursor);
                self.cursor = start;
            }
            TextEdit::Clear => {
                changed = !self.text.is_empty();
                self.text.clear();
                self.cursor = 0;
            }
            TextEdit::Paste(pasted) => {
                let sanitized = sanitize_text(pasted);
                if sanitized.is_empty() {
                    return false;
                }
                self.text.insert_str(self.cursor, &sanitized);
                self.cursor += sanitized.len();
            }
        }
        if !changed {
            return false;
        }
        // Inserting a combining mark can merge graphemes across the cursor.
        self.cursor = self
            .text
            .grapheme_indices(true)
            .map(|(i, _)| i)
            .chain(std::iter::once(self.text.len()))
            .find(|&i| i >= self.cursor)
            .unwrap_or(self.text.len());
        self.preferred_column = None;
        self.morse = encode_text(&self.text);
        true
    }

    pub(crate) fn move_horizontal(&mut self, right: bool) {
        self.cursor = if right {
            self.text[self.cursor..]
                .graphemes(true)
                .next()
                .map_or(self.cursor, |g| self.cursor + g.len())
        } else {
            self.text[..self.cursor]
                .grapheme_indices(true)
                .next_back()
                .map_or(self.cursor, |(i, _)| i)
        };
        self.preferred_column = None;
    }

    pub(crate) fn move_vertical(&mut self, down: bool, width: u16) {
        let layout = TextLayout::new(&self.text, width);
        let (_, column) = layout.position(self.cursor);
        let preferred = *self.preferred_column.get_or_insert(column);
        self.cursor = layout.vertical(self.cursor, down, preferred);
    }

    pub(crate) fn cursor(&self) -> usize {
        self.cursor
    }

    pub(crate) fn text(&self) -> &str {
        &self.text
    }

    pub(crate) fn morse(&self) -> &str {
        &self.morse
    }
}

fn sanitize_text(pasted: &str) -> String {
    let mut sanitized = String::new();
    let mut prev_cr = false;
    for ch in pasted.chars() {
        match ch {
            '\r' => sanitized.push('\n'),
            '\t' => sanitized.push(' '),
            '\n' if !prev_cr => sanitized.push('\n'),
            ch if !ch.is_control() => sanitized.push(ch),
            _ => {}
        }
        prev_cr = ch == '\r';
    }
    sanitized
}

fn word_start(text: &str) -> usize {
    let end = text.trim_end_matches(char::is_whitespace);
    end.char_indices()
        .rev()
        .find(|(_, ch)| ch.is_whitespace())
        .map_or(0, |(i, ch)| i + ch.len_utf8())
}

fn delete_last_text_word(text: &mut String) {
    let end = word_start(text);
    text.truncate(end);
}

fn delete_last_word(text: &mut String, separator: &str) {
    let trimmed = text.trim_end_matches(|c: char| separator.contains(c));
    let end = trimmed
        .rfind(separator)
        .map_or(0, |index| index + separator.len());
    text.truncate(end);
}

#[cfg(test)]
impl InputState {
    pub(crate) fn morse_fixture(text: &str, morse: &str, pending: &str, keying: Keying) -> Self {
        Self::Keying(MorseInput {
            text: text.into(),
            morse: format!("{morse}{pending}"),
            pending_start: morse.len(),
            keying,
        })
    }

    pub(crate) fn pending(&self) -> &str {
        match self {
            Self::Keying(input) => input.pending(),
            Self::Typing(_) => "",
        }
    }

    pub(crate) fn set_keying(&mut self, keying: Keying) {
        let Self::Keying(input) = self else {
            panic!("expected Morse input");
        };
        input.keying = keying;
    }
}

#[cfg(test)]
mod tests {
    use super::{InputState, TextEdit, TextInput, delete_last_word};
    use crate::Mode;

    #[test]
    fn edits_at_cursor_and_joins_lines() {
        let mut input = TextInput::new("ab\ncd".into());
        input.move_horizontal(false);
        input.move_horizontal(false);
        assert!(input.edit(TextEdit::Backspace));
        assert_eq!(input.text(), "abcd");
        assert!(input.edit(TextEdit::Insert('\n')));
        assert!(input.edit(TextEdit::Paste("X\r\nY\rZ\t!")));
        assert_eq!(input.text(), "ab\nX\nY\nZ !cd");
        assert_eq!(input.morse(), crate::translation::encode_text(input.text()));
    }

    #[test]
    fn navigation_and_deletion_use_grapheme_boundaries() {
        let mut input = TextInput::new("a👨‍👩‍👧‍👦e\u{301}界".into());
        input.move_horizontal(false);
        assert!(input.edit(TextEdit::Backspace));
        assert_eq!(input.text(), "a👨‍👩‍👧‍👦界");
        assert!(input.edit(TextEdit::Backspace));
        assert_eq!(input.text(), "a界");
        assert!(input.edit(TextEdit::Delete));
        assert_eq!(input.text(), "a");
    }

    #[test]
    fn vertical_movement_restores_preferred_column() {
        let mut input = TextInput::new("abcd\nx\nabcd".into());
        input.move_vertical(false, 20);
        assert_eq!(input.cursor(), 6);
        input.move_vertical(false, 20);
        assert_eq!(input.cursor(), 4);
    }

    #[test]
    fn multiline_text_survives_switching_and_morse_edits() {
        let mut input = InputState::new(Mode::TextToMorse);
        let InputState::Typing(text) = &mut input else {
            unreachable!()
        };
        text.edit(TextEdit::Paste("one\ntwo"));
        input.toggle();
        assert_eq!(input.text(), "one\ntwo");
        let InputState::Keying(morse) = &mut input else {
            unreachable!()
        };
        morse.delete_word();
        assert_eq!(input.text(), "one\n");
        let InputState::Keying(morse) = &mut input else {
            unreachable!()
        };
        morse.paste("-");
        assert_eq!(input.text(), "one\nT");
        input.toggle();
        assert_eq!(input.text(), "one\nT");
    }

    #[test]
    fn deleting_pending_morse_after_newline_preserves_previous_word() {
        let mut input = InputState::morse_fixture(
            "one\n",
            "--- -. . / ",
            ".",
            super::Keying::Waiting {
                since: std::time::Instant::now(),
                letter_ended: false,
            },
        );
        let InputState::Keying(morse) = &mut input else {
            unreachable!()
        };
        morse.delete_word();
        assert_eq!(input.text(), "one\n");
        assert_eq!(input.morse(), "--- -. . / ");
    }

    #[test]
    fn word_deletion_uses_cursor_and_multiline_whitespace() {
        let mut input = TextInput::new("one\ntwo three".into());
        for _ in 0..6 {
            input.move_horizontal(false);
        }
        assert!(input.edit(TextEdit::DeleteWord));
        assert_eq!(input.text(), "one\n three");
        assert_eq!(input.cursor(), 4);
    }

    fn deleted(text: &str, separator: &str) -> String {
        let mut text = text.to_string();
        delete_last_word(&mut text, separator);
        text
    }

    #[test]
    fn removes_unfinished_last_word() {
        assert_eq!(deleted("HELLO WO", " "), "HELLO ");
    }

    #[test]
    fn removes_finished_last_word() {
        assert_eq!(deleted("HELLO WORLD ", " "), "HELLO ");
    }

    #[test]
    fn removes_only_word() {
        assert_eq!(deleted("HELLO", " "), "");
    }

    #[test]
    fn empty_text_stays_empty() {
        assert_eq!(deleted("", " "), "");
    }

    #[test]
    fn removes_unfinished_morse_word() {
        assert_eq!(deleted(".... .. / .-- --- ", "/ "), ".... .. / ");
    }

    #[test]
    fn removes_finished_morse_word() {
        assert_eq!(deleted(".... .. / .-- --- / ", "/ "), ".... .. / ");
    }

    #[test]
    fn removes_morse_letter_in_progress() {
        assert_eq!(deleted(".... .. / .-", "/ "), ".... .. / ");
    }
}
