# Cigar Keybindings

## Core
- `Ctrl+Q`: Quit (prompts for unsaved buffers)
- `Ctrl+S`: Save current buffer
  - If the file changed on disk since it was opened, a prompt offers `y` overwrite, `r` reload (undoable) or `n` cancel
  - The result, including any failure, is shown in the status box title
- `Ctrl+X` / `Ctrl+C` / `Ctrl+V`: Cut / copy / paste
- `M-x copy-to-system-clipboard`: Copy the current selection (or the whole buffer when nothing is selected) to the OS clipboard
- `M-x paste-from-system-clipboard`: Paste from the OS clipboard at point
- The terminal frontend uses native desktop clipboard access, retaining clipboard ownership while Cigar is running. Clipboard helper programs are a fallback; failures are shown in the status line with their diagnostic details.
- `Ctrl+Z`: Undo
- `Ctrl+Shift+Z`: Redo
- `Alt+X` or `F4`: Open command minibuffer
- `F1`: Open the built-in keybinding manual in a read-only `*keybindings*` buffer
- `Ctrl+F`: `consult-line` jump-to-line picker; highlights the selected preview line in the editor
- `F6`: Open the git status porcelain for the current repository
- `F7`: Open a terminal buffer
- `Ctrl+Alt+Shift+D`: Open dired in the current working directory
- `Ctrl+Alt+Z`: Toggle a comment on the current line using a file-type-aware comment token (fallback `#`)
- `F5`: Close split and keep the focused pane
- `F8`: Kill-buffer picker (tag buffers, then close with save prompts for unsaved)
- `M-x dired`: Open dired command (same behavior as `Ctrl+Alt+Shift+D`)

## Structural Line Editing
All structural line commands work in `Text` mode only, act on the selected line
span (or the cursor line when there is no selection), and are a single undo step.
- `Ctrl+Shift+D`: Duplicate the current line or the selected lines below themselves
- `Ctrl+Shift+K`: Delete the current line or the selected lines
- `Alt+Shift+Up` / `Alt+Shift+Down`: Move the current line or the selected lines up / down
- `Tab` (with an active selection): Indent the selected lines by one indent unit
- `Shift+Tab`: Dedent the current line or the selected lines by one indent unit
- `Ctrl+Alt+Z`: Comment or uncomment the current line or the selected lines using a
  file-type-aware comment token (fallback `#`); the region is uncommented only when
  every non-blank line in it is already commented
- The indent unit is inferred from the indentation above the region (a tab wins over
  spaces), falling back to the file-type preference and then to four spaces
- Blank lines are skipped when indenting and commenting, and keep their position
- Equivalent commands: `M-x duplicate-line`, `M-x delete-line`, `M-x move-line-up`,
  `M-x move-line-down`, `M-x indent-region`, `M-x dedent-region`, `M-x comment-region`
- The `Ctrl+Shift+...` bindings need a terminal that reports `Shift` together with
  `Ctrl` (the same requirement as the existing `Ctrl+Shift+Z` redo binding); the
  `M-x` commands always work

## Git Gutter
- Text buffers backed by a file inside a git repository show a change marker column
  (marker plus one separator column) between the line numbers and the text
- `+` added line, `~` modified line, `_` one or more lines deleted at that seam
- The baseline is the committed `HEAD` blob, falling back to the staged index blob for
  files that exist only in the index; untracked and binary files get no gutter
- Markers are computed on a background worker against the in-memory buffer text, so
  they update as you type without blocking the UI
- `M-x git-gutter`: Toggle the gutter on/off for all text buffers
- `M-x git-gutter-next-hunk` / `git-gutter-previous-hunk`: Jump between changed hunks
- `M-x git-gutter-stage-hunk` / `git-gutter-unstage-hunk`: Update the index for the saved hunk at point
- `M-x git-gutter-revert-hunk`: Confirm and restore the saved worktree hunk at point
- Conflict commands: `git-conflict-next`, `git-conflict-accept-ours`,
  `git-conflict-accept-theirs`, `git-conflict-accept-current`, and
  `git-conflict-mark-resolved`; accepting is undoable, while marking resolved saves and stages only after all markers are gone
- `M-x git-blame`: Open blame for the current saved file
- No gutter is shown in terminal, dired, agenda, git status, or git diff buffers

