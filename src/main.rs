use clap::{CommandFactory, Parser, error::ErrorKind};
use ratatui::{
    DefaultTerminal, Frame,
    buffer::Buffer,
    crossterm::{
        clipboard::CopyToClipboard,
        event::{
            Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, KeyboardEnhancementFlags,
            PopKeyboardEnhancementFlags, PushKeyboardEnhancementFlags, poll, read,
        },
        execute,
        terminal::supports_keyboard_enhancement,
    },
    layout::{Constraint, Layout, Rect},
    style::Stylize,
    symbols::border,
    text::{Line, Text},
    widgets::{Block, Padding, Paragraph, Widget, Wrap},
};
use rodio::{DeviceSinkBuilder, MixerDeviceSink, Player, Source, source::SineWave};
use std::{
    collections::HashMap,
    io,
    sync::LazyLock,
    time::{Duration, Instant},
};
const POLL_INTERVAL: Duration = Duration::from_millis(10);
const COPIED_MESSAGE_DURATION: Duration = Duration::from_secs(2);
const CURSOR: &str = "█";
const CURSOR_BLINK_INTERVAL: Duration = Duration::from_millis(530);

static MORSE_TABLE: LazyLock<HashMap<&str, char>> = LazyLock::new(|| {
    HashMap::from([
        // Letters
        (".-", 'A'),
        ("-...", 'B'),
        ("-.-.", 'C'),
        ("-..", 'D'),
        (".", 'E'),
        ("..-.", 'F'),
        ("--.", 'G'),
        ("....", 'H'),
        ("..", 'I'),
        (".---", 'J'),
        ("-.-", 'K'),
        (".-..", 'L'),
        ("--", 'M'),
        ("-.", 'N'),
        ("---", 'O'),
        (".--.", 'P'),
        ("--.-", 'Q'),
        (".-.", 'R'),
        ("...", 'S'),
        ("-", 'T'),
        ("..-", 'U'),
        ("...-", 'V'),
        (".--", 'W'),
        ("-..-", 'X'),
        ("-.--", 'Y'),
        ("--..", 'Z'),
        // Figures
        ("-----", '0'),
        (".----", '1'),
        ("..---", '2'),
        ("...--", '3'),
        ("....-", '4'),
        (".....", '5'),
        ("-....", '6'),
        ("--...", '7'),
        ("---..", '8'),
        ("----.", '9'),
        // Punctuation
        (".-.-.-", '.'),
        ("--..--", ','),
        ("---...", ':'),
        ("..--..", '?'),
        (".----.", '\''),
        ("-....-", '-'),
        ("-..-.", '/'),
        ("-.--.", '('),
        ("-.--.-", ')'),
        (".-..-.", '"'),
        ("-...-", '='),
        (".-.-.", '+'),
        (".--.-.", '@'),
        // Word separator
        ("/", ' '),
    ])
});

#[derive(Parser, Debug)]
#[command(version, about = "Live Morse code translator")]
struct Args {
    /// Minimum signal duration, in dits, classified as a dah
    #[arg(long, default_value_t = 2, value_parser = clap::value_parser!(u64).range(1..=u64::MAX / 1_200))]
    dah_threshold: u64,
    /// Silence threshold, in dits, that ends a letter
    #[arg(long, default_value_t = 2, value_parser = clap::value_parser!(u64).range(1..=u64::MAX / 1_200))]
    letter_gap_threshold: u64,
    /// Silence threshold, in dits, that creates a word gap
    #[arg(long, default_value_t = 5, value_parser = clap::value_parser!(u64).range(1..=u64::MAX / 1_200))]
    word_gap_threshold: u64,
    /// Mute beep sound
    #[arg(short, long)]
    mute: bool,
    /// Tone frequency in Hz
    #[arg(short, long, default_value_t = 600, value_parser = clap::value_parser!(u16).range(220..=880))]
    pitch: u16,
    /// Morse speed in words per minute
    #[arg(short, long, default_value_t = 12, value_parser = clap::value_parser!(u64).range(1..=50))]
    wpm: u64,
}

