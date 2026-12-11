mod input;
mod text_layout;
mod translation;

use clap::{CommandFactory, Parser, ValueEnum, error::ErrorKind};
use input::{InputState, Keying, TextEdit};
use ratatui::{
    DefaultTerminal, Frame,
    buffer::Buffer,
    crossterm::{
        clipboard::CopyToClipboard,
        event::{
            DisableBracketedPaste, EnableBracketedPaste, Event, KeyCode, KeyEvent, KeyEventKind,
            KeyModifiers, KeyboardEnhancementFlags, PopKeyboardEnhancementFlags,
            PushKeyboardEnhancementFlags, poll, read,
        },
        execute,
        terminal::supports_keyboard_enhancement,
    },
    layout::{Constraint, Layout, Rect},
    style::{Modifier, Stylize},
    symbols::border,
    text::{Line, Span, Text},
    widgets::{Block, Padding, Paragraph, Widget, Wrap},
};
use rodio::{DeviceSinkBuilder, MixerDeviceSink, Player, Source, source::SineWave};
use std::{
    io,
    time::{Duration, Instant},
};
use text_layout::TextLayout;
use translation::{decode_morse, encode_text};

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

#[derive(ValueEnum, Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Mode {
    /// Key Morse code and translate it to text
    #[default]
    #[value(name = "morse", alias = "morse-to-text")]
    MorseToText,
    /// Type text and translate it to Morse code
    #[value(name = "text", alias = "text-to-morse")]
    TextToMorse,
}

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
    /// Initial TUI translation mode
    #[arg(long, value_enum, default_value_t = Mode::MorseToText)]
    mode: Mode,
    /// Encode text to Morse code and exit
    #[arg(short, long, value_name = "TEXT", conflicts_with = "decode")]
    encode: Option<String>,
    /// Decode Morse code to text and exit
    #[arg(short, long, value_name = "MORSE", conflicts_with = "encode")]
    decode: Option<String>,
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

struct BracketedPasteGuard {
    enabled: bool,
}

impl BracketedPasteGuard {
    fn enable() -> io::Result<Self> {
        execute!(io::stdout(), EnableBracketedPaste)?;
        Ok(Self { enabled: true })
    }
}

