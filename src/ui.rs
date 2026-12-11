use crate::{
    App, CURSOR, InputState, Keying, MIN_HEIGHT, MIN_WIDTH, Mode, NotificationKind, TextLayout,
    is_too_small,
};
use ratatui::{
    buffer::Buffer,
    layout::{Constraint, Layout, Rect},
    style::{Modifier, Style, Stylize},
    symbols::border,
    text::{Line, Span, Text},
    widgets::{Block, Padding, Paragraph, Widget, Wrap},
};
use std::time::Duration;

const INPUT_PANEL_HEIGHT: u16 = 7;
const MIN_OUTPUT_PANEL_HEIGHT: u16 = 5;
const PANEL_PADDING: u16 = 1;

pub(crate) fn panel_areas(area: Rect) -> [Rect; 3] {
    Layout::vertical([
        Constraint::Length(
            INPUT_PANEL_HEIGHT.min(area.height.saturating_sub(MIN_OUTPUT_PANEL_HEIGHT + 1)),
        ),
        Constraint::Length(1),
        Constraint::Fill(1),
    ])
    .areas(area)
}

pub(crate) fn input_panel_block() -> Block<'static> {
    panel_block().padding(Padding::new(PANEL_PADDING, PANEL_PADDING, PANEL_PADDING, 0))
}

pub(crate) fn panel_block() -> Block<'static> {
    Block::bordered()
        .border_set(border::ROUNDED)
        .padding(Padding::uniform(PANEL_PADDING))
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

        let [top, meter_area, bottom] = panel_areas(area);

        let title = Line::from(vec![" ".into(), " morsekit ".bold().on_red(), " ".into()]);
        let mode = self.input.mode();
        let meter = meter(self);

        let (top_label, bottom_label) = match mode {
            Mode::MorseToText => ("MORSE", "TEXT"),
            Mode::TextToMorse => ("TEXT", "MORSE"),
        };

        let block_top = input_panel_block()
            .title(panel_title(top_label))
            .title(title.centered());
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

        Paragraph::new(meter.centered()).render(meter_area, buf);

        let instructions = match self.active_notification() {
            Some(NotificationKind::MorseUnsupported) => Line::from(
                " Morse input requires Kitty keyboard protocol support "
                    .red()
                    .bold(),
            ),
            Some(NotificationKind::Copied) => Line::from(" Copied to clipboard ".green().bold()),
            None => key_hints(mode, self.playback.is_some(), self.supports_morse_keying),
        };
        let block_bottom = panel_block()
            .border_style(Style::default().dim())
            .title(panel_title(bottom_label))
            .title_bottom(instructions.centered().not_dim());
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

