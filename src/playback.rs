use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PlaybackStep {
    Dit,
    Dah,
    ElementGap,
    LetterGap,
    WordGap,
}

impl PlaybackStep {
    pub(crate) fn duration(self, dit: Duration) -> Duration {
        match self {
            Self::Dit | Self::ElementGap => dit,
            Self::Dah | Self::LetterGap => dit * 3,
            Self::WordGap => dit * 7,
        }
    }

    pub(crate) fn is_tone(self) -> bool {
        matches!(self, Self::Dit | Self::Dah)
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Dit => " DIT ",
            Self::Dah => " DAH ",
            Self::ElementGap => "",
            Self::LetterGap => " LETTER ",
            Self::WordGap => " WORD ",
        }
    }
}

pub(crate) struct Playback {
    steps: Vec<PlaybackStep>,
    index: usize,
    pub(crate) step_started_at: Instant,
}

impl Playback {
    pub(crate) fn new(steps: Vec<PlaybackStep>) -> Self {
        Self {
            steps,
            index: 0,
            step_started_at: Instant::now(),
        }
    }

    pub(crate) fn current_step(&self) -> PlaybackStep {
        self.steps[self.index]
    }

    pub(crate) fn remaining(&self, dit: Duration) -> Duration {
        self.current_step()
            .duration(dit)
            .saturating_sub(self.step_started_at.elapsed())
    }

    pub(crate) fn advance(&mut self, dit: Duration) -> Option<PlaybackStep> {
        let next = *self.steps.get(self.index + 1)?;
        self.step_started_at += self.current_step().duration(dit);
        self.index += 1;
        Some(next)
    }
}

pub(crate) fn playback_steps(morse: &str) -> Vec<PlaybackStep> {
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

#[cfg(test)]
mod tests {
    use super::{Duration, Instant, Playback, PlaybackStep, playback_steps};

    #[test]
    fn late_updates_keep_playback_on_its_original_schedule() {
        let dit = Duration::from_millis(24);
        let mut playback = Playback::new(playback_steps(".-"));
        let start = Instant::now() - dit * 5;
        playback.step_started_at = start;

        assert_eq!(playback.remaining(dit), Duration::ZERO);
        assert_eq!(playback.advance(dit), Some(PlaybackStep::ElementGap));
        assert_eq!(playback.step_started_at, start + dit);
        assert_eq!(playback.advance(dit), Some(PlaybackStep::Dah));
        assert_eq!(playback.step_started_at, start + dit * 2);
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
}