## Major Modes
- `Text` mode: Existing editing keybindings and text operations
- Markdown files do not auto-pair single quotes
- Terminal paste (bracketed paste) inserts text verbatim: typed `(`/`[` still auto-pair, but pasted text never triggers pairing
- In markdown files, pressing `Enter` on a `-` list item continues the list; `- [ ]` and `- [x]` continue as a new `- [ ]` todo item; pressing `Enter` on an empty `-` item exits the list
- `Dired` mode: Directory browser as a normal text buffer
- `Agenda` mode: Markdown-backed task summary sourced from `~/Documents/agenda.md` on Linux and `~/Notes/agenda.md` on Windows
- `Git Status` mode: Magit-style repository status buffer backed by `gix`
- `Keybindings` mode: Read-only manual listing every binding and command
- `Terminal` mode: Built-in shell buffer backed by a PTY on Linux and ConPTY on Windows
- Universal bindings in all major modes: `F2`, `F3`, `F4`, `F5`, plus consult flows (`consult-buffer`, `consult-find`, `consult-ripgrep`, `consult-line`, `consult-mark`)
- `M-x new-note`: Create and open a timestamped markdown note in `~/Documents/Notes` on Linux and `~/Notes` on Windows, with an optional title appended to the filename and front matter added to the file

## Navigation and Selection
- `Left` / `Right` / `Up` / `Down`: Move cursor
- `Shift` + movement key: Extend selection
- `Ctrl+Left` / `Ctrl+Right`: Move by word
- `Ctrl+Alt+Left` / `Ctrl+Alt+Right`: Move to the end of the previous / next word
- `Home` / `End`: Move to line start/end
- `PageUp` / `PageDown`: Move by half page and center the screen on the cursor (clamped at file boundaries)
- `F3`: Center screen on current cursor line
- `Esc`: Clear the active selection (after closing hover/diagnostics popups and secondary cursors)

Page movement also centers the cursor in dired, agenda, git status/diff/blame, and the keybinding manual. Terminal scrollback and calendar page keys retain their mode-specific behavior.

## Dired Mode
- `Left`: Move to parent directory
- `Backspace`: Step back through the directories visited this session (breadcrumb trail), restoring the entry that was selected in each; directories that no longer exist are skipped
- `Right` or `Enter`: Open selected file, or enter selected directory
- `Up` / `Down` / `PageUp` / `PageDown`: Move between dired rows
- `?`: Open the dired mode help popup
- `Space`: Toggle mark on selected entry and advance to the next entry (stays on the last row when already there)
- `c`: Copy selected filename(s) to clipboard text
- `Shift+C`: Copy selected full path(s) to clipboard text
- `.`: Toggle hidden dotfiles visibility
- `t`: Toggle details columns (size + last modified date)
- `s`: Toggle file sort between modified-date order and alphabetical order; directories stay first and stay alphabetized
- `Ctrl+C`: Stage marked entries (or current entry) for copy
- `Ctrl+X`: Stage marked entries (or current entry) for move
- `Ctrl+V`: Paste staged entries into current dired directory
- `Shift+D`: Delete marked entries (or current entry) recursively, with confirmation
- `r`: Rename current entry (prompts for new filename)
- `a`: Add entry (creates file; trailing `/` creates directory)
- `f`: Filter visible entries by regex in the minibuffer; updates live while typing, the active filter is shown in the status bar, and `Esc` restores the previous filter
- `z`: Archive marked entries (or current entry) into a `.zip` file with confirmation
- `Shift+Z`: Archive marked entries (or current entry) into a `.tar.gz` file with confirmation
- `g`: Dired goto leader popup
  - Directories come from `~/.config/cigar/keybindings` (`%USERPROFILE%\.config\cigar\keybindings` on Windows), one `key = directory` per line:

    ```text
    # Lines starting with # are comments. Keys are single, case-sensitive characters.
    h = ~
    d = ~/Documents
    D = ~/Downloads
    ```

  - Directories must be absolute or start with `~/`
  - The file is reread each time the popup opens; invalid lines are listed in the popup
  - Without the file, only `g h` (home directory) is bound
- Only one dired buffer is kept open at a time (opening another reuses it)
- The visit trail records every directory change (entering, parent, goto), holds the last 64, and is not rewound by stepping back
- Dired shows a preview pane on the right for the highlighted file or directory contents
- Very large files and common binary/archive/media files are skipped by the preview pane
- `consult-ripgrep` / `consult-find` run relative to the current dired directory

