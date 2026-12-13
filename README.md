# Cigar

A terminal text editor written in Rust, with Emacs-inspired buffers,
minibuffer commands and major modes.

This is my personal editor. The keybindings are the ones I like and are mostly
not configurable. It is public for anyone who wants to look around, borrow
something or fork it.

## Features

- Multiple cursors, regex cursors, expand-region, macros and splits
- Tree-sitter highlighting
- LSP completion, diagnostics, hover, definitions and inlay hints
- Dired-style file manager with previews and archive support
- Magit-style Git status, diff, hunk, branch, stash and blame views
- Fuzzy find, project search, a Markdown agenda and an embedded terminal

## Build and run

Requires a recent stable Rust toolchain (edition 2024) and a C compiler.

```sh
cargo build --release --locked
./target/release/cigar [PATH]
```

`cigar --health` reports which language servers it can find.

Press `F1` inside the editor for the keybinding manual, or read
[KEYBINDINGS.md](KEYBINDINGS.md).

## Configuration

Press `g` in dired, then a key, to jump to a directory. Those keys are read from
`~/.config/cigar/keybindings`:

```text
# key = directory
h = ~
d = ~/Documents
D = ~/Downloads

# Categories offered for agenda tasks (default: General)
agenda-categories = General, Errands, Work
```

Two environment variables move the agenda and notes files:

| Variable | Default on Linux |
| --- | --- |
| `CIGAR_AGENDA_PATH` | `~/Documents/agenda.md` |
| `CIGAR_NOTES_DIR` | `~/Documents/Notes` |

## Project layout

`src` holds the shared `cigar_core` library and the terminal frontend.
`crates/cigar-gui` is an experimental Iced frontend. See
[ARCHITECTURE.md](ARCHITECTURE.md) for more.

## License

[MIT](LICENSE)