impl Args {
    fn validate(&self) -> Result<(), clap::Error> {
        if self.word_gap_threshold < self.letter_gap_threshold {
            return Err(Args::command().error(
                ErrorKind::ArgumentConflict,
                format!(
                    "`--word-gap-threshold` ({}) must not be smaller than `--letter-gap-threshold` ({})",
                    self.word_gap_threshold, self.letter_gap_threshold
                ),
            ));
        }
        Ok(())
    }
}

struct KeyboardEnhancementGuard {
    keyboard_enhancement_enabled: bool,
}

impl KeyboardEnhancementGuard {
    fn enable() -> io::Result<Self> {
        let mut guard = Self {
            keyboard_enhancement_enabled: false,
        };
        execute!(
            io::stdout(),
            PushKeyboardEnhancementFlags(KeyboardEnhancementFlags::REPORT_EVENT_TYPES)
        )?;
        guard.keyboard_enhancement_enabled = true;

        Ok(guard)
    }
}

impl Drop for KeyboardEnhancementGuard {
    fn drop(&mut self) {
        if self.keyboard_enhancement_enabled {
            let _ = execute!(io::stdout(), PopKeyboardEnhancementFlags);
        }
        while let Ok(true) = poll(Duration::ZERO)
            && read().is_ok()
        {}
    }
}

#[derive(Debug, Clone, Copy)]
struct Timing {
    dah_threshold: Duration,
    letter_gap_threshold: Duration,
    word_gap_threshold: Duration,
}

impl Timing {
    fn from_args(args: &Args) -> Self {
        // Following https://morsecode.world/international/timing.
        let dit_ms = 60_000 / (50 * args.wpm);
        Self {
            dah_threshold: Duration::from_millis(args.dah_threshold * dit_ms),
            letter_gap_threshold: Duration::from_millis(args.letter_gap_threshold * dit_ms),
            word_gap_threshold: Duration::from_millis(args.word_gap_threshold * dit_ms),
        }
    }
}

const MIN_WIDTH: u16 = 77;
const MIN_HEIGHT: u16 = 10;

fn is_too_small(width: u16, height: u16) -> bool {
    width < MIN_WIDTH || height < MIN_HEIGHT
}

struct App {
    timing: Timing,
    // TODO: add a text->morse mode (`Mode::TextToMorse`).
    pending_morse: String,
    morse: String,
    text: String,
    // keying state
    key_pressed_at: Option<Instant>,
    last_signal_ended_at: Option<Instant>,
    letter_gap_added: bool,
    // audio
    active_tone: Option<Player>,
    audio_device: Option<MixerDeviceSink>,
    pitch: f32,
    too_small: bool,
    copied_at: Option<Instant>,
    cursor_blink_started_at: Instant,
    exit: bool,
}

impl App {
    fn new(timing: Timing, audio_device: Option<MixerDeviceSink>, pitch: f32) -> Self {
        Self {
            timing,
            pending_morse: String::new(),
            morse: String::new(),
            text: String::new(),
            key_pressed_at: None,
            last_signal_ended_at: None,
            letter_gap_added: false,
            active_tone: None,
            audio_device,
            pitch,
            too_small: false,
            copied_at: None,
            cursor_blink_started_at: Instant::now(),
            exit: false,
        }
    }

    fn run(&mut self, terminal: &mut DefaultTerminal) -> io::Result<()> {
        while !self.exit {
            let size = terminal.size()?;
            self.too_small = is_too_small(size.width, size.height);
            terminal.draw(|frame| self.draw(frame))?;
            self.handle_events()?;
            self.tick();
        }
        Ok(())
    }

    fn draw(&self, frame: &mut Frame) {
        frame.render_widget(self, frame.area());
    }

    fn handle_events(&mut self) -> io::Result<()> {
        if poll(POLL_INTERVAL)?
            && let Event::Key(key_event) = read()?
        {
            self.handle_key_event(key_event)
        };
        Ok(())
    }

    fn tick(&mut self) {
        if let Some(signal_ended_at) = self.last_signal_ended_at {
            let gap = signal_ended_at.elapsed();
            if !self.letter_gap_added && gap >= self.timing.letter_gap_threshold {
                self.text.extend(decode(&self.pending_morse));
                self.pending_morse.clear();
                self.morse.push(' ');
                self.letter_gap_added = true;
            }
            if gap >= self.timing.word_gap_threshold {
                self.morse.push_str("/ ");
                self.text.push(' ');
                self.last_signal_ended_at = None;
            }
        }
    }

