# morsekit

A terminal Morse code keyer with live translation.

<img width="864" height="542" alt="Screenshot 2026-12-05 at 13 19 13_cropped" src="https://github.com/user-attachments/assets/c9df7eba-3fe2-46cd-9674-07612f7f4b6c" />

## Features

- Live morse keying with audio feedback.
- Live translation of keyed input.
- Copy result.

## Requirements

- Terminal support for key press and release events (nvim/tmux inside a supported terminal will not work).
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

1. Run `morsekit`.

   > [!TIP] Configuration
   > See `morsekit --help` to configure WPM, pitch and more.

2. Press the Space bar to start keying.
3. Your input appears in the upper box, and its translation in the bottom one.

## Roadmap

- [ ] Text -> Morse translation.
- [ ] Play audio of morse translation result.
- [ ] Morse code table pop up.
- [ ] Double paddle input.
- [ ] CLI translation and modes.

## Contributing

Contributions are more than welcome, see [CONTRIBUTING.md](./CONTRIBUTING.md).
