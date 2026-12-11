# morsekit

A terminal Morse code keyer with live translation.

<img width="864" height="542" alt="Screenshot 2026-12-05 at 13 19 13_cropped" src="https://github.com/user-attachments/assets/c9df7eba-3fe2-46cd-9674-07612f7f4b6c" />

## Features

- Live morse keying with audio feedback.
- Live Morse -> Text and Text -> Morse translation (switch with `Tab` on supported terminals, or launch with `--mode text`).
- Paste Morse code or plain text directly into the active input panel.
- Play back translated Morse code audio (`Enter` / `Ctrl-P`).
- CLI one-shot translation (`--encode` / `--decode`).
- Copy result (`Ctrl-Y`).

## Requirements

- Terminal support for key press and release events is required for Morse input (nvim/tmux inside a supported terminal will not work).
- Rust 1.95 or newer when installing with Cargo or building from source.
- ALSA development headers for sound on Linux (e.g. `libasound2-dev` on Debian and Ubuntu).

## Install

**Homebrew**

```sh
brew install necrom4/tap/morsekit
```

**Cargo**

```sh
cargo install morsekit
```

**Build from source**

```sh
git clone https://github.com/necrom4/morsekit.git
cd morsekit
cargo run --release
```

## Usage

1. Run `morsekit` (or `morsekit --mode text` to start in Text -> Morse mode).

> [!TIP]
> See `morsekit --help` to configure WPM, pitch, mode, or use `--encode` / `--decode` for one-shot CLI translation.

2. Press the Space bar to start keying in Morse -> Text mode, or press `Tab` to switch to Text -> Morse mode and type directly.
3. Your input appears in the upper box, and its translation in the bottom one.
4. In Text -> Morse mode, use the arrow keys to navigate and `Enter` to insert a newline. Press `Ctrl-P` to play or stop the translated Morse audio.

## Roadmap

- [x] Text -> Morse translation.
- [x] Play audio of morse translation result.
- [ ] Morse code table pop up.
- [ ] Double paddle input.
- [ ] CLI translation and modes.

## Contributing

Contributions are more than welcome, see [CONTRIBUTING.md](./CONTRIBUTING.md).
