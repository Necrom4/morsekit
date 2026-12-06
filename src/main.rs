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
const MORSE_PANEL_HEIGHT_PERCENT: u16 = 50;
const PANEL_PADDING: u16 = 1;

const TONE_AMPLITUDE: f32 = 0.20;

const MILLIS_PER_MINUTE: u64 = 60_000;
const DITS_PER_STANDARD_WORD: u64 = 50;
const MIN_WPM: u64 = 1;
const MAX_DIT_MILLIS: u64 = MILLIS_PER_MINUTE / (DITS_PER_STANDARD_WORD * MIN_WPM);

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
    #[arg(long, default_value_t = 2, value_parser = clap::value_parser!(u64).range(1..=u64::MAX / MAX_DIT_MILLIS))]
    dah_threshold: u64,
    /// Silence threshold, in dits, that ends a letter
    #[arg(long, default_value_t = 2, value_parser = clap::value_parser!(u64).range(1..=u64::MAX / MAX_DIT_MILLIS))]
    letter_gap_threshold: u64,
    /// Silence threshold, in dits, that creates a word gap
    #[arg(long, default_value_t = 5, value_parser = clap::value_parser!(u64).range(1..=u64::MAX / MAX_DIT_MILLIS))]
    word_gap_threshold: u64,
    /// Mute beep sound
    #[arg(short, long)]
    mute: bool,
    /// Tone frequency in Hz
    #[arg(short, long, default_value_t = 600, value_parser = clap::value_parser!(u16).range(220..=880))]
    pitch: u16,
    /// Morse speed in words per minute
    #[arg(short, long, default_value_t = 12, value_parser = clap::value_parser!(u64).range(MIN_WPM..=50))]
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
        let dit_ms = MILLIS_PER_MINUTE / (DITS_PER_STANDARD_WORD * args.wpm);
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

#[derive(Debug, Clone, Copy)]
enum Keying {
    Idle,
    Down { since: Instant },
    Waiting { since: Instant, letter_ended: bool },
}