## Agenda Mode
- Tasks are read from `~/Documents/agenda.md` on Linux and `~/Notes/agenda.md` on Windows
- If the agenda file does not exist, opening/capturing prompts to create it
- The agenda opens in weekly view: Monday–Sunday sections show tasks due on each date, including empty days; today is marked
- Global view lists all pending tasks grouped by category, including undated tasks and tasks due outside the displayed week
- The chosen view and displayed week survive refreshes, task edits and reopening the agenda buffer
- Refreshing agenda (`g`) rebuilds the summary from pending tasks in `agenda.md`
- If a task was changed or removed in the file since the summary was built, toggling or editing it is refused until a refresh
- Toggling a task done keeps it visible in the current summary until refresh/reopen or a view change
- `Up` / `Down` / `PageUp` / `PageDown`: Move between agenda rows
- `Enter`: Open `agenda.md` at the selected task
- `t`: Toggle selected task between done and pending
- `d`: Edit due date via calendar popup (`Backspace` clears it)
- `c`: Edit category
  - Categories come from one line in `~/.config/cigar/keybindings`; without it only `General` is offered:

    ```text
    agenda-categories = General, Errands, Work
    ```

- `e`: Edit description
- `l`: Follow the task link, if present
- `g`: Refresh the agenda summary
- `v`: Toggle weekly / global view (switching back to weekly shows the current week)
- `[` / `]`: Previous / next week in weekly view
- `.`: Show the current week
- `a`: Add a new task directly from agenda mode; no source buffer or selection is required
- New tasks prompt for description, due date (`Backspace` clears), category and priority. Choose a category with arrows and `Enter`, type its name, or use `Tab` completion. Blank input without an explicit choice leaves the category unset; editing a category to blank clears it.
- `?`: Open the agenda mode help popup

## Terminal Mode
- `M-x terminal`: Open a shell in the current working directory
- On Linux, `M-x terminal` prefers `nu` when the `nu` command is available; otherwise it falls back to the normal default shell
- Most keys are sent directly to the terminal process instead of editing the buffer
- Reserved editor keys in terminal buffers: `Alt+X`, `F4`, `F5`, `F7`, `F8`, `Ctrl+Q`
- `Ctrl+Left` / `Ctrl+Right`: Send word-backward / word-forward movement to the terminal
- `Ctrl+Shift+V`: Paste the editor clipboard into the terminal
- `Ctrl+Shift+C`: Copy the scrollback selection, or the visible screen when nothing is
  selected, into both the editor clipboard and the OS clipboard
- `Ctrl+Shift+Up` (or `M-x terminal-scrollback`): Enter scrollback navigation mode
- Terminal buffers are not file-backed and cannot be saved

### Terminal Scrollback Mode
While scrollback is active every key is handled by the editor, so navigation never
reaches the running program. The reserved editor keys above still work, and the
status line shows `SCROLLBACK`.
- `Up` / `Down`: Move the scrollback cursor one row
- `PageUp` / `PageDown`: Move the scrollback cursor one screen
- `Home` / `End`: Jump to the oldest / newest scrollback row
- `v`: Start or clear a row selection anchored at the scrollback cursor
- `c`, `Ctrl+Shift+C` (or `M-x terminal-copy`): Copy the selection, or the visible
  screen when nothing is selected, to the editor and OS clipboards
- `Esc` or `q`: Return to live terminal input
- Any other key re-shows the scrollback hint instead of being forwarded to the shell
- The scrollback cursor row is highlighted for orientation; only `v` starts a real
  selection, so `c` without `v` still copies the visible screen
- The viewport is frozen while scrollback is open: new shell output keeps arriving but
  does not scroll the view away from where you are reading
- Rows are addressed in the same coordinate space the terminal renders with, so the
  selection can span scrollback and the live screen
- Limitation: the scrollback ring is bounded, so very old rows are dropped while
  scrollback is open and row indices shift with them

