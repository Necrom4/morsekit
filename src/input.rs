use std::{borrow::Cow, time::Instant};

use crate::{
    Mode, Timing,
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
        let tokens = normalize_morse_tokens(pasted);
        if tokens.is_empty() {
            return false;
        }
        self.commit_pending();
        self.keying = Keying::Idle;

        if !self.morse.is_empty() && !self.text.ends_with(' ') {
            self.append_token("/");
        }
        for token in tokens {
            self.append_token(&token);
        }
        true
    }

    pub(crate) fn delete_word(&mut self) {
        delete_last_word(&mut self.morse, "/ ");
        delete_last_word(&mut self.text, " ");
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
}

pub(crate) enum TextEdit<'a> {
    Insert(char),
    Backspace,
    DeleteWord,
    Clear,
    Paste(&'a str),
}

impl TextInput {
    fn new(text: String) -> Self {
        let morse = encode_text(&text);
        Self { text, morse }
    }

    pub(crate) fn edit(&mut self, edit: TextEdit<'_>) -> bool {
        match edit {
            TextEdit::Insert(ch) => self.text.push(ch),
            TextEdit::Backspace => {
                self.text.pop();
            }
            TextEdit::DeleteWord => delete_last_word(&mut self.text, " "),
            TextEdit::Clear => self.text.clear(),
            TextEdit::Paste(pasted) => {
                let sanitized = sanitize_text(pasted);
                if sanitized.is_empty() {
                    return false;
                }
                self.text.push_str(&sanitized);
            }
        }
        self.morse = encode_text(&self.text);
        true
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
            '\r' | '\t' => sanitized.push(' '),
            '\n' if !prev_cr => sanitized.push(' '),
            ch if !ch.is_control() => sanitized.push(ch),
            _ => {}
        }
        prev_cr = ch == '\r';
    }
    sanitized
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
    use super::delete_last_word;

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
