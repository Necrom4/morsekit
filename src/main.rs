mod input;
mod playback;
mod text_layout;
mod translation;
mod ui;

use clap::{CommandFactory, Parser, ValueEnum, error::ErrorKind};
use input::{InputState, Keying, TextEdit};
use playback::{Playback, playback_steps};
use ratatui::{
    DefaultTerminal, Frame,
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
    layout::Rect,
};
use rodio::{DeviceSinkBuilder, MixerDeviceSink, Player, Source, source::SineWave};
use std::{
    io::{self, IsTerminal, Read},
    time::{Duration, Instant},
};
use text_layout::TextLayout;
use translation::{decode_morse, encode_text};

const POLL_INTERVAL: Duration = Duration::from_millis(10);

const NOTIFICATION_DURATION: Duration = Duration::from_secs(2);
const CURSOR: &str = "█";
const CURSOR_BLINK_INTERVAL: Duration = Duration::from_millis(530);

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
    /// Initial TUI mode (defaults to Morse if supported, otherwise text)
    #[arg(long, value_enum)]
    mode: Option<Mode>,
    /// Encode text to Morse code and exit (reads stdin when TEXT is omitted)
    #[arg(
        short,
        long,
        value_name = "TEXT",
        num_args = 0..=1,
        conflicts_with = "decode",
        allow_hyphen_values = true
    )]
    encode: Option<Option<String>>,
    /// Decode Morse code to text and exit (reads stdin when MORSE is omitted)
    #[arg(
        short,
        long,
        value_name = "MORSE",
        num_args = 0..=1,
        conflicts_with = "encode",
        allow_hyphen_values = true
    )]
    decode: Option<Option<String>>,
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
    fn initial_mode(&self, supports_morse_keying: bool) -> Option<Mode> {
        match (self.mode, supports_morse_keying) {
            (Some(Mode::MorseToText), false) => None,
            (Some(mode), _) => Some(mode),
            (None, true) => Some(Mode::MorseToText),
            (None, false) => Some(Mode::TextToMorse),
        }
    }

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

struct BracketedPasteGuard;

impl BracketedPasteGuard {
    fn enable() -> io::Result<Self> {
        execute!(io::stdout(), EnableBracketedPaste)?;
        Ok(Self)
    }
}