impl Drop for BracketedPasteGuard {
    fn drop(&mut self) {
        if self.enabled {
            let _ = execute!(io::stdout(), DisableBracketedPaste);
        }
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
    dit: Duration,
    dah_threshold: Duration,
    letter_gap_threshold: Duration,
    word_gap_threshold: Duration,
}

impl Timing {
    fn from_args(args: &Args) -> Self {
        // Following https://morsecode.world/international/timing.
        let dit_ms = MILLIS_PER_MINUTE / (DITS_PER_STANDARD_WORD * args.wpm);
        Self {
            dit: Duration::from_millis(dit_ms),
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PlaybackStep {
    Dit,
    Dah,
    ElementGap,
    LetterGap,
    WordGap,
}

impl PlaybackStep {
    fn duration(self, dit: Duration) -> Duration {
        match self {
            Self::Dit | Self::ElementGap => dit,
            Self::Dah | Self::LetterGap => dit * 3,
            Self::WordGap => dit * 7,
        }
    }

    fn is_tone(self) -> bool {
        matches!(self, Self::Dit | Self::Dah)
    }

    fn label(self) -> &'static str {
        match self {
            Self::Dit => " DIT ",
            Self::Dah => " DAH ",
            Self::ElementGap => "",
            Self::LetterGap => " LETTER ",
            Self::WordGap => " WORD ",
        }
    }
}

struct Playback {
    steps: Vec<PlaybackStep>,
    index: usize,
    step_started_at: Instant,
}

impl Playback {
    fn current_step(&self) -> PlaybackStep {
        self.steps[self.index]
    }

    fn advance(&mut self) -> Option<PlaybackStep> {
        let next = *self.steps.get(self.index + 1)?;
        self.index += 1;
        self.step_started_at = Instant::now();
        Some(next)
    }
}

struct App {
    timing: Timing,
    input: InputState,
    supports_morse_keying: bool,
    playback: Option<Playback>,
    // audio
    active_tone: Option<Player>,
    audio_device: Option<MixerDeviceSink>,
    pitch: f32,
    too_small: bool,
    copied_at: Option<Instant>,
    deleted_at: Option<Instant>,
    word_gap_at: Option<Instant>,
    cursor_blink_started_at: Instant,
    text_width: u16,
    text_viewport: usize,
    exit: bool,
}

impl App {
    fn new(
        mode: Mode,
        supports_morse_keying: bool,
        timing: Timing,
        audio_device: Option<MixerDeviceSink>,
        pitch: f32,
    ) -> Self {
        Self {
            timing,
            input: InputState::new(mode),
            supports_morse_keying,
            playback: None,
            active_tone: None,
            audio_device,
            pitch,
            too_small: false,
            copied_at: None,
            deleted_at: None,
            word_gap_at: None,
            cursor_blink_started_at: Instant::now(),
            text_width: MIN_WIDTH.saturating_sub(4),
            text_viewport: 0,
            exit: false,
        }
    }

    fn run(&mut self, terminal: &mut DefaultTerminal) -> io::Result<()> {
        while !self.exit {
            let size = terminal.size()?;
            self.too_small = is_too_small(size.width, size.height);
            self.update_text_viewport(size.width, size.height);
            terminal.draw(|frame| self.draw(frame))?;
            self.handle_events()?;
            self.tick();
        }
        Ok(())
    }

    fn draw(&self, frame: &mut Frame) {
        frame.render_widget(self, frame.area());
    }

    fn update_text_viewport(&mut self, width: u16, height: u16) {
        let [top, _] = Layout::vertical([
            Constraint::Percentage(MORSE_PANEL_HEIGHT_PERCENT),
            Constraint::Fill(1),
        ])
        .areas(Rect::new(0, 0, width, height));
        self.text_width = top.width.saturating_sub(4).max(1);
        let visible_height = usize::from(top.height.saturating_sub(4));
        if let InputState::Typing(input) = &self.input {
            let layout = TextLayout::new(input.text(), self.text_width);
            let (row, _) = layout.position(input.cursor());
            if row < self.text_viewport {
                self.text_viewport = row;
            } else if visible_height > 0 && row >= self.text_viewport + visible_height {
                self.text_viewport = row + 1 - visible_height;
            }
        } else {
            self.text_viewport = 0;
        }
    }

    fn handle_events(&mut self) -> io::Result<()> {
        if poll(POLL_INTERVAL)? {
            match read()? {
                Event::Key(key_event) => self.handle_key_event(key_event),
                Event::Paste(pasted) => self.handle_paste(&pasted),
                _ => {}
            }
        }
        Ok(())
    }

    fn handle_paste(&mut self, pasted: &str) {
        if self.too_small || matches!(self.input.keying(), Keying::Down { .. }) {
            return;
        }
        match &mut self.input {
            InputState::Keying(input) => {
                if input.paste(pasted) {
                    self.stop_tone();
                    self.word_gap_at = None;
                    self.deleted_at = None;
                    self.restart_cursor_blink();
                }
            }
            InputState::Typing(_) => self.edit_text(TextEdit::Paste(pasted)),
        }
    }

    fn start_tone(&mut self) {
        if self.active_tone.is_some() {
            return;
        }
        if let Some(audio_device) = &self.audio_device {
            let player = Player::connect_new(audio_device.mixer());
            let source = SineWave::new(self.pitch).amplify(TONE_AMPLITUDE);
            player.append(source);
            self.active_tone = Some(player);
        }
    }

    fn stop_tone(&mut self) {
        if let Some(player) = self.active_tone.take() {
            player.stop();
        }
    }

    fn toggle_playback(&mut self) {
        if self.playback.is_some() {
            self.stop_playback();
            return;
        }
        let InputState::Typing(input) = &self.input else {
            return;
        };
        let steps = playback_steps(input.morse());
        if steps.is_empty() {
            return;
        }
        if steps[0].is_tone() {
            self.start_tone();
        }
        self.playback = Some(Playback {
            steps,
            index: 0,
            step_started_at: Instant::now(),
        });
    }

    fn stop_playback(&mut self) {
        self.playback = None;
        self.stop_tone();
    }

    fn toggle_mode(&mut self) {
        if !self.supports_morse_keying || matches!(self.input.keying(), Keying::Down { .. }) {
            return;
        }
        self.stop_playback();
        self.input.toggle();
        self.word_gap_at = None;
        self.deleted_at = None;
        self.restart_cursor_blink();
    }

    fn tick(&mut self) {
        if let InputState::Keying(input) = &mut self.input {
            if input.tick(self.timing) {
                self.word_gap_at = Some(Instant::now());
            }
        } else if let Some(playback) = &mut self.playback
            && playback.step_started_at.elapsed()
                >= playback.current_step().duration(self.timing.dit)
        {
            match playback.advance() {
                Some(step) if step.is_tone() => self.start_tone(),
                Some(_) => self.stop_tone(),
                None => self.stop_playback(),
            }
        }
    }

    fn handle_key_event(&mut self, key_event: KeyEvent) {
        if key_event.kind == KeyEventKind::Press {
            match key_event.code {
                KeyCode::Esc => {
                    self.exit();
                    return;
                }
                KeyCode::Char('c') if key_event.modifiers.contains(KeyModifiers::CONTROL) => {
                    self.exit();
                    return;
                }
                KeyCode::Char('y') if key_event.modifiers.contains(KeyModifiers::CONTROL) => {
                    self.copy_output();
                    return;
                }
                KeyCode::Tab if !self.too_small => {
                    self.toggle_mode();
                    return;
                }
                _ => {}
            }
        }

        match self.input.mode() {
            Mode::MorseToText => self.handle_morse_to_text_key(key_event),
            Mode::TextToMorse => self.handle_text_to_morse_key(key_event),
        }
    }

    fn handle_morse_to_text_key(&mut self, key_event: KeyEvent) {
        let keying_down = matches!(self.input.keying(), Keying::Down { .. });
        let InputState::Keying(input) = &mut self.input else {
            return;
        };
        match (key_event.kind, key_event.code) {
            (KeyEventKind::Release, KeyCode::Char(' ')) => {
                if input.release(self.timing) {
                    self.stop_tone();
                    self.restart_cursor_blink();
                }
            }
            (KeyEventKind::Press, code) if !keying_down && !self.too_small => match code {
                KeyCode::Char(' ') => {
                    input.press();
                    self.deleted_at = None;
                    self.word_gap_at = None;
                    self.start_tone();
                }
                KeyCode::Backspace => {
                    input.delete_word();
                    self.deleted_at = Some(Instant::now());
                    self.word_gap_at = None;
                    self.restart_cursor_blink();
                }
                KeyCode::Char('u') if key_event.modifiers.contains(KeyModifiers::CONTROL) => {
                    input.clear();
                    self.stop_playback();
                    self.word_gap_at = None;
                    self.deleted_at = Some(Instant::now());
                    self.restart_cursor_blink();
                }
                _ => {}
            },
            _ => {}
        }
    }

    fn handle_text_to_morse_key(&mut self, key_event: KeyEvent) {
        if self.too_small || key_event.kind == KeyEventKind::Release {
            return;
        }
        let press = key_event.kind == KeyEventKind::Press;
        let control = key_event.modifiers.contains(KeyModifiers::CONTROL);
        match key_event.code {
            KeyCode::Enter => self.edit_text(TextEdit::Insert('\n')),
            KeyCode::Char('p') if press && control => self.toggle_playback(),
            KeyCode::Char('w') if press && control => self.edit_text(TextEdit::DeleteWord),
            KeyCode::Char('u') if press && control => self.edit_text(TextEdit::Clear),
            KeyCode::Backspace => self.edit_text(TextEdit::Backspace),
            KeyCode::Delete => self.edit_text(TextEdit::Delete),
            KeyCode::Left | KeyCode::Right | KeyCode::Up | KeyCode::Down => {
                if let InputState::Typing(input) = &mut self.input {
                    match key_event.code {
                        KeyCode::Left => input.move_horizontal(false),
                        KeyCode::Right => input.move_horizontal(true),
                        KeyCode::Up => input.move_vertical(false, self.text_width),
                        KeyCode::Down => input.move_vertical(true, self.text_width),
                        _ => unreachable!(),
                    }
                    self.restart_cursor_blink();
                }
            }
            KeyCode::Char(ch)
                if !key_event
                    .modifiers
                    .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
            {
                self.edit_text(TextEdit::Insert(ch));
            }
            _ => {}
        }
    }

    fn edit_text(&mut self, edit: TextEdit<'_>) {
        let InputState::Typing(input) = &mut self.input else {
            return;
        };
        let flash_deletion = matches!(edit, TextEdit::DeleteWord | TextEdit::Clear);
        if !input.edit(edit) {
            return;
        }
        self.stop_playback();
        self.deleted_at = flash_deletion.then(Instant::now);
        self.restart_cursor_blink();
    }

    fn output_for_copy(&self) -> String {
        match &self.input {
            InputState::Keying(_) => self.input.text().trim().to_string(),
            InputState::Typing(input) => input
                .morse()
                .trim_end_matches([' ', '/'])
                .trim()
                .to_string(),
        }
    }

    fn copy_output(&mut self) {
        let output = self.output_for_copy();
        if !output.is_empty()
            && execute!(io::stdout(), CopyToClipboard::to_clipboard_from(&output)).is_ok()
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

    // Solid while the key is held or playback is active, so the cursor stays steady.
    fn cursor_visible(&self) -> bool {
        matches!(self.input.keying(), Keying::Down { .. })
            || self.playback.is_some()
            || is_blink_on(self.cursor_blink_started_at.elapsed())
    }

    fn exit(&mut self) {
        self.stop_playback();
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
        let mode = self.input.mode();
        let keying = self.input.keying();
        let (fraction, label, pressing, waiting) = match mode {
            Mode::MorseToText => {
                let word_gap_visible = self
                    .word_gap_at
                    .is_some_and(|at| at.elapsed() < Duration::from_millis(250));
                let (fraction, label) = match keying {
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
                let pressing = matches!(keying, Keying::Down { .. });
                let waiting = matches!(keying, Keying::Waiting { .. })
                    || matches!(keying, Keying::Idle) && word_gap_visible;
                (fraction, label, pressing, waiting)
            }
            Mode::TextToMorse => match &self.playback {
                Some(playback) => {
                    let step = playback.current_step();
                    let fraction = progress(
                        playback.step_started_at.elapsed(),
                        step.duration(self.timing.dit),
                    );
                    (fraction, step.label(), step.is_tone(), !step.is_tone())
                }
                None => (0.0, "", false, false),
            },
        };
        let filled = (fraction * 8.0) as usize;
        let left = if waiting {
            format!("{}{}", "░".repeat(8 - filled), "█".repeat(filled))
        } else {
            "░".repeat(8)
        };
        let right = if pressing {
            format!("{}{}", "█".repeat(filled), "░".repeat(8 - filled))
        } else {
            "░".repeat(8)
        };
        let idle_for_deletion = match mode {
            Mode::MorseToText => matches!(keying, Keying::Idle),
            Mode::TextToMorse => self.playback.is_none(),
        };
        let deletion_elapsed = self
            .deleted_at
            .filter(|_| idle_for_deletion)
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

        let (top_label, bottom_label) = match mode {
            Mode::MorseToText => ("MORSE", "TEXT"),
            Mode::TextToMorse => ("TEXT", "MORSE"),
        };

        let block_top = Block::bordered()
            .title(Line::from(vec!["─┐".into(), top_label.bold(), "┌─".into()]).left_aligned())
            .title(title.centered())
            .title_bottom(meter.centered())
            .border_set(border::ROUNDED)
            .padding(Padding::uniform(PANEL_PADDING));
        let inner_top = block_top.inner(top);
        let text = self.input.text();
        let morse = self.input.morse();
        let (top_content, bottom_content) = match mode {
            Mode::MorseToText => (morse, text.as_ref()),
            Mode::TextToMorse => (text.as_ref(), morse),
        };
        if let InputState::Typing(input) = &self.input {
            let layout = TextLayout::new(input.text(), inner_top.width);
            let lines = layout.lines().map(Line::from).collect::<Vec<_>>();
            let (row, column) = layout.position(input.cursor());
            Paragraph::new(lines)
                .scroll((self.text_viewport.min(u16::MAX as usize) as u16, 0))
                .block(block_top)
                .render(top, buf);
            if self.cursor_visible()
                && row >= self.text_viewport
                && row - self.text_viewport < usize::from(inner_top.height)
                && inner_top.width > 0
            {
                let column = column.min(usize::from(inner_top.width) - 1);
                let cell = &mut buf[(
                    inner_top.x + column as u16,
                    inner_top.y + (row - self.text_viewport) as u16,
                )];
                if cell.symbol() == " " {
                    cell.set_symbol(CURSOR);
                } else {
                    cell.set_style(ratatui::style::Style::new().add_modifier(Modifier::REVERSED));
                }
            }
        } else {
            let with_cursor = format!("{top_content}{CURSOR}");
            let top_lines = Paragraph::new(Text::from(with_cursor.as_str()))
                .wrap(Wrap { trim: true })
                .line_count(inner_top.width);
            let top_scroll = bottom_scroll(top_lines, inner_top.height);
            let displayed = if self.cursor_visible() {
                with_cursor.as_str()
            } else {
                top_content
            };
            Paragraph::new(Text::from(displayed))
                .left_aligned()
                .wrap(Wrap { trim: true })
                .scroll((top_scroll, 0))
                .block(block_top)
                .render(top, buf);
        }

        let instructions = if self.recently_copied() {
            Line::from(" Copied to clipboard ".green().bold())
        } else {
            key_hints(mode, self.playback.is_some(), self.supports_morse_keying)
        };
        let block_bottom = Block::bordered()
            .title(Line::from(vec!["─┐".into(), bottom_label.bold(), "┌─".into()]).left_aligned())
            .title_bottom(instructions.centered())
            .border_set(border::ROUNDED)
            .padding(Padding::uniform(PANEL_PADDING));
        let inner_bottom = block_bottom.inner(bottom);
        let bottom_lines = Paragraph::new(bottom_content)
            .wrap(Wrap { trim: true })
            .line_count(inner_bottom.width);
        Paragraph::new(bottom_content)
            .left_aligned()
            .wrap(Wrap { trim: true })
            .scroll((bottom_scroll(bottom_lines, inner_bottom.height), 0))
            .block(block_bottom)
            .render(bottom, buf);
    }
}

fn push_hint(spans: &mut Vec<Span<'static>>, key: Span<'static>, description: &'static str) {
    spans.push(if spans.is_empty() { " " } else { " | " }.into());
    spans.push(key);
    spans.push(" ".into());
    spans.push(description.into());
}

fn key_hints(mode: Mode, playing: bool, supports_morse_keying: bool) -> Line<'static> {
    let mut spans = Vec::new();

    if mode == Mode::MorseToText {
        push_hint(&mut spans, "Space".blue().bold(), "to sign");
        push_hint(&mut spans, "Backspace".yellow().bold(), "to delete a word");
    }
    if mode == Mode::TextToMorse && !playing {
        push_hint(&mut spans, "Type".blue().bold(), "text");
    }
    if mode == Mode::TextToMorse {
        push_hint(
            &mut spans,
            "Ctrl-P".magenta().bold(),
            if playing { "to stop" } else { "to play" },
        );
    }
    if supports_morse_keying {
        push_hint(&mut spans, "Tab".cyan().bold(), "to switch mode");
    }
    if mode == Mode::MorseToText || !playing {
        push_hint(&mut spans, "Ctrl-Y".green().bold(), "to copy");
    }
    push_hint(&mut spans, "Esc".red().bold(), "to quit");
    spans.push(" ".into());
    Line::from(spans)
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

fn playback_steps(morse: &str) -> Vec<PlaybackStep> {
    let mut steps = Vec::new();
    let mut pending_word_gap = false;

    let playback_morse = morse.replace('\n', " / ");
    for token in playback_morse.split_whitespace() {
        if token == "/" {
            if !steps.is_empty() {
                pending_word_gap = true;
            }
            continue;
        }

        let mut letter_steps = Vec::new();
        for ch in token.chars() {
            let step = match ch {
                '.' => PlaybackStep::Dit,
                '-' => PlaybackStep::Dah,
                _ => continue,
            };
            if !letter_steps.is_empty() {
                letter_steps.push(PlaybackStep::ElementGap);
            }
            letter_steps.push(step);
        }

        if letter_steps.is_empty() {
            continue;
        }

        if !steps.is_empty() {
            if pending_word_gap {
                steps.push(PlaybackStep::WordGap);
            } else {
                steps.push(PlaybackStep::LetterGap);
            }
        }
        pending_word_gap = false;
        steps.extend(letter_steps);
    }

    steps
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args = Args::parse();
    if let Err(error) = args.validate() {
        error.exit();
    }

    if let Some(text) = &args.encode {
        println!("{}", encode_text(text.trim()));
        return Ok(());
    }
    if let Some(morse) = &args.decode {
        println!("{}", decode_morse(morse));
        return Ok(());
    }

    let keyboard_enhanced = supports_keyboard_enhancement()?;
    if !keyboard_enhanced && args.mode == Mode::MorseToText {
        eprintln!("error: this terminal does not support the Kitty keyboard protocol");
        eprintln!("  your terminal won't pick up `KeyEventKind::Release`");
        eprintln!(
            "  help: consider using one of the listed terminals, see https://sw.kovidgoyal.net/kitty/keyboard-protocol/"
        );
        eprintln!("  help: or run with `--mode text` / `--encode` for text-to-Morse translation");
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
        let _paste_guard = BracketedPasteGuard::enable()?;
        let _keyboard_guard = if keyboard_enhanced {
            Some(KeyboardEnhancementGuard::enable()?)
        } else {
            None
        };
        App::new(
            args.mode,
            keyboard_enhanced,
            timing,
            audio_device,
            f32::from(args.pitch),
        )
        .run(terminal)
    })?;

    Ok(())
}

#[cfg(test)]
mod tests {
    mod key_hints {
        use super::super::{Mode, key_hints};

        fn text(mode: Mode, playing: bool, supports_morse_keying: bool) -> String {
            key_hints(mode, playing, supports_morse_keying)
                .spans
                .iter()
                .map(|span| span.content.as_ref())
                .collect()
        }

        #[test]
        fn hints_follow_mode_playback_and_terminal_support() {
            assert_eq!(
                text(Mode::MorseToText, false, true),
                " Space to sign | Backspace to delete a word | Tab to switch mode | Ctrl-Y to copy | Esc to quit "
            );
            assert_eq!(
                text(Mode::TextToMorse, false, true),
                " Type text | Ctrl-P to play | Tab to switch mode | Ctrl-Y to copy | Esc to quit "
            );
            assert_eq!(
                text(Mode::TextToMorse, true, true),
                " Ctrl-P to stop | Tab to switch mode | Esc to quit "
            );
            assert_eq!(
                text(Mode::TextToMorse, false, false),
                " Type text | Ctrl-P to play | Ctrl-Y to copy | Esc to quit "
            );
            assert_eq!(
                text(Mode::TextToMorse, true, false),
                " Ctrl-P to stop | Esc to quit "
            );
        }
    }

    mod keying {
        use super::super::{App, InputState, Keying, Mode, Timing};
        use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
        use std::time::{Duration, Instant};

        fn app() -> App {
            App::new(
                Mode::MorseToText,
                true,
                Timing {
                    dit: Duration::from_millis(500),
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
            assert!(matches!(app.input.keying(), Keying::Idle));
            key(&mut app, KeyCode::Char(' '), KeyEventKind::Press);
            let Keying::Down { since } = app.input.keying() else {
                panic!("key should be down")
            };
            key(&mut app, KeyCode::Char(' '), KeyEventKind::Press);
            assert!(matches!(app.input.keying(), Keying::Down { since: s } if s == since));
            key(&mut app, KeyCode::Char(' '), KeyEventKind::Release);
            assert_eq!(app.input.pending(), ".");
            app.input.set_keying(Keying::Waiting {
                since: Instant::now() - Duration::from_secs(3),
                letter_ended: false,
            });
            app.tick();
            app.tick();
            assert_eq!(app.input.text(), "E");
            assert_eq!(app.input.morse(), ". ");
            app.input.set_keying(Keying::Waiting {
                since: Instant::now() - Duration::from_secs(6),
                letter_ended: true,
            });
            app.tick();
            app.tick();
            assert!(matches!(app.input.keying(), Keying::Idle));
            assert_eq!(app.input.text(), "E ");
            assert_eq!(app.input.morse(), ". / ");
        }

        #[test]
        fn word_gap_can_end_letter_and_word_in_one_tick() {
            let mut app = app();
            app.input = InputState::morse_fixture(
                "",
                "-",
                Keying::Waiting {
                    since: Instant::now() - Duration::from_secs(6),
                    letter_ended: false,
                },
            );
            app.tick();
            assert_eq!(app.input.text(), "T ");
            assert_eq!(app.input.morse(), "- / ");
            assert!(matches!(app.input.keying(), Keying::Idle));
        }

        #[test]
        fn deletion_resets_waiting_but_is_ignored_while_down() {
            let mut app = app();
            key(&mut app, KeyCode::Char(' '), KeyEventKind::Press);
            key(&mut app, KeyCode::Char(' '), KeyEventKind::Release);
            assert!(!app.input.pending().is_empty());
            key(&mut app, KeyCode::Backspace, KeyEventKind::Press);
            assert!(matches!(app.input.keying(), Keying::Idle));
            assert!(app.input.morse().is_empty());
            key(&mut app, KeyCode::Char(' '), KeyEventKind::Press);
            key(&mut app, KeyCode::Backspace, KeyEventKind::Press);
            assert!(matches!(app.input.keying(), Keying::Down { .. }));
        }
    }

    mod layout {
        use super::super::{
            App, Args, COPIED_MESSAGE_DURATION, CURSOR, CURSOR_BLINK_INTERVAL, InputState, Keying,
            MIN_HEIGHT, MIN_WIDTH, Mode, Timing, is_too_small, progress,
        };
        use clap::Parser;
        use ratatui::{
            buffer::Buffer,
            crossterm::event::{KeyCode, KeyEvent, KeyModifiers},
            layout::Rect,
            widgets::Widget,
        };
        use std::time::{Duration, Instant};

        fn app() -> App {
            let args = Args::try_parse_from(["morsekit"]).expect("defaults should parse");
            App::new(
                Mode::MorseToText,
                true,
                Timing::from_args(&args),
                None,
                600.0,
            )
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
            let text = render_text(110, MIN_HEIGHT);

            assert!(text.contains("MORSE"));
            assert!(text.contains(
                "Space to sign | Backspace to delete a word | Tab to switch mode | Ctrl-Y to copy | Esc to quit"
            ));
            assert!(!text.contains("too small"));
        }

        #[test]
        fn panel_titles_keep_their_decorations_when_modes_change() {
            let mut app = app();
            let rows = render_rows(&app, MIN_WIDTH, MIN_HEIGHT);
            assert!(rows[0].contains("─┐MORSE┌─"));
            assert!(rows[5].contains("─┐TEXT┌─"));

            app.handle_key_event(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE));
            let rows = render_rows(&app, MIN_WIDTH, MIN_HEIGHT);
            assert!(rows[0].contains("─┐TEXT┌─"));
            assert!(rows[5].contains("─┐MORSE┌─"));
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
            app.input.set_keying(Keying::Waiting {
                since: Instant::now() - Duration::from_secs(5),
                letter_ended: false,
            });
            let within_letter = render_app(&app, MIN_WIDTH, MIN_HEIGHT);
            assert!(within_letter.contains("───────── ░░░░░░░█│░░░░░░░░"));
            assert!(!within_letter.contains("LETTER"));
            assert!(!within_letter.contains("WORD"));

            app.input.set_keying(Keying::Waiting {
                since: Instant::now() - Duration::from_secs(20),
                letter_ended: true,
            });
            let letter = render_app(&app, MIN_WIDTH, MIN_HEIGHT);
            assert!(letter.contains("LETTER ░░░█████│░░░░░░░░"));

            app.input.set_keying(Keying::Waiting {
                since: Instant::now() - Duration::from_secs(31),
                letter_ended: true,
            });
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
            app.input.set_keying(Keying::Down {
                since: Instant::now() - Duration::from_secs(5),
            });
            let rendered = render_app(&app, MIN_WIDTH, MIN_HEIGHT);
            assert!(rendered.contains("░░░░░░░░│████░░░░ DIT"));
            assert!(rendered.contains("───────── ░░░░░░░░"));
        }

        #[test]
        fn deleting_flashes_the_meter_red() {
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
            app.input = InputState::morse_fixture(
                "... --- ",
                "-",
                Keying::Waiting {
                    since: Instant::now(),
                    letter_ended: false,
                },
            );

            assert_eq!(app.input.text(), "SOT");
            assert_eq!(app.output_for_copy(), "SOT");
        }

        #[test]
        fn cursor_follows_the_morse_text() {
            let mut app = app();
            app.handle_paste(".-");

            assert!(render_app(&app, MIN_WIDTH, MIN_HEIGHT).contains(&format!(".- {CURSOR}")));
        }

        #[test]
        fn cursor_wraps_with_the_morse_text() {
            let mut app = app();
            let inner_width = usize::from(MIN_WIDTH) - 4;
            app.input = InputState::morse_fixture(&".".repeat(inner_width), "", Keying::Idle);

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
            app.input = InputState::morse_fixture(
                &format!("{} / . -. -..", ".- ".repeat(usize::from(MIN_WIDTH) - 4)),
                "",
                Keying::Idle,
            );

            let rows = render_rows(&app, MIN_WIDTH, MIN_HEIGHT);
            assert!(rows[2].contains(&format!("-..{CURSOR}")));
            assert!(rows[7].contains("END"));
            assert!(!rows[7].contains('A'));
        }

        #[test]
        fn scroll_updates_after_resize_and_deletion() {
            let mut app = app();
            app.input = InputState::morse_fixture(
                &format!("{} / . -. -..", ".- ".repeat(usize::from(MIN_WIDTH) - 9)),
                "",
                Keying::Idle,
            );

            let taller = render_rows(&app, MIN_WIDTH, MIN_HEIGHT * 2);
            assert!(taller.iter().any(|row| row.contains("AAAA")));
            assert!(taller.iter().any(|row| row.contains("END")));

            app.handle_key_event(KeyEvent::new(KeyCode::Backspace, KeyModifiers::NONE));
            let rows = render_rows(&app, MIN_WIDTH, MIN_HEIGHT);
            assert!(rows[2].contains('.'));
            assert!(rows[7].contains('A'));
            assert!(!rows.iter().any(|row| row.contains("END")));
        }

        #[test]
        fn blinking_cursor_does_not_change_scroll_position() {
            let mut app = app();
            app.input = InputState::morse_fixture(
                &".".repeat(usize::from(MIN_WIDTH) - 4),
                "",
                Keying::Idle,
            );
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

    mod text_to_morse {
        use super::super::{
            App, CURSOR, InputState, Keying, MIN_HEIGHT, MIN_WIDTH, Mode, PlaybackStep, Timing,
            playback_steps,
        };
        use ratatui::{
            buffer::Buffer,
            crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers},
            layout::Rect,
            widgets::Widget,
        };
        use std::time::{Duration, Instant};

        fn app_in_mode(mode: Mode) -> App {
            App::new(
                mode,
                true,
                Timing {
                    dit: Duration::from_millis(100),
                    dah_threshold: Duration::from_millis(200),
                    letter_gap_threshold: Duration::from_millis(200),
                    word_gap_threshold: Duration::from_millis(500),
                },
                None,
                600.0,
            )
        }

        fn app() -> App {
            app_in_mode(Mode::TextToMorse)
        }

        fn press(app: &mut App, code: KeyCode, modifiers: KeyModifiers) {
            app.handle_key_event(KeyEvent::new_with_kind(
                code,
                modifiers,
                KeyEventKind::Press,
            ));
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

        #[test]
        fn typing_translates_live_to_morse() {
            let mut app = app();
            for ch in "Hello World".chars() {
                press(&mut app, KeyCode::Char(ch), KeyModifiers::NONE);
            }
            assert_eq!(app.input.text(), "Hello World");
            assert_eq!(
                app.input.morse(),
                ".... . .-.. .-.. --- / .-- --- .-. .-.. -.."
            );
        }

        #[test]
        fn editing_keys_update_text_and_morse() {
            let mut app = app();
            for ch in "hi there".chars() {
                press(&mut app, KeyCode::Char(ch), KeyModifiers::NONE);
            }
            // Backspace deletes a single char (including Repeat events).
            press(&mut app, KeyCode::Backspace, KeyModifiers::NONE);
            app.handle_key_event(KeyEvent::new_with_kind(
                KeyCode::Backspace,
                KeyModifiers::NONE,
                KeyEventKind::Repeat,
            ));
            assert_eq!(app.input.text(), "hi the");
            assert_eq!(app.input.morse(), ".... .. / - .... .");

            // Ctrl-W deletes last word.
            press(&mut app, KeyCode::Char('w'), KeyModifiers::CONTROL);
            assert_eq!(app.input.text(), "hi ");
            assert_eq!(app.input.morse(), ".... .. /");
            assert_eq!(app.output_for_copy(), ".... ..");

            // Ctrl-U clears everything.
            press(&mut app, KeyCode::Char('u'), KeyModifiers::CONTROL);
            assert!(app.input.text().is_empty());
            assert!(app.input.morse().is_empty());
        }

        #[test]
        fn tab_switches_modes_and_preserves_content() {
            let mut app = app_in_mode(Mode::MorseToText);
            app.input = InputState::morse_fixture(
                "... --- ",
                "...",
                Keying::Waiting {
                    since: Instant::now(),
                    letter_ended: false,
                },
            );

            press(&mut app, KeyCode::Tab, KeyModifiers::NONE);
            assert_eq!(app.input.mode(), Mode::TextToMorse);
            assert_eq!(app.input.text(), "SOS");
            assert_eq!(app.input.morse(), "... --- ...");

            press(&mut app, KeyCode::Char(' '), KeyModifiers::NONE);
            press(&mut app, KeyCode::Char('o'), KeyModifiers::NONE);
            press(&mut app, KeyCode::Char('k'), KeyModifiers::NONE);
            assert_eq!(app.input.morse(), "... --- ... / --- -.-");

            press(&mut app, KeyCode::Tab, KeyModifiers::NONE);
            assert_eq!(app.input.mode(), Mode::MorseToText);
            assert_eq!(app.input.morse(), "... --- ... / --- -.- ");
        }

        #[test]
        fn switching_with_pending_input_allows_editing_and_switching_back() {
            let mut app = app_in_mode(Mode::MorseToText);
            app.handle_key_event(KeyEvent::new_with_kind(
                KeyCode::Char(' '),
                KeyModifiers::NONE,
                KeyEventKind::Press,
            ));
            app.handle_key_event(KeyEvent::new_with_kind(
                KeyCode::Char(' '),
                KeyModifiers::NONE,
                KeyEventKind::Release,
            ));

            assert_eq!(app.input.pending(), ".");
            press(&mut app, KeyCode::Tab, KeyModifiers::NONE);
            assert_eq!(app.input.mode(), Mode::TextToMorse);
            assert_eq!(app.input.text(), "E");
            assert_eq!(app.input.morse(), ".");

            press(&mut app, KeyCode::Char('t'), KeyModifiers::NONE);
            press(&mut app, KeyCode::Backspace, KeyModifiers::NONE);
            press(&mut app, KeyCode::Char('a'), KeyModifiers::NONE);
            assert_eq!(app.input.text(), "Ea");
            assert_eq!(app.input.morse(), ". .-");

            press(&mut app, KeyCode::Tab, KeyModifiers::NONE);
            assert_eq!(app.input.mode(), Mode::MorseToText);
            assert_eq!(app.input.text(), "EA");
            assert_eq!(app.input.morse(), ". .- ");
            assert!(app.input.pending().is_empty());
        }

        #[test]
        fn switching_modes_keeps_the_placeholder_for_unknown_morse() {
            let mut app = app_in_mode(Mode::MorseToText);
            app.handle_paste("......");
            assert_eq!(app.input.morse(), "...... ");
            assert_eq!(app.input.text(), "_");

            press(&mut app, KeyCode::Tab, KeyModifiers::NONE);
            assert_eq!(app.input.morse(), "_");
            press(&mut app, KeyCode::Tab, KeyModifiers::NONE);
            assert_eq!(app.input.morse(), "_ ");
            assert_eq!(app.input.text(), "_");
        }

        #[test]
        fn switching_to_morse_renders_each_explicit_line() {
            let mut app = app();
            app.handle_paste("E\nT");
            press(&mut app, KeyCode::Tab, KeyModifiers::NONE);
            let rows = render_rows(&app, MIN_WIDTH, MIN_HEIGHT * 2);
            assert!(rows[2].contains('.'));
            assert!(rows[3].contains('-'));
            assert_eq!(app.input.text(), "E\nT");
        }

        #[test]
        fn tab_does_not_switch_modes_while_keying_or_without_release_events() {
            let mut app = app_in_mode(Mode::MorseToText);
            press(&mut app, KeyCode::Char(' '), KeyModifiers::NONE);
            press(&mut app, KeyCode::Tab, KeyModifiers::NONE);
            assert_eq!(app.input.mode(), Mode::MorseToText);
            assert!(matches!(app.input.keying(), Keying::Down { .. }));

            let mut app = App::new(Mode::TextToMorse, false, app.timing, None, 600.0);
            press(&mut app, KeyCode::Tab, KeyModifiers::NONE);
            assert_eq!(app.input.mode(), Mode::TextToMorse);
        }

        #[test]
        fn editing_and_switching_mode_stop_playback() {
            let mut app = app();
            press(&mut app, KeyCode::Char('a'), KeyModifiers::NONE);
            press(&mut app, KeyCode::Char('p'), KeyModifiers::CONTROL);
            assert!(app.playback.is_some());

            press(&mut app, KeyCode::Char('b'), KeyModifiers::NONE);
            assert!(app.playback.is_none());
            assert_eq!(app.input.text(), "ab");
            assert_eq!(app.input.morse(), ".- -...");

            press(&mut app, KeyCode::Char('p'), KeyModifiers::CONTROL);
            assert!(app.playback.is_some());
            press(&mut app, KeyCode::Tab, KeyModifiers::NONE);
            assert!(app.playback.is_none());
            assert_eq!(app.input.mode(), Mode::MorseToText);
            assert_eq!(app.input.morse(), ".- -... ");
        }

        #[test]
        fn arrows_enter_and_paste_edit_at_cursor() {
            let mut app = app();
            app.handle_paste("one\ntwo");
            press(&mut app, KeyCode::Up, KeyModifiers::NONE);
            press(&mut app, KeyCode::Left, KeyModifiers::NONE);
            press(&mut app, KeyCode::Enter, KeyModifiers::NONE);
            app.handle_paste("X\r\n");
            assert_eq!(app.input.text(), "on\nX\ne\ntwo");
            assert!(app.playback.is_none());
            assert_eq!(app.input.morse(), "--- -.\n-..-\n.\n- .-- ---");
        }

        #[test]
        fn text_viewport_follows_cursor_and_survives_resize() {
            let mut app = app();
            app.handle_paste("first\nsecond\nthird");
            app.update_text_viewport(MIN_WIDTH, MIN_HEIGHT);
            assert_eq!(app.text_viewport, 2);
            let rows = render_rows(&app, MIN_WIDTH, MIN_HEIGHT);
            assert!(rows[2].contains("third"));

            press(&mut app, KeyCode::Up, KeyModifiers::NONE);
            press(&mut app, KeyCode::Up, KeyModifiers::NONE);
            app.update_text_viewport(MIN_WIDTH, MIN_HEIGHT);
            assert_eq!(app.text_viewport, 0);
            assert!(render_rows(&app, MIN_WIDTH, MIN_HEIGHT)[2].contains("first"));

            app.update_text_viewport(MIN_WIDTH, MIN_HEIGHT * 2);
            assert_eq!(app.text_viewport, 0);
        }

        #[test]
        fn moving_cursor_does_not_stop_playback() {
            let mut app = app();
            app.handle_paste("abc");
            press(&mut app, KeyCode::Char('p'), KeyModifiers::CONTROL);
            press(&mut app, KeyCode::Left, KeyModifiers::NONE);
            assert!(app.playback.is_some());
            press(&mut app, KeyCode::Enter, KeyModifiers::NONE);
            assert!(app.playback.is_none());
            assert_eq!(app.input.text(), "ab\nc");
        }

        #[test]
        fn playback_steps_follow_itu_timing_structure() {
            assert_eq!(playback_steps(""), Vec::new());
            assert_eq!(playback_steps(".\n-"), playback_steps(". / -"));
            assert_eq!(
                playback_steps(".- / -"),
                vec![
                    PlaybackStep::Dit,
                    PlaybackStep::ElementGap,
                    PlaybackStep::Dah,
                    PlaybackStep::WordGap,
                    PlaybackStep::Dah,
                ]
            );
            assert_eq!(
                playback_steps(".. -"),
                vec![
                    PlaybackStep::Dit,
                    PlaybackStep::ElementGap,
                    PlaybackStep::Dit,
                    PlaybackStep::LetterGap,
                    PlaybackStep::Dah,
                ]
            );
        }

        #[test]
        fn ctrl_p_toggles_playback_and_tick_advances_to_completion() {
            let mut app = app();
            press(&mut app, KeyCode::Char('a'), KeyModifiers::NONE);
            press(&mut app, KeyCode::Char('p'), KeyModifiers::CONTROL);
            assert!(app.playback.is_some());

            // Advance through Dit -> ElementGap -> Dah -> finished.
            for expected_step in [
                PlaybackStep::Dit,
                PlaybackStep::ElementGap,
                PlaybackStep::Dah,
            ] {
                let playback = app.playback.as_mut().expect("playback should be active");
                assert_eq!(playback.current_step(), expected_step);
                playback.step_started_at = Instant::now() - Duration::from_secs(1);
                app.tick();
            }
            assert!(app.playback.is_none());

            // Ctrl-P starts and stops playback immediately.
            press(&mut app, KeyCode::Char('p'), KeyModifiers::CONTROL);
            assert!(app.playback.is_some());
            press(&mut app, KeyCode::Char('p'), KeyModifiers::CONTROL);
            assert!(app.playback.is_none());
        }

        #[test]
        fn text_to_morse_layout_renders_text_on_top_and_morse_on_bottom() {
            let mut app = app();
            for ch in "SOS".chars() {
                press(&mut app, KeyCode::Char(ch), KeyModifiers::NONE);
            }
            let rows = render_rows(&app, 110, MIN_HEIGHT);
            assert!(rows[0].contains("TEXT"));
            assert!(rows[2].contains(&format!("SOS{CURSOR}")));
            assert!(rows[5].contains("MORSE"));
            assert!(rows[7].contains("... --- ..."));
            assert!(rows[9].contains(
                "Type text | Ctrl-P to play | Tab to switch mode | Ctrl-Y to copy | Esc to quit"
            ));

            press(&mut app, KeyCode::Char('p'), KeyModifiers::CONTROL);
            let playing_rows = render_rows(&app, 110, MIN_HEIGHT);
            assert!(playing_rows[4].contains("DIT"));
            assert!(playing_rows[9].contains("Ctrl-P to stop | Tab to switch mode | Esc to quit"));
        }
    }

    mod paste {
        use super::super::{App, InputState, Keying, Mode, Timing};
        use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
        use std::time::{Duration, Instant};

        fn timing() -> Timing {
            Timing {
                dit: Duration::from_millis(100),
                dah_threshold: Duration::from_millis(200),
                letter_gap_threshold: Duration::from_millis(200),
                word_gap_threshold: Duration::from_millis(500),
            }
        }

        #[test]
        fn pasting_morse_into_morse_mode_decodes_immediately() {
            let mut app = App::new(Mode::MorseToText, true, timing(), None, 600.0);
            app.handle_paste(".... . .-.. .-.. --- / .-- --- .-. .-.. -..");

            assert_eq!(
                app.input.morse(),
                ".... . .-.. .-.. --- / .-- --- .-. .-.. -.. "
            );
            assert_eq!(app.input.text(), "HELLO WORLD");
        }

        #[test]
        fn pasting_morse_normalizes_unicode_compact_slashes_and_newlines() {
            let mut app = App::new(Mode::MorseToText, true, timing(), None, 600.0);
            app.handle_paste("··· ––– ···/.-- --- .-. .-.. -..\n.... ..");

            assert_eq!(
                app.input.morse(),
                "... --- ... / .-- --- .-. .-.. -..\n.... .. "
            );
            assert_eq!(app.input.text(), "SOS WORLD\nHI");
        }

        #[test]
        fn pasting_morse_appends_cleanly_after_existing_and_pending_input() {
            let mut app = App::new(Mode::MorseToText, true, timing(), None, 600.0);
            app.input = InputState::morse_fixture(
                ".... ",
                "..",
                Keying::Waiting {
                    since: Instant::now(),
                    letter_ended: false,
                },
            );

            app.handle_paste("- .... . .-. .");
            assert!(app.input.pending().is_empty());
            assert!(matches!(app.input.keying(), Keying::Idle));
            assert_eq!(app.input.morse(), ".... .. / - .... . .-. . ");
            assert_eq!(app.input.text(), "HI THERE");
        }

        #[test]
        fn pasting_after_keying_commits_the_pending_letter() {
            let mut app = App::new(Mode::MorseToText, true, timing(), None, 600.0);
            for kind in [KeyEventKind::Press, KeyEventKind::Release] {
                app.handle_key_event(KeyEvent::new_with_kind(
                    KeyCode::Char(' '),
                    KeyModifiers::NONE,
                    kind,
                ));
            }

            app.handle_paste("- ...");

            assert!(matches!(app.input.keying(), Keying::Idle));
            assert!(app.input.pending().is_empty());
            assert_eq!(app.input.morse(), ". / - ... ");
            assert_eq!(app.input.text(), "E TS");
        }

        #[test]
        #[ignore = "known issue: extra spaces in Morse input create unwanted word gaps"]
        fn pasting_morse_with_extra_spaces_preserves_the_intended_words() {
            let mut app = App::new(Mode::MorseToText, true, timing(), None, 600.0);
            app.handle_paste(".... . .-.. .-.. --- /      .-- ---      .-. .-.. -..");

            assert_eq!(
                app.input.morse(),
                ".... . .-.. .-.. --- / .-- --- .-. .-.. -.. "
            );
            assert_eq!(app.input.text(), "HELLO WORLD");
        }

        #[test]
        fn paste_is_ignored_while_keying_down() {
            let mut app = App::new(Mode::MorseToText, true, timing(), None, 600.0);
            app.input.set_keying(Keying::Down {
                since: Instant::now(),
            });

            app.handle_paste("... --- ...");
            assert!(app.input.morse().is_empty());
            assert!(app.input.text().is_empty());
        }

        #[test]
        fn pasting_text_into_text_mode_encodes_and_stops_playback() {
            let mut app = App::new(Mode::TextToMorse, true, timing(), None, 600.0);
            app.handle_paste("hi");
            app.handle_key_event(KeyEvent::new_with_kind(
                KeyCode::Char('p'),
                KeyModifiers::CONTROL,
                KeyEventKind::Press,
            ));
            assert!(app.playback.is_some());

            app.handle_paste("\r\nthere\t!");
            assert!(app.playback.is_none());
            assert_eq!(app.input.text(), "hi\nthere !");
            assert_eq!(app.input.morse(), ".... ..\n- .... . .-. . / -.-.--");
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

        #[test]
        fn parses_mode_encode_and_decode_flags() {
            use super::super::Mode;

            let args = Args::try_parse_from(["morsekit", "--mode", "text"])
                .expect("--mode text should parse");
            assert_eq!(args.mode, Mode::TextToMorse);

            let args = Args::try_parse_from(["morsekit", "--mode", "text-to-morse"])
                .expect("--mode text-to-morse alias should parse");
            assert_eq!(args.mode, Mode::TextToMorse);

            let args = Args::try_parse_from(["morsekit", "-e", "hello"]).expect("-e should parse");
            assert_eq!(args.encode.as_deref(), Some("hello"));

            let args =
                Args::try_parse_from(["morsekit", "-d", "... --- ..."]).expect("-d should parse");
            assert_eq!(args.decode.as_deref(), Some("... --- ..."));

            assert!(
                Args::try_parse_from(["morsekit", "-e", "hi", "-d", ".... .."]).is_err(),
                "--encode and --decode should conflict"
            );
        }
    }
}
