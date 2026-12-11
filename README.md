# morsekit

A terminal CLI kit for morse code.

<img width="864" height="542" alt="Screenshot 2026-12-05 at 13 19 13_cropped" src="https://github.com/user-attachments/assets/c9df7eba-3fe2-46cd-9674-07612f7f4b6c" />

## Features

- Live morse keying with audio and visual feedback.
- Morse ↔ Text translation.
- Play back translated Morse code audio.

## Requirements

- Terminal supporting the [Kitty keyboard protocol](https://sw.kovidgoyal.net/kitty/keyboard-protocol/) (required for morse keying).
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

Open `morsekit` in its default `morse -> text` TUI mode (or `text -> morse` for terminals that do not support keying instead).

```sh
morsekit
```

> [!TIP]
> See `morsekit --help`, for other available modes and configuration.

## Contributing

Contributions are more than welcome, see [CONTRIBUTING.md](./CONTRIBUTING.md).