impl Drop for BracketedPasteGuard {
    fn drop(&mut self) {
        let _ = execute!(io::stdout(), DisableBracketedPaste);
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
const MIN_HEIGHT: u16 = 11;

fn is_too_small(width: u16, height: u16) -> bool {
    width < MIN_WIDTH || height < MIN_HEIGHT
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum NotificationKind {
    Copied,
    MorseUnsupported,
}

struct Notification {
    kind: NotificationKind,
    shown_at: Instant,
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
    notification: Option<Notification>,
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
            notification: None,
            deleted_at: None,
            word_gap_at: None,
            cursor_blink_started_at: Instant::now(),
            text_width: ui::input_panel_block()
                .inner(Rect::new(0, 0, MIN_WIDTH, MIN_HEIGHT))
                .width,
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
        let [top, _, _] = ui::panel_areas(Rect::new(0, 0, width, height));
        let inner = ui::input_panel_block().inner(top);
        self.text_width = inner.width.max(1);
        let visible_height = usize::from(inner.height);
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
        let timeout = self.playback.as_ref().map_or(POLL_INTERVAL, |playback| {
            playback.remaining(self.timing.dit).min(POLL_INTERVAL)
        });
        if poll(timeout)? {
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
        self.playback = Some(Playback::new(steps));
    }

    fn stop_playback(&mut self) {
        self.playback = None;
        self.stop_tone();
    }

    fn toggle_mode(&mut self) {
        if !self.supports_morse_keying && self.input.mode() == Mode::TextToMorse {
            self.notify(NotificationKind::MorseUnsupported);
            return;
        }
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
            && playback.remaining(self.timing.dit).is_zero()
        {
            match playback.advance(self.timing.dit) {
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
            self.notify(NotificationKind::Copied);
        }
    }

    fn notify(&mut self, kind: NotificationKind) {
        self.notification = Some(Notification {
            kind,
            shown_at: Instant::now(),
        });
    }

    fn active_notification(&self) -> Option<NotificationKind> {
        self.notification
            .as_ref()
            .filter(|notification| notification.shown_at.elapsed() < NOTIFICATION_DURATION)
            .map(|notification| notification.kind)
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

/// Text piped into stdin, without one final line ending.
/// Returns `None` when stdin is a terminal, so nothing is piped in.
fn read_piped_stdin() -> io::Result<Option<String>> {
    let stdin = io::stdin();
    if stdin.is_terminal() {
        return Ok(None);
    }
    let mut text = String::new();
    stdin.lock().read_to_string(&mut text)?;
    if text.ends_with('\n') {
        text.pop();
        if text.ends_with('\r') {
            text.pop();
        }
    }
    Ok(Some(text))
}

/// After stdin has been read, point it at the real terminal. crossterm only reads
/// keys from stdin when it is a terminal. Otherwise it opens `/dev/tty`, and on
/// macOS that device cannot be watched for key presses, so the TUI never starts.
/// The terminal's real device name (for example `/dev/ttys004`) can be watched.
#[cfg(unix)]
fn attach_terminal_to_stdin() -> io::Result<()> {
    use std::{
        ffi::{CStr, OsStr},
        os::{fd::AsRawFd, unix::ffi::OsStrExt},
        path::PathBuf,
    };

    // Stdout or stderr still point at the terminal, even when stdin is a pipe.
    let device = [libc::STDOUT_FILENO, libc::STDERR_FILENO]
        .into_iter()
        .find_map(|fd| {
            // SAFETY: ttyname only reads the fd and returns a static string or null.
            let name = unsafe { libc::ttyname(fd) };
            (!name.is_null()).then(|| {
                let bytes = unsafe { CStr::from_ptr(name) }.to_bytes();
                PathBuf::from(OsStr::from_bytes(bytes))
            })
        })
        .unwrap_or_else(|| PathBuf::from("/dev/tty"));
    let tty = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(device)?;
    // SAFETY: both file descriptors are open, and dup2 only replaces fd 0.
    if unsafe { libc::dup2(tty.as_raw_fd(), libc::STDIN_FILENO) } == -1 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(unix)]
fn attach_terminal_to_stdout() -> io::Result<()> {
    use std::os::fd::AsRawFd;

    if io::stdout().is_terminal() {
        return Ok(());
    }
    let tty = std::fs::OpenOptions::new().write(true).open("/dev/tty")?;
    // SAFETY: both file descriptors are open, and dup2 only replaces stdout.
    if unsafe { libc::dup2(tty.as_raw_fd(), libc::STDOUT_FILENO) } == -1 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(not(unix))]
fn attach_terminal_to_stdout() -> io::Result<()> {
    if io::stdout().is_terminal() {
        Ok(())
    } else {
        Err(io::Error::other("the TUI requires a terminal on stdout"))
    }
}

#[cfg(not(unix))]
fn attach_terminal_to_stdin() -> io::Result<()> {
    Ok(())
}

/// Stdin for `--encode` or `--decode` when no value was given on the command line.
fn required_stdin() -> String {
    match read_piped_stdin() {
        Ok(Some(text)) => text,
        Ok(None) => Args::command()
            .error(
                ErrorKind::MissingRequiredArgument,
                "no text given: pass it after the flag or pipe it in",
            )
            .exit(),
        Err(error) => {
            eprintln!("error: could not read stdin: {error}");
            std::process::exit(1);
        }
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args = Args::parse();
    if let Err(error) = args.validate() {
        error.exit();
    }

    if let Some(text) = args.encode.clone() {
        let text = text.unwrap_or_else(required_stdin);
        println!("{}", encode_text(text.trim()));
        return Ok(());
    }
    if let Some(morse) = args.decode.clone() {
        let morse = morse.unwrap_or_else(required_stdin);
        println!("{}", decode_morse(&morse));
        return Ok(());
    }

    // Read piped text first. Keys still come from the terminal, so stdin must be
    // attached to it before crossterm checks keyboard support.
    let piped = read_piped_stdin()?;
    if piped.is_some() {
        attach_terminal_to_stdin()?;
    }
    attach_terminal_to_stdout()?;

    let keyboard_enhanced = supports_keyboard_enhancement().unwrap_or(false);
    let Some(mode) = args.initial_mode(keyboard_enhanced) else {
        eprintln!(
            "error: this terminal does not support the Kitty keyboard protocol, see https://sw.kovidgoyal.net/kitty/keyboard-protocol/"
        );
        std::process::exit(1);
    };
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
        let mut app = App::new(
            mode,
            keyboard_enhanced,
            timing,
            audio_device,
            f32::from(args.pitch),
        );
        if let Some(text) = &piped {
            app.handle_paste(text);
        }
        app.run(terminal)
    })?;

    Ok(())
}

#[cfg(test)]
mod tests {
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
            App, CURSOR, InputState, Keying, MIN_HEIGHT, MIN_WIDTH, Mode, Timing,
            playback::PlaybackStep,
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
            assert_eq!(app.text_viewport, 1);
            let rows = render_rows(&app, MIN_WIDTH, MIN_HEIGHT);
            assert!(rows[2].contains("second"));
            assert!(rows[3].contains("third"));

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
            assert!(rows[6].contains("MORSE"));
            assert!(rows[8].contains("... --- ..."));
            assert!(rows[10].contains(
                "Type text | Ctrl-P to play | Tab to switch mode | Ctrl-Y to copy | Esc to quit"
            ));

            press(&mut app, KeyCode::Char('p'), KeyModifiers::CONTROL);
            let playing_rows = render_rows(&app, 110, MIN_HEIGHT);
            assert!(playing_rows[5].contains("DIT"));
            assert!(playing_rows[10].contains("Ctrl-P to stop | Tab to switch mode | Esc to quit"));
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
        fn initial_mode_respects_terminal_support_and_explicit_selection() {
            use super::super::Mode;

            for (args, supported, expected) in [
                (vec!["morsekit"], true, Some(Mode::MorseToText)),
                (vec!["morsekit"], false, Some(Mode::TextToMorse)),
                (
                    vec!["morsekit", "--mode", "morse"],
                    true,
                    Some(Mode::MorseToText),
                ),
                (vec!["morsekit", "--mode", "morse"], false, None),
                (
                    vec!["morsekit", "--mode", "text"],
                    true,
                    Some(Mode::TextToMorse),
                ),
                (
                    vec!["morsekit", "--mode", "text"],
                    false,
                    Some(Mode::TextToMorse),
                ),
            ] {
                let args = Args::try_parse_from(args).unwrap();
                assert_eq!(args.initial_mode(supported), expected);
            }
        }

        #[test]
        fn encode_and_decode_without_a_value_read_stdin() {
            for flag in ["-e", "--encode"] {
                let args = Args::try_parse_from(["morsekit", flag]).expect("flag should parse");
                assert_eq!(args.encode, Some(None));
            }
            for flag in ["-d", "--decode"] {
                let args = Args::try_parse_from(["morsekit", flag]).expect("flag should parse");
                assert_eq!(args.decode, Some(None));
            }
        }

        #[test]
        fn parses_mode_encode_and_decode_flags() {
            use super::super::Mode;

            let args = Args::try_parse_from(["morsekit", "--mode", "text"])
                .expect("--mode text should parse");
            assert_eq!(args.mode, Some(Mode::TextToMorse));

            let args = Args::try_parse_from(["morsekit", "--mode", "text-to-morse"])
                .expect("--mode text-to-morse alias should parse");
            assert_eq!(args.mode, Some(Mode::TextToMorse));

            let args = Args::try_parse_from(["morsekit", "-e", "hello"]).expect("-e should parse");
            assert_eq!(args.encode, Some(Some("hello".to_string())));

            let args =
                Args::try_parse_from(["morsekit", "-d", "... --- ..."]).expect("-d should parse");
            assert_eq!(args.decode, Some(Some("... --- ...".to_string())));

            assert!(
                Args::try_parse_from(["morsekit", "-e", "hi", "-d", ".... .."]).is_err(),
                "--encode and --decode should conflict"
            );
        }
    }
}