    fn handle_key_event(&mut self, key_event: KeyEvent) {
        match key_event.kind {
            KeyEventKind::Press => match key_event.code {
                // TODO: enable quitting on `q` in text->morse mode.
                KeyCode::Esc => self.exit(),
                KeyCode::Char('c') if key_event.modifiers.contains(KeyModifiers::CONTROL) => {
                    self.exit()
                }
                KeyCode::Char(' ') if self.key_pressed_at.is_none() && !self.too_small => {
                    self.key_pressed_at = Some(Instant::now());
                    if let Some(audio_device) = &self.audio_device {
                        let player = Player::connect_new(audio_device.mixer());
                        let source = SineWave::new(self.pitch).amplify(0.20);
                        player.append(source);
                        self.active_tone = Some(player);
                    }
                    self.last_signal_ended_at = None;
                    self.letter_gap_added = false;
                }
                KeyCode::Backspace if self.key_pressed_at.is_none() && !self.too_small => {
                    self.delete_last_word();
                    self.restart_cursor_blink();
                }
                KeyCode::Char('y') if key_event.modifiers.contains(KeyModifiers::CONTROL) => {
                    self.copy_text()
                }
                _ => {}
            },
            KeyEventKind::Release => match key_event.code {
                KeyCode::Char(' ') if let Some(signal_started_at) = self.key_pressed_at => {
                    let signal_ended_at = Instant::now();
                    if let Some(player) = self.active_tone.take() {
                        player.stop();
                    }
                    let duration = signal_ended_at - signal_started_at;
                    let signal = if duration < self.timing.dah_threshold {
                        '.'
                    } else {
                        '-'
                    };
                    self.pending_morse.push(signal);
                    self.morse.push(signal);
                    self.key_pressed_at.take();
                    self.last_signal_ended_at = Some(signal_ended_at);
                    self.restart_cursor_blink();
                }
                _ => {}
            },
            _ => {}
        }
    }

    fn delete_last_word(&mut self) {
        let finished_word = self.morse.ends_with("/ ");
        let last_word = self.morse.trim_end_matches(['/', ' ']);
        let last_word = last_word
            .rsplit_once("/ ")
            .map_or(last_word, |(_, word)| word);
        let committed_morse = last_word
            .strip_suffix(&self.pending_morse)
            .unwrap_or(last_word);
        let decoded_chars = committed_morse
            .split_whitespace()
            .filter(|sequence| decode(sequence).is_some())
            .count();

        if finished_word {
            self.text.pop();
        }
        for _ in 0..decoded_chars {
            self.text.pop();
        }
        delete_last_word(&mut self.morse, "/ ");
        self.pending_morse.clear();
        self.last_signal_ended_at = None;
        self.letter_gap_added = false;
    }

    fn displayed_text(&self) -> String {
        let mut text = self.text.clone();
        text.extend(decode(&self.pending_morse));
        text
    }

    fn copy_text(&mut self) {
        let text = self.displayed_text();
        let text = text.trim();
        if !text.is_empty()
            && execute!(io::stdout(), CopyToClipboard::to_clipboard_from(text)).is_ok()
        {
            self.copied_at = Some(Instant::now());
        }
    }

    fn recently_copied(&self) -> bool {
        self.copied_at
            .is_some_and(|copied_at| copied_at.elapsed() < COPIED_MESSAGE_DURATION)
    }

    fn restart_cursor_blink(&mut self) {
        self.cursor_blink_started_at = Instant::now();
    }

    // Solid while the key is held, so the cursor never disappears mid-signal.
    fn cursor_visible(&self) -> bool {
        self.key_pressed_at.is_some() || is_blink_on(self.cursor_blink_started_at.elapsed())
    }

    fn exit(&mut self) {
        self.exit = true;
    }
}

fn is_blink_on(elapsed: Duration) -> bool {
    (elapsed.as_millis() / CURSOR_BLINK_INTERVAL.as_millis()).is_multiple_of(2)
}

