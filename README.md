# morsekit

A terminal Morse code keyer with live translation

<img width="864" height="542" alt="Screenshot 2026-12-05 at 13 19 13_cropped" src="https://github.com/user-attachments/assets/c9df7eba-3fe2-46cd-9674-07612f7f4b6c" />

## Requirements

Your terminal must support key press and release events. Run it in a compatible
terminal such as kitty; some embedded terminals (neovim, tmux) do not forward
key releases.

## Install

Install from GitHub with Cargo:

```sh
cargo install --git https://github.com/necrom4/morsekit.git
```

Or run it from a clone:

```sh
cargo run --release
```
