# Cigar Keybindings

## Core
- `Ctrl+Q`: Quit (prompts for unsaved buffers)
- `Ctrl+S`: Save current buffer
- `Ctrl+X` / `Ctrl+C` / `Ctrl+V`: Cut / copy / paste
- `Ctrl+Z`: Undo
- `Ctrl+Shift+Z`: Redo
- `Alt+X` or `F4`: Open command minibuffer
- `F5`: Close split and keep the focused pane
- `F8`: Kill-buffer picker (tag buffers, then close with save prompts for unsaved)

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
- `Alt+Up` / `Alt+Down`: Add cursor above / below (repeat to keep extending)
- `Ctrl+Alt+L`: Clear secondary cursors
- `Ctrl+Alt+N`: Expand region

## Macros
- `Ctrl+Alt+V`: Toggle macro recording (start/stop)
- `Ctrl+Alt+G`: Run recorded macro

## Leader Chord
Press `Ctrl+Alt+C`, then one of:
- `Ctrl+Alt+C`: Buffer picker (`consult-buffer`)
- `c`: Find file (`consult-find`)
- `r`: Ripgrep picker (`consult-ripgrep`)
- `s`: Regex multi-cursor prompt
- `Shift+S`: Add cursors on each line in current selection
- `l`: Goto-line number prompt
- `h`: Horizontal split
- `v`: Vertical split
- `Left` / `Right`: Move focus between vertical split panes
- `Up` / `Down`: Move focus between horizontal split panes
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
- Buffer-close picker: `Space` toggles close-tag, `Enter` closes tagged buffers, `!` starts force-close flow
- Buffer-close save prompt: `y` save+close, `n` close without saving, `c` cancel remaining closes
- Confirm prompts use typed answers: `y/n`, `y/n/c`, or `y/n/a/c` depending on prompt