impl Widget for &App {
    fn render(self, area: Rect, buf: &mut Buffer) {
        if is_too_small(area.width, area.height) {
            let message = Text::from(vec![
                Line::from("Terminal window too small".bold().red()),
                Line::from(format!(
                    "Resize to at least {MIN_WIDTH}x{MIN_HEIGHT} (now {}x{})",
                    area.width, area.height
                )),
            ]);
            Paragraph::new(message)
                .centered()
                .wrap(Wrap { trim: true })
                .render(area, buf);
            return;
        }

        let layout = Layout::vertical([Constraint::Percentage(50), Constraint::Fill(1)]);
        let [top, bottom] = layout.areas(area);

        let title = Line::from(vec![" ".into(), " morsekit ".bold().on_red(), " ".into()]);
        let morse_title = Line::from(" MORSE ".bold());
        let block_top = Block::bordered()
            .title(morse_title.left_aligned())
            .title(title.centered())
            .border_set(border::ROUNDED)
            .padding(Padding::uniform(1));
        let mut morse = Line::from(self.morse.as_str());
        if self.cursor_visible() {
            morse.push_span(CURSOR);
        }
        Paragraph::new(morse)
            .left_aligned()
            .wrap(Wrap { trim: true })
            .block(block_top)
            .render(top, buf);

        let text_title = Line::from(" TEXT ".bold());
        let instructions = if self.recently_copied() {
            Line::from(" Copied to clipboard ".green().bold())
        } else {
            Line::from(vec![
                " Space".blue().bold(),
                " to sign | ".into(),
                "Backspace".yellow().bold(),
                " to delete a word | ".into(),
                "Ctrl-Y".green().bold(),
                " to copy | ".into(),
                "Esc".red().bold(),
                " to quit ".into(),
            ])
        };
        let block_bottom = Block::bordered()
            .title(text_title.left_aligned())
            .title_bottom(instructions.centered())
            .border_set(border::ROUNDED)
            .padding(Padding::uniform(1));
        Paragraph::new(self.displayed_text())
            .left_aligned()
            .wrap(Wrap { trim: true })
            .block(block_bottom)
            .render(bottom, buf);
    }
}

fn decode(morse: &str) -> Option<char> {
    MORSE_TABLE.get(morse).copied()
}
fn delete_last_word(text: &mut String, separator: &str) {
    let trimmed = text.trim_end_matches(|c: char| separator.contains(c));
    let end = trimmed
        .rfind(separator)
        .map_or(0, |index| index + separator.len());
    text.truncate(end);
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args = Args::parse();
    if let Err(error) = args.validate() {
        error.exit();
    }
    if !supports_keyboard_enhancement()? {
        eprintln!("error: this terminal does not support the Kitty keyboard protocol");
        eprintln!("  your terminal won't pick up `KeyEventKind::Release`");
        eprintln!(
            "  help: consider using one of the listed terminals, see https://sw.kovidgoyal.net/kitty/keyboard-protocol/"
        );
        std::process::exit(1);
    }
    let timing = Timing::from_args(&args);

    let audio_device = if args.mute {
        None
    } else {
        let mut audio_device = DeviceSinkBuilder::open_default_sink().unwrap_or_else(|error| {
            eprintln!("error: could not open the default audio output device");
            eprintln!("  {error}");
            eprintln!("  help: run with `--mute` to use morsekit without sound");
            std::process::exit(1);
        });
        audio_device.log_on_drop(false);
        Some(audio_device)
    };

    ratatui::run(|terminal| {
        let _guard = KeyboardEnhancementGuard::enable()?;
        App::new(timing, audio_device, f32::from(args.pitch)).run(terminal)
    })?;

    Ok(())
}

#[cfg(test)]
mod tests {
    mod layout {
        use super::super::{
            App, Args, COPIED_MESSAGE_DURATION, CURSOR, CURSOR_BLINK_INTERVAL, MIN_HEIGHT,
            MIN_WIDTH, Timing, is_too_small,
        };
        use clap::Parser;
        use ratatui::{buffer::Buffer, layout::Rect, widgets::Widget};
        use std::time::Instant;

        fn app() -> App {
            let args = Args::try_parse_from(["morsekit"]).expect("defaults should parse");
            App::new(Timing::from_args(&args), None, 600.0)
        }

        fn render_app(app: &App, width: u16, height: u16) -> String {
            let area = Rect::new(0, 0, width, height);
            let mut buffer = Buffer::empty(area);
            app.render(area, &mut buffer);
            buffer.content().iter().map(|cell| cell.symbol()).collect()
        }

