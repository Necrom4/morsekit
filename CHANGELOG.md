# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.1.2](https://github.com/Necrom4/morsekit/compare/v0.1.1...v0.1.2) - 2026-12-13

### Features

- read piped input for --encode, --decode and the TUI ([#51](https://github.com/Necrom4/morsekit/pull/51))

## [0.1.1](https://github.com/Necrom4/morsekit/compare/v0.1.0...v0.1.1) - 2026-12-11

### Bug fixes

- *(playback)* keep Morse steps on schedule
- *(tui)* fall back to text when the keyboard probe fails
- *(cli)* accept encode/decode string inputs starting with a dash
- select a supported default input mode
- *(translation)* remove multi-whitespace as word gap handling
- move cursor to document boundaries
- *(docs.readme)* render configuration tip quote correctly ([#42](https://github.com/Necrom4/morsekit/pull/42))

### Documentation

- *(readme)* update screenshot
- *(readme)* big cleanup
- *(stderr)* shorter Kitty keyboard protocol error explanation
- *(readme)* document text-to-Morse mode, paste, and CLI flags
- *(readme)* add usage section ([#41](https://github.com/Necrom4/morsekit/pull/41))

### Features

- *(ui)* move meter to its own area
- single notification state
- *(ui)* explain unsupported Morse mode switches
- *(ui)* increase height of result panel
- *(ui)* dim bottom border
- preserve line breaks in Morse translation
- support multiline text editing
- add text-to-Morse mode, audio playback, paste, and CLI flags

### Refactoring

- *(tui)* remove redundant bracketed paste guard state
- *(input)* reuse Morse tokens and existing paste boundaries
- *(ui)* extract meter and panel title helpers
- extract playback logic into a module
- *(ui)* share panel layout calculations
- move ui logic out of main
- derive Morse-mode text from its input
- make each mode own its input state

### Style

- *(ui)* add curved border around mode text
- *(ui)* move Tab hint to Key Hint on bottom bar
- *(ui)* uniformize key hint format and colors
- *(ui)* remove "Playing ..." key hint

### Tests

- cover translation state transitions

## [0.1.0](https://github.com/Necrom4/morsekit/releases/tag/v0.1.0) - 2026-12-06

### Bug fixes

- scroll overflowing panels to latest content ([#33](https://github.com/Necrom4/morsekit/pull/33))
- *(audio)* show a clear error when no audio device exists
- *(cli)* reject word gap smaller than letter gap
- *(cli)* force pitch range
- *(ui)* discard pending key events on exit
- *(ui)* keep output within terminal bounds
- *(cli)* improve thresholds descriptions and add value_parser
- *(audio)* do not create DeviceSink when using `mute` flag
- *(translation)* distinguish unknown Morse sequences from question marks
- quit after key release
- *(terminal)* make room for translation at window bottom
- redraw on key release
- *(audio)* suppress shutdown message
- restore keyboard settings on exit
- propagate audio output errors
- *(timing)* derive dot and dash threshold from WPM
- quit on ctrl-c even when other modifiers are held
- correctly exit raw_mode in any situation
- ignore non-press key events
- *(init.sh)* remove env/ folder before creating it again to clean up

### Build

- *(deps)* use crossterm through ratatui
- *(deps)* add ratatui
- *(deps)* add clap
- *(deps)* add rodio
- *(deps)* add crossterm

### CI

- verify minimum supported Rust version
- prepare release workflow

### Documentation

- install morsekit from crates.io
- add Homebrew install method
- *(readme)* add more requirements
- *(readme)* link CONTRIBUTING.md
- add CONTRIBUTING.md
- prepare README for release
- *(ui)* use correct term for key morse signing key description
- add a README.md
- add Alphabet training mode TODO
- complete Translate Text Training mode TODO

### Features

- *(ui)* add meter bar for visual feedback on keypress and release ([#34](https://github.com/Necrom4/morsekit/pull/34))
- add cursor ([#28](https://github.com/Necrom4/morsekit/pull/28))
- *(ui)* copy the text to the clipboard
- *(ui)* warn when the terminal is too small
- *(ui)* delete the last word with backspace
- *(ui)* fail with a clear error when key releases are unsupported
- *(ui)* render with ratatui
- *(ui)* add line titles
- *(cli)* allow defining dah, letter, and word thresholds through flags
- *(cli)* allow frequency setting through flag
- *(translation)* add ITU punctuation symbols
- *(cli)* add mute flag
- *(cli)* add version flag
- *(cli)* allow setting WPM with a flag
- update translation after letter gaps
- *(translation)* display decoded Morse below input
- add audio on key press
- *(timing)* add letter and word gaps
- print dits and dahs based on spacebar hold time
- quit with Esc
- print directly as typing
- read and print chars on enter
- *(translation-mode)* add compare_txt() and writing to output_buffer
- *(translation-mode)* add play_txt function
- *(translation-mode)* git-ignore text.txt
- *(translation-mode)* add menu and normalize_txt functions
- add Reset button
- print Speed
- print Table
- first version

### Maintenance

- add package metadata to Cargo.toml
- remove unused line strings
- *(dev)* configure mise and hk checks
- *(dev)* pin Rust version to 1.99
- add MIT License
- rename package to morsekit
- *(dev)* configure Rust tools with mise
- initialize Rust project with Cargo
- clean repo for new start
- change print_table to vertical order
- improve table

### Other

- Add screenshot to README
- add sound
- Initial commit

### Performance

- *(rendering)* queue crossterm commands before flushing stdout
- *(rendering)* append characters at the end of the line
- *(translation)* translate one morse letter at a time
- *(translation)* initialize Morse table once
- improve timing

### Refactoring

- represent keying as a single state ([#32](https://github.com/Necrom4/morsekit/pull/32))
- name audio layout and timing constants ([#31](https://github.com/Necrom4/morsekit/pull/31))
- rename buffers and decode function
- organize definitions and Morse table
- remove unnecessary mute variable definition
- rename variables to better names
- store morse code in string variable
- lock stdout for terminal output
- use match for KeyCode check
- use let-else to skip non-key events

### Reverts

- Revert "feat: update translation after letter gaps"

### Tests

- *(unit)* argument definitions are consistent
- *(integration)* add flag-related tests
- *(cli)* add argument parsing coverage
- *(unit.translation)* cover Morse lookup and invalid input
