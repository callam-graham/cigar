# Cigar Keybindings

## Core
- `Ctrl+Q`: Quit (prompts for unsaved buffers)
- `Ctrl+S`: Save current buffer
- `Ctrl+X` / `Ctrl+C` / `Ctrl+V`: Cut / copy / paste
- `Ctrl+Z`: Undo
- `Ctrl+Shift+Z`: Redo
- `Alt+X` or `F4`: Open command minibuffer

## Navigation and Selection
- `Left` / `Right` / `Up` / `Down`: Move cursor
- `Shift` + movement key: Extend selection
- `Ctrl+Left` / `Ctrl+Right`: Move by word
- `Home` / `End`: Move to line start/end
- `PageUp` / `PageDown`: Move by half page
- `F3`: Center screen on current cursor line

## Jump / Avy-style
- `F2` or `Alt+;`: Jump-to-char flow
- `F1` or `Alt+\\`: Jump-to-line flow
- Jump overlays use numeric hints generated from `1-9` (no letter hints)

## LSP and Diagnostics
- `Alt+.`: Go to definition
- `Alt+/`: Completion
- `Alt+K`: Hover
- `Alt+N` / `Alt+P`: Next / previous diagnostic

## Marks and Multi-cursor
- `Ctrl+Space`: Push mark
- `Ctrl+Alt+D`: Mark picker
- `Alt+Up` / `Alt+Down`: Add cursor above / below
- `Ctrl+Alt+L`: Clear secondary cursors
- `Ctrl+Alt+N`: Expand region

## Leader Chord
Press `Ctrl+Alt+C`, then one of:
- `Ctrl+Alt+C`: Buffer picker (`consult-buffer`)
- `c`: Find file (`consult-find`)
- `r`: Ripgrep picker (`consult-ripgrep`)
- `s`: Regex multi-cursor prompt
- `l`: Goto-line number prompt
- `Ctrl+Z`: LSP go-to-definition
- `PageUp`: Jump to top of file
- `PageDown`: Jump to end of file
- `Esc`: Cancel leader

## Minibuffer
- `Enter`: Accept current input/selection
- `Esc`: Cancel minibuffer (or cancel confirmation)
- `Backspace`: Delete one input character
- `Up` / `Down`: Navigate candidates
- `Tab`: Complete with selected candidate
- Buffer-close picker: `Space` toggles close-tag, `!` starts force-close flow
- Confirm prompts use typed answers: `y/n` or `y/n/a/c` depending on prompt