        fn render_rows(app: &App, width: u16, height: u16) -> Vec<String> {
            let area = Rect::new(0, 0, width, height);
            let mut buffer = Buffer::empty(area);
            app.render(area, &mut buffer);
            buffer
                .content()
                .chunks(usize::from(width))
                .map(|row| row.iter().map(|cell| cell.symbol()).collect())
                .collect()
        }

        fn render_text(width: u16, height: u16) -> String {
            render_app(&app(), width, height)
        }

        #[test]
        fn minimum_size_is_accepted() {
            assert!(!is_too_small(MIN_WIDTH, MIN_HEIGHT));
        }

        #[test]
        fn one_less_column_or_row_is_too_small() {
            assert!(is_too_small(MIN_WIDTH - 1, MIN_HEIGHT));
            assert!(is_too_small(MIN_WIDTH, MIN_HEIGHT - 1));
        }

        #[test]
        fn small_terminal_shows_warning_instead_of_ui() {
            let text = render_text(MIN_WIDTH - 1, MIN_HEIGHT);

            assert!(text.contains("Terminal window too small"));
            assert!(!text.contains("MORSE"));
        }

        #[test]
        fn large_enough_terminal_shows_ui() {
            let text = render_text(MIN_WIDTH, MIN_HEIGHT);

            assert!(text.contains("MORSE"));
            assert!(text.contains(
                "Space to sign | Backspace to delete a word | Ctrl-Y to copy | Esc to quit"
            ));
            assert!(!text.contains("too small"));
        }

        #[test]
        fn footer_confirms_a_recent_copy() {
            let mut app = app();
            app.copied_at = Some(Instant::now());

            let text = render_app(&app, MIN_WIDTH, MIN_HEIGHT);

            assert!(text.contains("Copied to clipboard"));
            assert!(!text.contains("Ctrl-Y to copy"));
        }

        #[test]
        fn footer_shows_hints_again_after_the_copy_message() {
            let mut app = app();
            app.copied_at = Instant::now().checked_sub(COPIED_MESSAGE_DURATION);

            let text = render_app(&app, MIN_WIDTH, MIN_HEIGHT);

            assert!(text.contains("Ctrl-Y to copy"));
            assert!(!text.contains("Copied to clipboard"));
        }

        #[test]
        fn displayed_text_includes_the_letter_in_progress() {
            let mut app = app();
            app.text.push_str("SO");
            app.pending_morse.push('-');

            assert_eq!(app.displayed_text(), "SOT");
        }

        #[test]
        fn unknown_pending_and_finished_sequences_do_not_add_text() {
            let mut app = app();
            app.text.push('A');
            app.pending_morse.push_str("......");
            app.morse.push_str("......");

            assert_eq!(app.displayed_text(), "A");

            app.last_signal_ended_at = Instant::now().checked_sub(app.timing.letter_gap_threshold);
            app.tick();

            assert_eq!(app.text, "A");
            assert_eq!(app.displayed_text(), "A");
            assert_eq!(app.morse, "...... ");
            assert!(app.pending_morse.is_empty());
        }

        #[test]
        fn deleting_unknown_only_word_preserves_previous_translation() {
            for finished in [false, true] {
                let mut app = app();
                app.morse = if finished {
                    ".- / ...... / "
                } else {
                    ".- / ...... "
                }
                .into();
                app.text = if finished { "A  " } else { "A " }.into();

                app.delete_last_word();

                assert_eq!(app.morse, ".- / ");
                assert_eq!(app.text, "A ");
            }
        }

        #[test]
        fn deleting_pending_only_word_preserves_previous_translation() {
            for pending in [".", "......"] {
                let mut app = app();
                app.morse = format!(".- / {pending}");
                app.pending_morse = pending.into();
                app.text = "A ".into();

                app.delete_last_word();

                assert_eq!(app.morse, ".- / ");
                assert_eq!(app.text, "A ");
                assert!(app.pending_morse.is_empty());
            }
        }

        #[test]
        fn deleting_word_with_known_and_unknown_sequences_removes_only_its_translation() {
            let mut app = app();
            app.morse = ".- / - ...... .".into();
            app.pending_morse = ".".into();
            app.text = "A T".into();

            app.delete_last_word();

            assert_eq!(app.morse, ".- / ");
            assert_eq!(app.text, "A ");
        }