## Git Status Mode
- `M-x git-status`: Open the git porcelain for the repository containing the current file/directory
- `F6`: Open or refresh the current repository git status buffer
- Header shows current branch plus upstream/tracking status when configured
- `Up` / `Down` / `PageUp` / `PageDown`: Move between git status rows
- `Enter`: Open the file on the current change row, preview the selected stash or commit-like row, or confirm checkout of the selected branch row
- `?`: Open the git status mode help popup
- `Tab`: Collapse or expand the section under the cursor
- `Shift+Tab`: Collapse or expand all sections
- `g`: Refresh repository status
- `n` / `p`: Jump to the next / previous visible section
- `s`: Stage the current item, or confirm staging all unstaged paths from the `Unstaged` section header
- `u`: Unstage the current file item, or confirm applying the selected stash row
- `k`: Discard the current file item, with confirmation. Staged changes are kept; untracked files are deleted, but never a directory containing another Git repository
- `c`: Start a commit flow
- `Shift+C`: Open the git commit actions popup
- `A`: Amend `HEAD` from the selected latest commit row
- `b`: Open the git branch actions popup
- `Shift+P`: Open the git remote actions popup
- Branch popup:
  - `b`: Open a fuzzy-searchable minibuffer list of local branches and checkout the selected branch
  - `n`: Create a branch from `HEAD` and check it out
  - `m`: Merge the selected branch into the current branch
  - `p`: Checkout the previous branch from `HEAD` reflog history
  - `k`: Delete the selected non-current branch, with confirmation
- Remote popup:
  - `p`: Push the current branch using the configured upstream; HTTP(S) remotes prompt for a username and masked password
  - `l`: Pull the current branch from upstream using `git pull --ff-only`; HTTP(S) remotes prompt for a username and masked password
- `z`: Start a confirmed stash flow on file rows, or confirm popping `stash@{0}` on the selected top stash row
- `x` on a stash: Confirm permanently dropping the selected stash
- `Shift+B` on a stash: Name and confirm a new branch created from the stash base; the stash is applied and dropped only on success
- `/`: Search commit messages case-insensitively across all refs; results appear in a reusable `Log Search` section (up to 100 commits)
- `d`: Preview a diff for the current change, stash row, or commit-like row
- Recent branches are shown from `HEAD` reflog history and can be checked out like normal branch rows
- Commit-like rows are shown in both `Recent Commits` and `HEAD Reflog` sections
- Current limitation: stash apply/pop require a clean repository and the current `HEAD` to match the stash base; branch-from-stash uses Git's native checkout/apply flow
- Destructive Git confirmations show the repository, the current branch (or the detached/unborn `HEAD` it is on), affected files, and the specific loss/overwrite risk before accepting `y`
- Stash confirmations additionally name the stash being acted on — index, object id, message, and base commit — and list only the paths that stash carries; if the stash cannot be read, the prompt says so instead of showing an empty file list

## Git Diff Mode
- Opened from git status via `d`, or `Enter` on a stash or commit-like row
- `?`: Open the git diff mode help popup
- `Up` / `Down` / `PageUp` / `PageDown`: Move through the diff
- `n` / `p`: Jump to the next / previous diff hunk header
- `s`: Stage the current hunk from an unstaged file diff
- `u`: Unstage the current hunk from a staged file diff
- `k`: Discard the current hunk from an unstaged file diff, with confirmation
- `g`: Refresh the current diff preview
- `q`: Close the diff and return to the originating git status buffer

## Git Blame Mode
- Opened with `M-x git-blame` from a saved, unmodified file
- `Up` / `Down` / `PageUp` / `PageDown`: Move through blamed lines
- `n` / `p`: Jump to the next / previous distinct commit
- `Enter`: Open the commit diff at point
- `q`: Close blame and return to the source buffer
- Rows render through a dedicated blame renderer: commit, author, and summary are separate columns padded to fixed terminal display widths (so non-ASCII author names stay aligned), the cursor row's commit is highlighted on every line it owns, and uncommitted lines are marked
- Full interactive UIs for submodules/worktrees, interactive rebase, and three-way merge are deferred; step 7 provides validated argv-only command plans but does not execute them (for example `git rebase --interactive <upstream>`, whose upstream is rejected if it is empty, starts with `-`, or contains whitespace/control characters)

## Keybindings Mode
- `F1` or `M-x keybindings`: Open the keybinding manual in a read-only `*keybindings*` buffer
- Only one manual buffer is kept open at a time (opening it again reuses it)
- The buffer is read-only: editing keys are not bound in this mode
- Sections cover every major mode, the leader chord and its submenus, the minibuffer, and the calendar popup
- The `Commands` section is generated from the command table, so it always lists every `M-x` command
- `Up` / `Down` / `PageUp` / `PageDown` / `Home` / `End`: Move through the manual
- `n` / `p`: Jump to the next / previous section, wrapping at both ends
- `?`: Open the keybindings mode help popup
- `q`: Close the manual and return to the buffer it was opened from