fn panel_title(label: &'static str) -> Line<'static> {
    Line::from(vec!["─┐".into(), label.bold().not_dim(), "┌─".into()]).left_aligned()
}

fn meter(app: &App) -> Line<'static> {
    let mode = app.input.mode();
    let keying = app.input.keying();
    let (fraction, label, pressing, waiting) = match mode {
        Mode::MorseToText => {
            let word_gap_visible = app
                .word_gap_at
                .is_some_and(|at| at.elapsed() < Duration::from_millis(250));
            let (fraction, label) = match keying {
                Keying::Idle if word_gap_visible => (1.0, " WORD "),
                Keying::Idle => (0.0, ""),
                Keying::Down { since } => {
                    let fraction = progress(since.elapsed(), app.timing.dah_threshold);
                    (fraction, if fraction >= 1.0 { " DAH " } else { " DIT " })
                }
                Keying::Waiting {
                    since,
                    letter_ended: false,
                } => (progress(since.elapsed(), app.timing.word_gap_threshold), ""),
                Keying::Waiting {
                    since,
                    letter_ended: true,
                } => (
                    progress(since.elapsed(), app.timing.word_gap_threshold),
                    " LETTER ",
                ),
            };
            let pressing = matches!(keying, Keying::Down { .. });
            let waiting = matches!(keying, Keying::Waiting { .. })
                || matches!(keying, Keying::Idle) && word_gap_visible;
            (fraction, label, pressing, waiting)
        }
        Mode::TextToMorse => match &app.playback {
            Some(playback) => {
                let step = playback.current_step();
                let fraction = progress(
                    playback.step_started_at.elapsed(),
                    step.duration(app.timing.dit),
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
        Mode::TextToMorse => app.playback.is_none(),
    };
    let deletion_elapsed = app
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
    Line::from(vec![
        " ".repeat(8 - left_label.len() + usize::from(!left_label.is_empty()))
            .into(),
        left_label.yellow().bold(),
        if left_label.is_empty() { " " } else { "" }.into(),
        left,
        "│".into(),
        right,
        if right_label.is_empty() { " " } else { "" }.into(),
        right_label.yellow().bold(),
        " ".repeat(8 - right_label.len() + usize::from(!right_label.is_empty()))
            .into(),
    ])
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

    mod layout {
        use super::super::{panel_areas, progress};
        use crate::{
            App, Args, CURSOR, CURSOR_BLINK_INTERVAL, InputState, Keying, MIN_HEIGHT, MIN_WIDTH,
            Mode, NOTIFICATION_DURATION, Notification, NotificationKind, Timing, is_too_small,
        };
        use clap::Parser;
        use ratatui::{
            buffer::Buffer,
            crossterm::event::{KeyCode, KeyEvent, KeyModifiers},
            layout::Rect,
            style::Modifier,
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
        fn output_panel_receives_extra_height() {
            let [top, meter, bottom] = panel_areas(Rect::new(0, 0, MIN_WIDTH, MIN_HEIGHT));
            assert_eq!((top.height, meter.height, bottom.height), (5, 1, 5));
            let [top, meter, bottom] = panel_areas(Rect::new(0, 0, MIN_WIDTH, 40));
            assert_eq!((top.height, meter.height, bottom.height), (7, 1, 32));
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
            assert!(rows[6].contains("─┐TEXT┌─"));

            app.handle_key_event(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE));
            let rows = render_rows(&app, MIN_WIDTH, MIN_HEIGHT);
            assert!(rows[0].contains("─┐TEXT┌─"));
            assert!(rows[6].contains("─┐MORSE┌─"));
        }

        #[test]
        fn meter_renders_between_the_panel_borders() {
            let rows = render_rows(&app(), MIN_WIDTH, MIN_HEIGHT);
            assert!(rows[4].starts_with('╰'));
            assert!(rows[4].ends_with('╯'));
            assert!(!rows[4].contains('░'));
            assert!(rows[5].contains("░░░░░░░░│░░░░░░░░"));
            assert!(!rows[5].contains('─'));
            assert!(rows[6].starts_with('╭'));
        }

        #[test]
        fn bottom_border_is_dim_but_titles_and_hints_are_not() {
            let mut app = app();
            app.handle_paste("...");
            for copied in [false, true] {
                for _ in 0..2 {
                    app.notification = copied.then(|| Notification {
                        kind: NotificationKind::Copied,
                        shown_at: Instant::now(),
                    });
                    let area = Rect::new(0, 0, 110, MIN_HEIGHT);
                    let mut buffer = Buffer::empty(area);
                    app.render(area, &mut buffer);

                    assert!(buffer[(0, 6)].modifier.contains(Modifier::DIM));
                    assert!(buffer[(109, 10)].modifier.contains(Modifier::DIM));
                    let label_len = match app.input.mode() {
                        Mode::MorseToText => 4,
                        Mode::TextToMorse => 5,
                    };
                    for x in [1, 2, 3 + label_len, 4 + label_len] {
                        assert!(buffer[(x, 6)].modifier.contains(Modifier::DIM));
                    }
                    for x in 3..3 + label_len {
                        assert!(!buffer[(x, 6)].modifier.contains(Modifier::DIM));
                    }
                    let footer: Vec<_> = (0..110).map(|x| &buffer[(x, 10)]).collect();
                    let first = footer.iter().position(|cell| cell.symbol() == " ").unwrap();
                    let last = footer
                        .iter()
                        .rposition(|cell| cell.symbol() == " ")
                        .unwrap();
                    assert!(
                        footer[first..=last]
                            .iter()
                            .all(|cell| !cell.modifier.contains(Modifier::DIM))
                    );

                    app.handle_key_event(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE));
                }
            }
        }

        #[test]
        fn idle_keying_shows_empty_meter() {
            assert!(render_text(MIN_WIDTH, MIN_HEIGHT).contains("░░░░░░░░│░░░░░░░░"));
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
            assert!(within_letter.contains("░░░░░░░█│░░░░░░░░"));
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
            assert!(rendered.contains("░░░░░░░░│"));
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
            app.notify(NotificationKind::Copied);

            let text = render_app(&app, MIN_WIDTH, MIN_HEIGHT);

            assert!(text.contains("Copied to clipboard"));
            assert!(!text.contains("Ctrl-Y to copy"));
        }

        #[test]
        fn unsupported_mode_switch_shows_temporary_red_warning() {
            use ratatui::style::Color;

            let mut app = app();
            app.input = InputState::new(Mode::TextToMorse);
            app.supports_morse_keying = false;
            app.handle_paste("hello");
            app.handle_key_event(KeyEvent::new(KeyCode::Char('p'), KeyModifiers::CONTROL));
            assert!(app.playback.is_some());
            app.notify(NotificationKind::Copied);
            app.handle_key_event(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE));

            assert_eq!(app.input.mode(), Mode::TextToMorse);
            assert_eq!(app.input.text(), "hello");
            assert!(app.playback.is_some());
            let area = Rect::new(0, 0, 110, MIN_HEIGHT);
            let mut buffer = Buffer::empty(area);
            app.render(area, &mut buffer);
            let row = &buffer.content()[10 * 110..11 * 110];
            let text: String = row.iter().map(|cell| cell.symbol()).collect();
            assert!(text.contains("Morse input requires Kitty keyboard protocol support"));
            assert!(!text.contains("Copied to clipboard"));
            let warning = row.iter().find(|cell| cell.symbol() == "M").unwrap();
            assert_eq!(warning.fg, Color::Red);

            app.notify(NotificationKind::Copied);
            assert!(render_app(&app, 110, MIN_HEIGHT).contains("Copied to clipboard"));
            app.notify(NotificationKind::MorseUnsupported);
            app.notification.as_mut().unwrap().shown_at = Instant::now() - NOTIFICATION_DURATION;
            app.playback = None;
            let text = render_app(&app, 110, MIN_HEIGHT);
            assert!(!text.contains("Morse input requires Kitty keyboard protocol support"));
            assert!(text.contains("Ctrl-Y to copy"));
        }

        #[test]
        fn footer_shows_hints_again_after_the_copy_message() {
            let mut app = app();
            app.notification = Some(Notification {
                kind: NotificationKind::Copied,
                shown_at: Instant::now() - NOTIFICATION_DURATION,
            });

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
            assert!(rows[3].contains(&format!("-..{CURSOR}")));
            assert!(rows[8].contains("END"));
            assert!(!rows[8].contains('A'));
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
            assert!(rows[8].contains('A'));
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

            assert!(visible[3].contains(CURSOR));
            assert!(!hidden[3].contains('.'));
            assert!(!hidden[3].contains(CURSOR));
        }
    }
}