struct App {
    timing: Timing,
    // TODO: add a text->morse mode (`Mode::TextToMorse`).
    pending_morse: String,
    morse: String,
    text: String,
    keying: Keying,
    // audio
    active_tone: Option<Player>,
    audio_device: Option<MixerDeviceSink>,
    pitch: f32,
    too_small: bool,
    copied_at: Option<Instant>,
    deleted_at: Option<Instant>,
    word_gap_at: Option<Instant>,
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
            keying: Keying::Idle,
            active_tone: None,
            audio_device,
            pitch,
            too_small: false,
            copied_at: None,
            deleted_at: None,
            word_gap_at: None,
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
        if let Keying::Waiting {
            since,
            letter_ended,
        } = self.keying
        {
            let gap = since.elapsed();
            if !letter_ended && gap >= self.timing.letter_gap_threshold {
                self.text.push(decode(&self.pending_morse));
                self.pending_morse.clear();
                self.morse.push(' ');
                self.keying = Keying::Waiting {
                    since,
                    letter_ended: true,
                };
            }
            if gap >= self.timing.word_gap_threshold {
                self.morse.push_str("/ ");
                self.text.push(' ');
                self.keying = Keying::Idle;
                self.word_gap_at = Some(Instant::now());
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
                KeyCode::Char(' ')
                    if !matches!(self.keying, Keying::Down { .. }) && !self.too_small =>
                {
                    self.deleted_at = None;
                    self.word_gap_at = None;
                    self.keying = Keying::Down {
                        since: Instant::now(),
                    };
                    if let Some(audio_device) = &self.audio_device {
                        let player = Player::connect_new(audio_device.mixer());
                        let source = SineWave::new(self.pitch).amplify(TONE_AMPLITUDE);
                        player.append(source);
                        self.active_tone = Some(player);
                    }
                }
                KeyCode::Backspace
                    if !matches!(self.keying, Keying::Down { .. }) && !self.too_small =>
                {
                    self.delete_last_word();
                    self.deleted_at = Some(Instant::now());
                    self.word_gap_at = None;
                    self.restart_cursor_blink();
                }
                KeyCode::Char('y') if key_event.modifiers.contains(KeyModifiers::CONTROL) => {
                    self.copy_text()
                }
                _ => {}
            },
            KeyEventKind::Release => match key_event.code {
                KeyCode::Char(' ') if let Keying::Down { since } = self.keying => {
                    let signal_ended_at = Instant::now();
                    if let Some(player) = self.active_tone.take() {
                        player.stop();
                    }
                    let duration = signal_ended_at - since;
                    let signal = if duration < self.timing.dah_threshold {
                        '.'
                    } else {
                        '-'
                    };
                    self.pending_morse.push(signal);
                    self.morse.push(signal);
                    self.keying = Keying::Waiting {
                        since: signal_ended_at,
                        letter_ended: false,
                    };
                    self.restart_cursor_blink();
                }
                _ => {}
            },
            _ => {}
        }
    }

    fn delete_last_word(&mut self) {
        delete_last_word(&mut self.morse, "/ ");
        delete_last_word(&mut self.text, " ");
        self.pending_morse.clear();
        self.keying = Keying::Idle;
    }

    fn displayed_text(&self) -> String {
        let mut text = self.text.clone();
        if !self.pending_morse.is_empty() {
            text.push(decode(&self.pending_morse));
        }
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
        matches!(self.keying, Keying::Down { .. })
            || is_blink_on(self.cursor_blink_started_at.elapsed())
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

        let layout = Layout::vertical([
            Constraint::Percentage(MORSE_PANEL_HEIGHT_PERCENT),
            Constraint::Fill(1),
        ]);
        let [top, bottom] = layout.areas(area);

        let title = Line::from(vec![" ".into(), " morsekit ".bold().on_red(), " ".into()]);
        let word_gap_visible = self
            .word_gap_at
            .is_some_and(|at| at.elapsed() < Duration::from_millis(250));
        let (fraction, label) = match self.keying {
            Keying::Idle if word_gap_visible => (1.0, " WORD "),
            Keying::Idle => (0.0, ""),
            Keying::Down { since } => {
                let fraction = progress(since.elapsed(), self.timing.dah_threshold);
                (fraction, if fraction >= 1.0 { " DAH " } else { " DIT " })
            }
            Keying::Waiting {
                since,
                letter_ended: false,
            } => (
                progress(since.elapsed(), self.timing.word_gap_threshold),
                "",
            ),
            Keying::Waiting {
                since,
                letter_ended: true,
            } => (
                progress(since.elapsed(), self.timing.word_gap_threshold),
                " LETTER ",
            ),
        };
        let filled = (fraction * 8.0) as usize;
        let pressing = matches!(self.keying, Keying::Down { .. });
        let left = if matches!(self.keying, Keying::Waiting { .. })
            || matches!(self.keying, Keying::Idle) && word_gap_visible
        {
            format!("{}{}", "░".repeat(8 - filled), "█".repeat(filled))
        } else {
            "░".repeat(8)
        };
        let right = if pressing {
            format!("{}{}", "█".repeat(filled), "░".repeat(8 - filled))
        } else {
            "░".repeat(8)
        };
        let deletion_elapsed = self
            .deleted_at
            .filter(|_| matches!(self.keying, Keying::Idle))
            .map(|at| at.elapsed())
            .filter(|elapsed| *elapsed < Duration::from_millis(250));
        let (left, right) = if let Some(elapsed) = deletion_elapsed {
            let filled = (progress(elapsed, Duration::from_millis(50)) * 8.0) as usize;
            (
                format!("{}{}", "░".repeat(8 - filled), "█".repeat(filled)).red(),
                format!("{}{}", "█".repeat(filled), "░".repeat(8 - filled)).red(),
            )
        } else {
            (left.cyan().dim(), right.cyan())
        };
        let left_label = if pressing { "" } else { label };
        let right_label = if pressing { label } else { "" };
        let meter = Line::from(vec![
            "─".into(),
            "─"
                .repeat(8 - left_label.len() + usize::from(!left_label.is_empty()))
                .into(),
            left_label.yellow().bold(),
            if left_label.is_empty() { " " } else { "" }.into(),
            left,
            "│".into(),
            right,
            if right_label.is_empty() { " " } else { "" }.into(),
            right_label.yellow().bold(),
            "─"
                .repeat(8 - right_label.len() + usize::from(!right_label.is_empty()))
                .into(),
            "─".into(),
        ]);
        let morse_title = Line::from(" MORSE ".bold());
        let block_top = Block::bordered()
            .title(morse_title.left_aligned())
            .title(title.centered())
            .title_bottom(meter.centered())
            .border_set(border::ROUNDED)
            .padding(Padding::uniform(PANEL_PADDING));
        let inner_top = block_top.inner(top);
        let mut morse = Line::from(self.morse.as_str());
        morse.push_span(CURSOR);
        let morse_lines = Paragraph::new(morse.clone())
            .wrap(Wrap { trim: true })
            .line_count(inner_top.width);
        let morse_scroll = bottom_scroll(morse_lines, inner_top.height);
        morse = Line::from(self.morse.as_str());
        if self.cursor_visible() {
            morse.push_span(CURSOR);
        }
        Paragraph::new(morse)
            .left_aligned()
            .wrap(Wrap { trim: true })
            .scroll((morse_scroll, 0))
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
            .padding(Padding::uniform(PANEL_PADDING));
        let inner_bottom = block_bottom.inner(bottom);
        let text = self.displayed_text();
        let text_lines = Paragraph::new(text.as_str())
            .wrap(Wrap { trim: true })
            .line_count(inner_bottom.width);
        Paragraph::new(text)
            .left_aligned()
            .wrap(Wrap { trim: true })
            .scroll((bottom_scroll(text_lines, inner_bottom.height), 0))
            .block(block_bottom)
            .render(bottom, buf);
    }
}