## Jump / Avy-style
- `F2` or `Alt+;`: Jump-to-char flow
- `Ctrl+Alt+'`: Jump-to-line flow
- Jump overlays use numeric hints generated from `1-9` (no letter hints)

## LSP and Diagnostics
- `Alt+.`: Go to definition
- `Alt+/`: Cursor-anchored completion popup
- `Alt+K`: Hover
- `Alt+N` / `Alt+P`: Next / previous diagnostic
- Diagnostics are also shown inline in programming buffers, with an end-of-line message for the first visible issue on a line
- Inlay hints are requested from the active LSP server and shown inline as dim virtual text when supported

## Marks and Multi-cursor
- `Ctrl+Space`: Push mark
- `Ctrl+Alt+D`: Mark picker
- `Alt+Up` / `Alt+Down`: Add cursor above / below (repeat to keep extending)
- `Ctrl+Alt+L`: Clear secondary cursors
- `Ctrl+Alt+N`: Expand the region independently at every cursor; repeated expansion grows each selection, merging converging cursors
- `M-x expand-region-function`: Expand selection to the current treesitter function when supported
- `M-x expand-region-argument`: Expand selection to the current treesitter argument when supported
- `M-x expand-region-class`: Expand selection to the current treesitter class/struct when supported
- Function, argument and class expansion also apply independently to every cursor; cursors with no matching region are preserved.

## Macros
- `Ctrl+Alt+V`: Toggle macro recording (start/stop)
- `Ctrl+Alt+G`: Run recorded macro

## Leader Chord
Press `Ctrl+Alt+C`, then one of:
- `?`: Show the leader help popup for the current buffer
- `%`: Select the whole buffer
- `a`: Open agenda summary
- `k`: Capture agenda task
- `n`: Create a new timestamped markdown note in `~/Documents/Notes` on Linux and `~/Notes` on Windows
- `Ctrl+Alt+N`: Open the file path under the cursor
- `Ctrl+Alt+C`: Buffer picker (`consult-buffer`)
- `c`: Find file (`consult-find`)
- `r`: Ripgrep picker (`consult-ripgrep`)
- `q`: Quit
- `Ctrl+V`: Query replace
- `s`: Regex multi-cursor prompt for the current selection; matches in the viewport highlight live while typing, `Enter` creates cursors, and `Esc` cancels the preview
- `Shift+S`: Add cursors on each line in current selection
- `l`: Goto-line number prompt
- `x`: Open the expand-region submenu
- After `x`: `f` function, `a` argument, `c` class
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
- `M-x agenda-capture`: Add a task into `~/Documents/agenda.md` on Linux and `~/Notes/agenda.md` on Windows, prompting for its details. Works directly in Agenda mode or from another buffer; a source selection optionally adds a link.
- `M-x new-note`: Prompt for an optional title, create a timestamped markdown note in `~/Documents/Notes` on Linux and `~/Notes` on Windows, and add note metadata/front matter
- `M-x query-replace`: Prompt for search text and replacement text, preview all matches in the current file, then confirm before replacing
- `M-x find-file-at-point`: Open the file path under the cursor
- `M-x show-keybinds`: Show the current-buffer keybinding popup
- `M-x keybindings`: Open the full keybinding manual in a read-only buffer (also `F1`)
- `M-x terminal`: Open a terminal buffer using the default shell
- `M-x terminal-scrollback`: Enter terminal scrollback navigation mode
- `M-x terminal-copy`: Copy the terminal selection or visible screen to the clipboard
- `M-x git-status`: Open a Magit-style git status buffer for the current repository
- `M-x git-gutter`: Toggle the git change gutter for text buffers
- `M-x duplicate-line` / `M-x delete-line`: Duplicate / delete the current line or selection
- `M-x move-line-up` / `M-x move-line-down`: Move the current line or selection
- `M-x indent-region` / `M-x dedent-region`: Indent / dedent the current line or selection
- `M-x comment-region`: Comment or uncomment the current line or selection
- `consult-ripgrep` scans the project on a background worker; results stream in as they
  are found and stale results from superseded queries are discarded

## Minibuffer
- `Enter`: Accept current input/selection
- `Esc`: Cancel minibuffer (or cancel confirmation)
- `Backspace`: Delete one input character
- `Left` / `Right`: Move the minibuffer cursor within editable input prompts
- `Up` / `Down`: Navigate candidates, wrapping around at the top and bottom of the list
- Typing re-ranks the candidate list and returns the selection to the first entry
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
