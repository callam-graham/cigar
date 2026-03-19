# Cigar Keybindings

## Core
- `Ctrl+Q`: Quit (prompts for unsaved buffers)
- `Ctrl+S`: Save current buffer
- `Ctrl+X` / `Ctrl+C` / `Ctrl+V`: Cut / copy / paste
- `Ctrl+Z`: Undo
- `Ctrl+Shift+Z`: Redo
- `Alt+X` or `F4`: Open command minibuffer
- `F7`: Open a terminal buffer
- `Ctrl+Alt+Shift+D`: Open dired in the current working directory
- `Ctrl+Alt+Z`: Comment the current line using a file-type-aware comment token (fallback `#`)
- `F5`: Close split and keep the focused pane
- `F8`: Kill-buffer picker (tag buffers, then close with save prompts for unsaved)
- `M-x dired`: Open dired command (same behavior as `Ctrl+Alt+Shift+D`)

## Major Modes
- `Text` mode: Existing editing keybindings and text operations
- Markdown files do not auto-pair single quotes
- In markdown files, pressing `Enter` on a `-` list item continues the list; pressing `Enter` on an empty `-` item exits the list
- `Dired` mode: Directory browser as a normal text buffer
- `Agenda` mode: Markdown-backed task summary sourced from `~/Notes/agenda.md`
- `Terminal` mode: Built-in shell buffer backed by a PTY on Linux and ConPTY on Windows
- Universal bindings in all major modes: `F2`, `F3`, `F4`, `F5`, plus consult flows (`consult-buffer`, `consult-find`, `consult-ripgrep`, `consult-line`, `consult-mark`)
- `M-x new-note`: Create and open a timestamped markdown note in `~/Notes`

## Navigation and Selection
- `Left` / `Right` / `Up` / `Down`: Move cursor
- `Shift` + movement key: Extend selection
- `Ctrl+Left` / `Ctrl+Right`: Move by word
- `Home` / `End`: Move to line start/end
- `PageUp` / `PageDown`: Move by half page
- `F3`: Center screen on current cursor line

## Dired Mode
- `Left`: Move to parent directory
- `Right` or `Enter`: Open selected file, or enter selected directory
- `Up` / `Down` / `PageUp` / `PageDown`: Move between dired rows
- `Space`: Toggle mark on selected entry
- `c`: Copy selected filename(s) to clipboard text
- `Shift+C`: Copy selected full path(s) to clipboard text
- `.`: Toggle hidden dotfiles visibility
- `t`: Toggle details columns (size + last modified date)
- `Ctrl+C`: Stage marked entries (or current entry) for copy
- `Ctrl+X`: Stage marked entries (or current entry) for move
- `Ctrl+V`: Paste staged entries into current dired directory
- `Shift+D`: Delete marked entries (or current entry) recursively, with confirmation
- `r`: Rename current entry (prompts for new filename)
- `a`: Add entry (creates file; trailing `/` creates directory)
- `f`: Filter visible entries by regex in the minibuffer; updates live while typing
- `z`: Archive marked entries (or current entry) into a `.zip` file with confirmation
- `Shift+Z`: Archive marked entries (or current entry) into a `.tar.gz` file with confirmation
- `g`: Dired goto leader popup
  - On Windows:
  - `g h`: home directory
  - On Linux:
  - `g .`: `~/.dotfiles`
  - `g p`: `~/Projects`
  - `g d`: `~/Documents`
  - `g o`: `~/Documents/Obsidian`
  - `g h`: `~`
  - `g s`: `/mnt/ssd1`
  - `g n`: `/mnt/data1`
  - `g Shift+D`: `~/Downloads`
  - `g c`: `~/Projects/cigar`
  - `g t`: `~/Projects/project`
- Only one dired buffer is kept open at a time (opening another reuses it)
- `consult-ripgrep` / `consult-find` run relative to the current dired directory

## Agenda Mode
- Tasks are read from `~/Notes/agenda.md`
- If the agenda file does not exist, opening/capturing prompts to create it
- The agenda summary is grouped by category with a header for each category
- Refreshing agenda (`g`) rebuilds the summary from pending tasks in `agenda.md`
- Toggling a task done keeps it visible in the current summary until refresh/reopen
- `Up` / `Down` / `PageUp` / `PageDown`: Move between agenda rows
- `Enter`: Open `agenda.md` at the selected task
- `t`: Toggle selected task between done and pending
- `d`: Edit due date via calendar popup (`Backspace` clears it)
- `c`: Edit category
- `e`: Edit description
- `l`: Follow the task link, if present
- `g`: Refresh the agenda summary
- `a`: Start task capture from agenda mode

## Terminal Mode
- `M-x terminal`: Open a shell in the current working directory
- On Linux, `M-x terminal` prefers `nu` when the `nu` command is available; otherwise it falls back to the normal default shell
- Most keys are sent directly to the terminal process instead of editing the buffer
- Reserved editor keys in terminal buffers: `Alt+X`, `F4`, `F5`, `F7`, `F8`, `Ctrl+Q`
- `Ctrl+Shift+V`: Paste the editor clipboard into the terminal
- Terminal buffers are not file-backed and cannot be saved

## Jump / Avy-style
- `F2` or `Alt+;`: Jump-to-char flow
- `Ctrl+Alt+'`: Jump-to-line flow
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
- `a`: Open agenda summary
- `k`: Capture agenda task
- `n`: Create a new timestamped markdown note in `~/Notes`
- `Ctrl+Alt+C`: Buffer picker (`consult-buffer`)
- `c`: Find file (`consult-find`)
- `r`: Ripgrep picker (`consult-ripgrep`)
- `s`: Regex multi-cursor prompt
- `Shift+S`: Add cursors on each line in current selection
- `l`: Goto-line number prompt
- `Shift+N`: Toggle line numbers (`off` -> `relative` -> `absolute`)
- `Home`: Move to first non-whitespace column on the current line
- `h`: Horizontal split
- `v`: Vertical split
- `Left` / `Right`: Move focus between vertical split panes
- `Up` / `Down`: Move focus between horizontal split panes
- `Ctrl+Z`: LSP go-to-definition
- `PageUp`: Jump to top of file
- `PageDown`: Jump to end of file
- `Esc`: Cancel leader

## Commands
- `M-x agenda`: Open agenda summary
- `M-x agenda-capture`: Capture a task into `~/Notes/agenda.md`
- `M-x new-note`: Create and open a timestamped markdown note in `~/Notes`
- `M-x terminal`: Open a terminal buffer using the default shell

## Minibuffer
- `Enter`: Accept current input/selection
- `Esc`: Cancel minibuffer (or cancel confirmation)
- `Backspace`: Delete one input character
- `Up` / `Down`: Navigate candidates
- `Tab`: Complete with selected candidate
- Buffer-close picker: `Space` toggles close-tag, `Enter` closes tagged buffers, `!` starts force-close flow
- Buffer-close save prompt: `y` save+close, `n` close without saving, `c` cancel remaining closes
- Confirm prompts use typed answers: `y/n`, `y/n/c`, or `y/n/a/c` depending on prompt

## Calendar Minibuffer
- Used for agenda due-date capture/edit flows inside the minibuffer area
- `Left` / `Right`: Move one day
- `Up` / `Down`: Move one week
- `PageUp` / `PageDown`: Move one month
- `Home`: Jump to today
- `Enter`: Accept selected date
- `Backspace` / `Delete`: Clear the due date
- `Esc`: Cancel the popup