        #[test]
        fn cursor_follows_the_morse_text() {
            let mut app = app();
            app.morse.push_str(".- ");

            assert!(render_app(&app, MIN_WIDTH, MIN_HEIGHT).contains(&format!(".- {CURSOR}")));
        }

        #[test]
        fn cursor_wraps_with_the_morse_text() {
            let mut app = app();
            let inner_width = usize::from(MIN_WIDTH) - 4;
            app.morse = ".".repeat(inner_width);

            // At the minimum height the top panel only fits one row of text.
            let rows = render_rows(&app, MIN_WIDTH, MIN_HEIGHT * 2);
            let row_of = |needle: &str| rows.iter().position(|row| row.contains(needle));

            assert_eq!(row_of(CURSOR), row_of(".").map(|row| row + 1));
        }

        #[test]
        fn cursor_is_hidden_during_the_off_half_of_a_blink() {
            let mut app = app();
            app.cursor_blink_started_at = Instant::now()
                .checked_sub(CURSOR_BLINK_INTERVAL + CURSOR_BLINK_INTERVAL / 2)
                .unwrap();

            assert!(!render_app(&app, MIN_WIDTH, MIN_HEIGHT).contains(CURSOR));
        }
    }

    mod cursor_blink {
        use super::super::{CURSOR_BLINK_INTERVAL, is_blink_on};
        use std::time::Duration;

        #[test]
        fn starts_visible() {
            assert!(is_blink_on(Duration::ZERO));
        }

        #[test]
        fn alternates_every_interval() {
            assert!(!is_blink_on(CURSOR_BLINK_INTERVAL));
            assert!(is_blink_on(CURSOR_BLINK_INTERVAL * 2));
        }
    }

    mod delete_last_word {
        use super::super::delete_last_word;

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

    mod decode {
        use super::super::decode;

        #[test]
        fn decodes_single_element_letter() {
            let result = decode(".");
            assert_eq!(result, Some('E'));
        }

        #[test]
        fn decodes_multi_element_letter() {
            let result = decode(".-");
            assert_eq!(result, Some('A'));
        }

        #[test]
        fn decodes_number() {
            let result = decode("-----");
            assert_eq!(result, Some('0'));
        }

        #[test]
        fn decodes_punctuation() {
            let result = decode("--..--");
            assert_eq!(result, Some(','));
        }

        #[test]
        fn incomplete_sequence_returns_none() {
            let result = decode("--..-");
            assert_eq!(result, None);
        }

        #[test]
        fn unknown_sequence_returns_none() {
            let result = decode("......");
            assert_eq!(result, None);
        }

        #[test]
        fn empty_input_returns_none() {
            let result = decode("");
            assert_eq!(result, None);
        }

        #[test]
        fn invalid_symbols_return_none() {
            let result = decode("abc");
            assert_eq!(result, None);
        }

        #[test]
        fn decodes_word_separator() {
            let result = decode("/");
            assert_eq!(result, Some(' '));
        }
    }

    mod cli {
        use super::super::Args;
        use clap::Parser;

        #[test]
        fn uses_defaults_without_flags() {
            let args = Args::try_parse_from(["morsekit"]).expect("defaults should parse");

            assert_eq!(args.dah_threshold, 2);
            assert_eq!(args.letter_gap_threshold, 2);
            assert_eq!(args.word_gap_threshold, 5);
            assert!(!args.mute);
            assert_eq!(args.pitch, 600);
            assert_eq!(args.wpm, 12);
        }

        #[test]
        fn supplied_flags_override_defaults() {
            let args = Args::try_parse_from([
                "morsekit",
                "--dah-threshold",
                "3",
                "--letter-gap-threshold",
                "4",
                "--word-gap-threshold",
                "7",
                "--mute",
                "--pitch",
                "750",
                "--wpm",
                "20",
            ])
            .expect("valid flags should parse");

            assert_eq!(args.dah_threshold, 3);
            assert_eq!(args.letter_gap_threshold, 4);
            assert_eq!(args.word_gap_threshold, 7);
            assert!(args.mute);
            assert_eq!(args.pitch, 750);
            assert_eq!(args.wpm, 20);
        }