fn progress(elapsed: Duration, threshold: Duration) -> f64 {
    if threshold.is_zero() {
        1.0
    } else {
        (elapsed.as_secs_f64() / threshold.as_secs_f64()).min(1.0)
    }
}

fn bottom_scroll(lines: usize, height: u16) -> u16 {
    lines
        .saturating_sub(usize::from(height))
        .min(u16::MAX as usize) as u16
}

fn decode(morse: &str) -> char {
    MORSE_TABLE.get(morse).copied().unwrap_or('_')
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
    mod keying {
        use super::super::{App, Keying, Timing};
        use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
        use std::time::{Duration, Instant};

        fn app() -> App {
            App::new(
                Timing {
                    dah_threshold: Duration::from_secs(1),
                    letter_gap_threshold: Duration::from_secs(2),
                    word_gap_threshold: Duration::from_secs(5),
                },
                None,
                600.0,
            )
        }

        fn key(app: &mut App, code: KeyCode, kind: KeyEventKind) {
            app.handle_key_event(KeyEvent::new_with_kind(code, KeyModifiers::NONE, kind));
        }

        #[test]
        fn press_release_and_gaps_transition_once() {
            let mut app = app();
            key(&mut app, KeyCode::Char(' '), KeyEventKind::Release);
            assert!(matches!(app.keying, Keying::Idle));
            key(&mut app, KeyCode::Char(' '), KeyEventKind::Press);
            let Keying::Down { since } = app.keying else {
                panic!("key should be down")
            };
            key(&mut app, KeyCode::Char(' '), KeyEventKind::Press);
            assert!(matches!(app.keying, Keying::Down { since: s } if s == since));
            key(&mut app, KeyCode::Char(' '), KeyEventKind::Release);
            assert_eq!(app.pending_morse, ".");
            app.keying = Keying::Waiting {
                since: Instant::now() - Duration::from_secs(3),
                letter_ended: false,
            };
            app.tick();
            app.tick();
            assert_eq!(app.text, "E");
            assert_eq!(app.morse, ". ");
            app.keying = Keying::Waiting {
                since: Instant::now() - Duration::from_secs(6),
                letter_ended: true,
            };
            app.tick();
            app.tick();
            assert!(matches!(app.keying, Keying::Idle));
            assert_eq!(app.text, "E ");
            assert_eq!(app.morse, ". / ");
        }

        #[test]
        fn word_gap_can_end_letter_and_word_in_one_tick() {
            let mut app = app();
            app.pending_morse.push('-');
            app.morse.push('-');
            app.keying = Keying::Waiting {
                since: Instant::now() - Duration::from_secs(6),
                letter_ended: false,
            };
            app.tick();
            assert_eq!(app.text, "T ");
            assert_eq!(app.morse, "- / ");
            assert!(matches!(app.keying, Keying::Idle));
        }

        #[test]
        fn deletion_resets_waiting_but_is_ignored_while_down() {
            let mut app = app();
            app.morse.push('.');
            app.pending_morse.push('.');
            app.keying = Keying::Waiting {
                since: Instant::now(),
                letter_ended: false,
            };
            key(&mut app, KeyCode::Backspace, KeyEventKind::Press);
            assert!(matches!(app.keying, Keying::Idle));
            assert!(app.morse.is_empty());
            key(&mut app, KeyCode::Char(' '), KeyEventKind::Press);
            key(&mut app, KeyCode::Backspace, KeyEventKind::Press);
            assert!(matches!(app.keying, Keying::Down { .. }));
        }
    }

    mod layout {
        use super::super::{
            App, Args, COPIED_MESSAGE_DURATION, CURSOR, CURSOR_BLINK_INTERVAL, Keying, MIN_HEIGHT,
            MIN_WIDTH, Timing, is_too_small, progress,
        };
        use clap::Parser;
        use ratatui::{buffer::Buffer, layout::Rect, widgets::Widget};
        use std::time::{Duration, Instant};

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
        fn idle_keying_shows_empty_meter() {
            assert!(
                render_text(MIN_WIDTH, MIN_HEIGHT)
                    .contains("───────── ░░░░░░░░│░░░░░░░░ ─────────")
            );
        }

        #[test]
        fn meter_shows_letter_and_word_gap_progress() {
            let mut app = app();
            app.timing.letter_gap_threshold = Duration::from_secs(10);
            app.timing.word_gap_threshold = Duration::from_secs(30);
            app.keying = Keying::Waiting {
                since: Instant::now() - Duration::from_secs(5),
                letter_ended: false,
            };
            let within_letter = render_app(&app, MIN_WIDTH, MIN_HEIGHT);
            assert!(within_letter.contains("───────── ░░░░░░░█│░░░░░░░░"));
            assert!(!within_letter.contains("LETTER"));
            assert!(!within_letter.contains("WORD"));

            app.keying = Keying::Waiting {
                since: Instant::now() - Duration::from_secs(20),
                letter_ended: true,
            };
            let letter = render_app(&app, MIN_WIDTH, MIN_HEIGHT);
            assert!(letter.contains("LETTER ░░░█████│░░░░░░░░"));

            app.keying = Keying::Waiting {
                since: Instant::now() - Duration::from_secs(31),
                letter_ended: true,
            };
            app.tick();
            let word = render_app(&app, MIN_WIDTH, MIN_HEIGHT);
            assert!(word.contains("WORD ████████│░░░░░░░░"));
            app.word_gap_at = Some(Instant::now() - Duration::from_secs(1));
            assert!(!render_app(&app, MIN_WIDTH, MIN_HEIGHT).contains("WORD"));
        }

        #[test]
        fn meter_grows_right_during_key_press() {
            let mut app = app();
            app.timing.dah_threshold = Duration::from_secs(10);
            app.keying = Keying::Down {
                since: Instant::now() - Duration::from_secs(5),
            };
            let rendered = render_app(&app, MIN_WIDTH, MIN_HEIGHT);
            assert!(rendered.contains("░░░░░░░░│████░░░░ DIT"));
            assert!(rendered.contains("───────── ░░░░░░░░"));
        }

        #[test]
        fn deleting_flashes_the_meter_red() {
            use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
            use ratatui::style::Color;

            let mut app = app();
            app.handle_key_event(KeyEvent::new(KeyCode::Backspace, KeyModifiers::NONE));
            app.deleted_at = Some(Instant::now() - Duration::from_millis(150));
            let area = Rect::new(0, 0, MIN_WIDTH, MIN_HEIGHT);
            let mut buffer = Buffer::empty(area);
            app.render(area, &mut buffer);
            let meter: Vec<_> = buffer
                .content()
                .iter()
                .filter(|cell| cell.symbol() == "█" && cell.fg == Color::Red)
                .collect();
            assert_eq!(meter.len(), 16);
            assert!(meter.iter().all(|cell| cell.fg == Color::Red));
        }

        #[test]
        fn meter_progress_is_bounded_and_handles_equal_gap_thresholds() {
            assert_eq!(
                progress(Duration::from_secs(2), Duration::from_secs(1)),
                1.0
            );
            assert_eq!(progress(Duration::ZERO, Duration::ZERO), 1.0);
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

        #[test]
        fn overflowing_panels_show_the_latest_wrapped_lines() {
            let mut app = app();
            app.morse = format!("{} -", ".".repeat(usize::from(MIN_WIDTH) - 4));
            app.text = format!("{} END", "A".repeat(usize::from(MIN_WIDTH) - 4));

            let rows = render_rows(&app, MIN_WIDTH, MIN_HEIGHT);
            assert!(rows[2].contains(&format!("-{CURSOR}")));
            assert!(rows[7].contains("END"));
            assert!(!rows[2].contains('.'));
            assert!(!rows[7].contains('A'));
        }

        #[test]
        fn scroll_updates_after_resize_and_deletion() {
            let mut app = app();
            app.morse = format!("{} / --------", ".".repeat(usize::from(MIN_WIDTH) - 9));
            app.text = format!("{} ENDWORD", "A".repeat(usize::from(MIN_WIDTH) - 9));

            let taller = render_rows(&app, MIN_WIDTH, MIN_HEIGHT * 2);
            assert!(taller.iter().any(|row| row.contains("AAAA")));
            assert!(taller.iter().any(|row| row.contains("END")));

            app.delete_last_word();
            let rows = render_rows(&app, MIN_WIDTH, MIN_HEIGHT);
            assert!(rows[2].contains('.'));
            assert!(rows[7].contains('A'));
            assert!(!rows.iter().any(|row| row.contains("END")));
        }

        #[test]
        fn blinking_cursor_does_not_change_scroll_position() {
            let mut app = app();
            app.morse = ".".repeat(usize::from(MIN_WIDTH) - 4);
            let visible = render_rows(&app, MIN_WIDTH, MIN_HEIGHT);
            app.cursor_blink_started_at = Instant::now()
                .checked_sub(CURSOR_BLINK_INTERVAL + CURSOR_BLINK_INTERVAL / 2)
                .unwrap();
            let hidden = render_rows(&app, MIN_WIDTH, MIN_HEIGHT);

            assert!(visible[2].contains(CURSOR));
            assert!(!hidden[2].contains('.'));
            assert!(!hidden[2].contains(CURSOR));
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
            assert_eq!(result, 'E');
        }

        #[test]
        fn decodes_multi_element_letter() {
            let result = decode(".-");
            assert_eq!(result, 'A');
        }

        #[test]
        fn decodes_number() {
            let result = decode("-----");
            assert_eq!(result, '0');
        }

        #[test]
        fn decodes_punctuation() {
            let result = decode("--..--");
            assert_eq!(result, ',');
        }

        #[test]
        fn incomplete_sequence_returns_placeholder() {
            let result = decode("--..-");
            assert_eq!(result, '_');
        }

        #[test]
        fn unknown_sequence_returns_placeholder() {
            let result = decode("......");
            assert_eq!(result, '_');
        }

        #[test]
        fn empty_input_returns_placeholder() {
            let result = decode("");
            assert_eq!(result, '_');
        }

        #[test]
        fn invalid_symbols_return_placeholder() {
            let result = decode("abc");
            assert_eq!(result, '_');
        }

        #[test]
        fn decodes_word_separator() {
            let result = decode("/");
            assert_eq!(result, ' ');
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
