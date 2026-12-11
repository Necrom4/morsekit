use std::{borrow::Cow, time::Instant};

use unicode_segmentation::UnicodeSegmentation;

use crate::{
    Mode, Timing,
    text_layout::TextLayout,
    translation::{decode_morse, encode_text, normalize_morse_tokens},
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
                Self::Typing(TextInput::new(input.displayed_text()))
            }
            Self::Typing(input) => {
                let mut morse = std::mem::take(&mut input.morse);
                if !morse.is_empty() && !morse.ends_with(char::is_whitespace) {
                    morse.push(' ');
                }
                Self::Keying(MorseInput {
                    pending_start: morse.len(),
                    morse,
                    ..MorseInput::default()
                })
            }
        };
    }

    pub(crate) fn text(&self) -> Cow<'_, str> {
        match self {
            Self::Keying(input) => Cow::Owned(input.displayed_text()),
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
        let mut lines = pasted.split('\n').map(normalize_morse_tokens).peekable();
        if !pasted.contains('\n') && lines.peek().is_none_or(Vec::is_empty) {
            return false;
        }
        self.commit_pending();
        self.keying = Keying::Idle;

        for (index, tokens) in lines.enumerate() {
            if index > 0 {
                self.morse.truncate(self.morse.trim_end_matches(' ').len());
                self.morse.push('\n');
                self.pending_start = self.morse.len();
            } else if !tokens.is_empty()
                && !self.morse.is_empty()
                && !self.morse.trim_end_matches(' ').ends_with(['/', '\n'])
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
        delete_last_morse_word(&mut self.morse);
        self.pending_start = self.morse.len();
        self.keying = Keying::Idle;
    }

    pub(crate) fn clear(&mut self) {
        *self = Self::default();
    }

    fn commit_pending(&mut self) {
        if self.pending_start < self.morse.len() {
            self.morse.push(' ');
            self.pending_start = self.morse.len();
        }
    }

    fn append_token(&mut self, token: &str) {
        self.morse.push_str(token);
        self.commit_pending();
    }

    #[cfg(test)]
    fn pending(&self) -> &str {
        &self.morse[self.pending_start..]
    }

    fn displayed_text(&self) -> String {
        let mut text = decode_morse(&self.morse);
        if self.morse.trim_end_matches(' ').ends_with('/') {
            text.push(' ');
        }
        text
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

fn delete_last_morse_word(morse: &mut String) {
    let trimmed = morse.trim_end_matches(|ch: char| ch == '/' || ch.is_whitespace());
    let end = trimmed.rfind(['/', '\n']).map_or(0, |index| {
        let after = index + 1;
        if morse.as_bytes()[index] == b'/' && morse.as_bytes().get(after) == Some(&b' ') {
            after + 1
        } else {
            after
        }
    });
    morse.truncate(end);
}

#[cfg(test)]
impl InputState {
    pub(crate) fn morse_fixture(morse: &str, pending: &str, keying: Keying) -> Self {
        Self::Keying(MorseInput {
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
    use super::{InputState, TextEdit, TextInput, delete_last_morse_word, word_start};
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
        assert_eq!(input.text(), "ONE\nTWO");
        let InputState::Keying(morse) = &mut input else {
            unreachable!()
        };
        morse.delete_word();
        assert_eq!(input.text(), "ONE\n");
        let InputState::Keying(morse) = &mut input else {
            unreachable!()
        };
        morse.paste("-");
        assert_eq!(input.text(), "ONE\nT");
        input.toggle();
        assert_eq!(input.text(), "ONE\nT");
    }

    #[test]
    fn mode_switches_translate_from_the_active_input() {
        let mut input = InputState::new(Mode::TextToMorse);
        let InputState::Typing(text) = &mut input else {
            unreachable!()
        };
        text.edit(TextEdit::Paste("hello   wørld\nx"));
        input.toggle();
        assert_eq!(input.text(), "HELLO W_RLD\nX");
        input.toggle();
        assert_eq!(input.text(), "HELLO W_RLD\nX");
        assert_eq!(
            input.morse(),
            ".... . .-.. .-.. --- / .-- _ .-. .-.. -..\n-..-"
        );
    }

    #[test]
    fn switching_from_invalid_morse_uses_the_decoded_placeholder() {
        let mut input = InputState::new(Mode::MorseToText);
        let InputState::Keying(morse) = &mut input else {
            unreachable!()
        };
        morse.paste("......");
        assert_eq!(input.morse(), "...... ");
        input.toggle();
        assert_eq!(input.text(), "_");
        assert_eq!(input.morse(), "_");
    }

    #[test]
    fn deleting_pending_morse_after_newline_preserves_previous_word() {
        let mut input = InputState::morse_fixture(
            "--- -. .\n",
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
        assert_eq!(input.text(), "ONE\n");
        assert_eq!(input.morse(), "--- -. .\n");
    }

    #[test]
    fn pasting_morse_reuses_existing_word_and_line_breaks() {
        for (existing, expected) in [(". / ", ". / - "), (".\n", ".\n- ")] {
            let InputState::Keying(mut input) =
                InputState::morse_fixture(existing, "", super::Keying::Idle)
            else {
                unreachable!();
            };
            assert!(input.paste("-"));
            assert_eq!(input.morse, expected);
        }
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

    fn deleted(text: &str) -> String {
        let mut text = text.to_string();
        delete_last_morse_word(&mut text);
        text
    }

    #[test]
    fn removes_unfinished_last_word() {
        assert_eq!(word_start("HELLO WO"), 6);
    }

    #[test]
    fn removes_finished_last_word() {
        assert_eq!(word_start("HELLO WORLD "), 6);
    }

    #[test]
    fn removes_only_word() {
        assert_eq!(word_start("HELLO"), 0);
    }

    #[test]
    fn empty_text_stays_empty() {
        assert_eq!(word_start(""), 0);
    }

    #[test]
    fn removes_unfinished_morse_word() {
        assert_eq!(deleted(".... .. / .-- --- "), ".... .. / ");
    }

    #[test]
    fn removes_finished_morse_word() {
        assert_eq!(deleted(".... .. / .-- --- / "), ".... .. / ");
    }

    #[test]
    fn removes_morse_letter_in_progress() {
        assert_eq!(deleted(".... .. / .-"), ".... .. / ");
    }
}