        #[test]
        fn accepts_short_flags() {
            let args = Args::try_parse_from(["morsekit", "-m", "-p", "750", "-w", "20"])
                .expect("short flags should parse");

            assert!(args.mute);
            assert_eq!(args.pitch, 750);
            assert_eq!(args.wpm, 20);
        }

        #[test]
        fn thresholds_accept_range_boundaries() {
            let maximum = (u64::MAX / 1_200).to_string();
            for flag in [
                "--dah-threshold",
                "--letter-gap-threshold",
                "--word-gap-threshold",
            ] {
                for value in ["1", maximum.as_str()] {
                    assert!(
                        Args::try_parse_from(["morsekit", flag, value]).is_ok(),
                        "{flag} should accept {value}"
                    );
                }
            }
        }

        #[test]
        fn thresholds_reject_values_outside_range() {
            let above_maximum = (u64::MAX / 1_200 + 1).to_string();
            for flag in [
                "--dah-threshold",
                "--letter-gap-threshold",
                "--word-gap-threshold",
            ] {
                for value in ["0", above_maximum.as_str()] {
                    assert!(
                        Args::try_parse_from(["morsekit", flag, value]).is_err(),
                        "{flag} should reject {value}"
                    );
                }
            }
        }

        #[test]
        fn wpm_accepts_range_boundaries() {
            for value in ["1", "50"] {
                let args = Args::try_parse_from(["morsekit", "--wpm", value])
                    .expect("WPM boundaries should parse");
                assert_eq!(args.wpm.to_string(), value);
            }
        }

        #[test]
        fn wpm_rejects_values_outside_range() {
            for value in ["0", "51"] {
                assert!(
                    Args::try_parse_from(["morsekit", "--wpm", value]).is_err(),
                    "WPM should reject {value}"
                );
            }
        }

        #[test]
        fn pitch_rejects_values_outside_range() {
            for value in ["0", "-10", "219", "881", "600.5", "nan", "inf"] {
                assert!(
                    Args::try_parse_from(["morsekit", "--pitch", value]).is_err(),
                    "pitch should reject {value}"
                );
            }
        }

        #[test]
        fn pitch_accepts_range_boundaries() {
            for (value, expected) in [("220", 220), ("880", 880)] {
                let args = Args::try_parse_from(["morsekit", "--pitch", value])
                    .unwrap_or_else(|error| panic!("pitch should accept {value}: {error}"));
                assert_eq!(args.pitch, expected);
            }
        }

        #[test]
        fn word_gap_smaller_threshold_than_letter_gap_threshold_is_rejected() {
            for flags in [
                ["--word-gap-threshold", "1", "--letter-gap-threshold", "3"],
                ["--word-gap-threshold", "1", "--wpm", "12"],
                ["--letter-gap-threshold", "6", "--wpm", "12"],
            ] {
                let args = Args::try_parse_from(["morsekit"].into_iter().chain(flags))
                    .expect("each flag is valid on its own");
                assert!(args.validate().is_err(), "{flags:?} should be rejected");
            }
        }

        #[test]
        fn word_gap_threshold_equal_to_or_larger_than_letter_gap_threshold_is_accepted() {
            for (word, letter) in ["5", "2", "3"].into_iter().zip(["2", "2", "3"]) {
                let args = Args::try_parse_from([
                    "morsekit",
                    "--word-gap-threshold",
                    word,
                    "--letter-gap-threshold",
                    letter,
                ])
                .expect("flags should parse");
                assert!(args.validate().is_ok(), "{word} and {letter} should pass");
            }
        }

        #[test]
        fn numeric_flags_reject_missing_or_invalid_values() {
            for flag in [
                "--dah-threshold",
                "--letter-gap-threshold",
                "--word-gap-threshold",
                "--wpm",
                "--pitch",
            ] {
                assert!(
                    Args::try_parse_from(["morsekit", flag]).is_err(),
                    "{flag} should require a value"
                );
                assert!(
                    Args::try_parse_from(["morsekit", flag, "abc"]).is_err(),
                    "{flag} should reject nonnumeric input"
                );
            }
        }

        #[test]
        fn argument_definitions_are_consistent() {
            use clap::CommandFactory;

            Args::command().debug_assert();
        }
    }
}
