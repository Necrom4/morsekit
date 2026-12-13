# morsekit

A terminal CLI kit for morse code.

<img width="922" height="604" alt="morsekit" src="https://github.com/user-attachments/assets/832a4ef1-5af7-448f-95c4-d516a49c7ec8" />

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

**Start the TUI**

Morse mode is the default when the terminal supports keying; otherwise, text mode is used.

```sh
morsekit
```

Choose text mode explicitly:

```sh
morsekit --mode text
```

**Translate from the command line**

Pass input as an argument or pipe it in:

```sh
morsekit --decode ".... . .-.. .-.. ---"
echo ".... . .-.. .-.. ---" | morsekit --decode
```

> [!TIP]
> See `morsekit --help`, for other available modes and configuration.

## Contributing

Contributions are more than welcome, see [CONTRIBUTING.md](./CONTRIBUTING.md).
