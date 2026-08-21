# Project Structure Summary

## Overview
`cigar` is a terminal text editor implemented in Rust. The architecture is split into:
- app orchestration and command/minibuffer flows
- editor core state and editing semantics (including multi-cursor)
- buffer major modes (text, dired, agenda, terminal, keybindings manual)
- rendering/UI
- LSP process and protocol integration
- syntax highlighting

## Entry Point
- `src/main.rs`
- Wires modules and starts `app::App::new()?.run()`.

## Core Modules

### `src/app/`
High-level orchestration of editor behavior.

- `src/app/mod.rs`
- Defines `App`, app-level state, command identifiers, candidate/action types, minibuffer modes, and most feature flows.
- Owns shared app state, run loop, minibuffer flows, consult/project operations, LSP integration, and pane coordination.

- `src/app/dired.rs`
- Dired/domain module for filesystem-backed directory editing.
- Owns dired behavior:
  - opening directories into dired buffers
  - single-dired-buffer invariant
  - dired entry refresh/render text model helpers
  - regex-based dired filtering via minibuffer, with live updates while typing, a persistent status-bar indicator, and `Esc` restoration of the prior filter
  - file operations (mark/copy/cut/paste/delete)
  - dired toggles (dotfiles/details), with dotfiles hidden by default and toggle state persisted for the editor session
  - dired goto-leader destination mapping
  - dired visit history (breadcrumb trail) used by `Backspace`
  - `FileSystem` trait + real filesystem implementation.

- `src/app/editor_input.rs`
- Keyboard input handling for editor mode, leader keys, dired goto-leader, and minibuffer key handling.
- Uses an action-layer pattern:
  - decode key events into `EditorAction` / `MinibufferAction`
  - execute actions in dedicated dispatch functions
- Supports mode-aware dispatch:
  - universal bindings (shared across major modes)
  - text-mode bindings
  - dired-mode bindings.
- Handles macro toggle/run input and macro event replay.
- Key classification is split into dedicated submodules under `src/app/editor_input/`:
  - `universal_mode.rs`
  - `text_mode.rs`
  - `dired_mode.rs`
  - `keybindings_mode.rs`
  - `minibuffer_mode.rs`.

- `src/app/keybindings.rs`
- Built-in keybinding manual:
  - static `SECTIONS` catalog of key/description pairs, grouped by major mode and popup
  - the `Commands` section is generated from `commands::COMMANDS`, so every registered command is listed automatically
  - row/text rendering helpers shared with `src/ui.rs` so buffer text and rendered spans cannot drift
  - open/close/section-jump flows for the single read-only `*keybindings*` buffer.

- `src/app/panes.rs`
- Split/pane state and behavior:
  - split orientation (`horizontal` / `vertical`)
  - per-pane buffer mapping and viewport tracking
  - active pane focus movement and split open/close flows
  - pane normalization when buffers are removed.

- `src/app/helpers.rs`
- Utility helpers used by app logic:
  - command candidate list generation
  - fuzzy matching score
  - path normalization
  - line/column to char mapping
  - git branch detection
  - jump hint generation (currently numeric hints using `1-9`)
  - language-id mapping for LSP document open.

### `src/editor.rs`
Editor data model and editing semantics.

- Defines `EditorState` (buffer list/current buffer) and `Buffer`.
- Owns text content (`ropey::Rope`), cursor model, undo/redo snapshots.
- Defines major-mode data model:
  - `MajorMode::Text`
  - `MajorMode::Dired(DiredState)`
  - `MajorMode::Agenda(AgendaState)`
  - `MajorMode::Terminal(TerminalState)`
  - `MajorMode::Keybindings(KeybindingsState)`
  - dired entry metadata used by UI/details rendering.
- Tracks `text_revision` to signal text mutations to rendering/highlighting caches.
- Implements multi-cursor behavior:
  - primary + secondary cursors
  - mirrored movement (horizontal/vertical/word/home/end)
  - per-cursor selection anchors and range deletion
  - multi-cursor insert/backspace/edit operations.

### `src/ui.rs`
Ratatui rendering layer.

- Draws one or two editor panes (split-aware), plus shared status line/minibuffer/overlays.
- Renders:
  - primary cursor
  - secondary cursors
  - multi-range selections
  - leader help popup
  - dired goto popup
  - diagnostics panel and hover popup.
- Renders terminal buffers as terminal screen text without syntax highlighting.
- Uses dired-specific row rendering for dired buffers (icons, extension-based colors, optional details columns).
- Suppresses line-number gutter for dired buffers.
- Text buffers can render line numbers in three modes: `none` (default), `relative`, or `absolute`.
- Renders dired rows without a heading row; entries start at the first line.
- Highlights the active dired row instead of rendering a terminal cursor/marker in dired.
- Uses theme-driven editor background and status/minibuffer styling.
- Shows `REC` in the status line while macro recording is active.
- In dired buffers, status line can show staged file clipboard state (`Copy: ...` / `Cut: ...`).
- Renders the read-only keybindings manual with styled title/section/entry/note rows; entry key and description columns come from `app::keybindings`, so rendered text always matches the buffer text.

### `src/lsp.rs`
LSP manager and JSON-RPC transport.

- Starts/stops server subprocess, sends requests/notifications.
- Maintains separate response and notification backlogs.
- Tracks diagnostics per file URI.
- Parses definition/hover/completion/diagnostics responses.
- Uses `url::Url` for robust file URI/path conversion.
- Document sync is incremental when the server advertises it in the initialize response, falling back to full-document sync otherwise.
  - The session keeps the `Rope` it last sent per open document. `did_change` diffs that against the current buffer and sends a single ranged replacement.
  - The edit range is *derived* from the two texts, not threaded through the editing code, so undo, redo, multi-cursor edits and pastes are all covered and the server's copy cannot drift because a mutation was left uninstrumented.
  - Positions are LSP positions: zero-based line, UTF-16 code units. Diff boundaries are snapped to character boundaries so multi-byte characters are never split.
  - `did_open`/`did_change` take `&Rope`, never `String`: rope clones share structure, so tracking the server's view is O(1).
- Preferred built-in server mapping currently uses `rust-analyzer` for Rust, `pylsp` for Python, and `markdown-oxide` for Markdown.

### `src/syntax.rs`
Syntax highlighting engine.

- Tree-sitter highlight setup for:
  - Rust
  - Markdown
  - Python
  - JavaScript
  - HTML
  - XML
  - TOML
  - YAML
  - JSON
- Extension-to-language mapping lives in this module.
- Highlighting runs on a dedicated background thread (`cigar-highlight`), never on the draw path: a full re-parse of a large file takes hundreds of milliseconds.
  - Grammar/query configs are built on the worker thread, so they do not delay startup.
  - `SyntaxEngine::highlight_buffer_lines(buffer, extension, start, count)` always returns immediately with the requested window of lines.
  - A newer revision of the same buffer cancels the parse in flight and supersedes queued jobs.
  - `App::run_loop` calls `SyntaxEngine::poll_results()` each iteration to collect finished parses and trigger a redraw.
- Highlight output is cached by `(buffer_id, text_revision, language_key, theme_name)`, most-recently-used first, holding several entries so a split showing two buffers does not re-highlight both every frame.
- While a parse is in flight the window is rendered from the buffer's **current** text, reusing styled lines from the previous parse wherever a line is unchanged. Rendered text must always match the buffer; only styling is allowed to lag.
- Buffers with no grammar (plain text) skip the worker entirely and render the window directly.
- Converts highlight events into Ratatui `Text`/`Line`/`Span` for rendering.

## Other Files
- `Cargo.toml`: dependencies and crate metadata.
- `KEYBINDINGS.md`: source-of-truth keybinding reference for users/contributors.
- `test.md`: sample content file used for manual testing.

## Tests
- App integration tests live in `src/app/tests/`.
- Shared test helpers: `src/app/tests/mod.rs`
- Core app tests: `src/app/tests/core.rs`
- Dired-focused app tests: `src/app/tests/dired.rs`
- Keybinding-manual tests: `src/app/tests/keybindings.rs`
- Dired unit tests for row/goto helpers: `src/app/dired.rs` (`#[cfg(test)]` module).

## Runtime Data Flow (high-level)
1. `main` creates `App` and enters app run loop.
2. Run loop polls terminal sessions, LSP, pending completions and finished highlights, draws UI, then reads key events.
3. Every event already queued is applied before the next draw (`apply_app_event`, capped by `MAX_EVENTS_PER_FRAME`), so key auto-repeat cannot back up behind slow frames.
4. Input handlers in `app/editor_input.rs` route by major mode and call app actions.
5. Text/cursor/selection mutations happen in `editor::Buffer`; dired operations happen in app-level dired flows; terminal buffers stream PTY output through app-managed terminal sessions.
6. App syncs text-buffer changes to LSP (`did_open/did_change/did_save`).
7. Pane state in `app/panes.rs` decides which buffer(s) and viewport(s) are active/visible.
8. UI asks the syntax engine for the visible window of lines per text buffer and uses the dired renderer for dired buffers.
9. Syntax cache invalidates automatically when `Buffer.text_revision` changes; the re-parse happens on the worker thread and lands on a later frame.
10. UI renders highlighted text and overlays each frame.

## Notes for Contributors
- Cursor and selection invariants should be implemented in `src/editor.rs`, not duplicated in app/UI.
- UI should stay presentation-focused; avoid embedding editing semantics there.
- Nothing on the draw path or the keypress path may be O(file size). In particular:
  - Render only the visible window; never build or clone a whole-file `Text` per frame.
  - Never block the main thread on an LSP round trip. Requests are fired with `request_*` and collected with `poll_*` from the run loop; `LspManager::completion` no longer exists for this reason.
  - Undo snapshots clone the `Rope` (structural sharing), never `to_string()` the buffer.
  - Never serialise the whole document per keystroke; LSP `didChange` sends only the edited range when the server supports it.
  - Inlay hints are requested for the viewport plus `INLINE_HINT_RANGE_MARGIN`, not the whole file, and are debounced — do not key "should I re-request" off an empty result set, which spins.
- When adding keybindings, route dispatch in `src/app/editor_input.rs` and call existing app/editor primitives.
- When changing keybindings, update `KEYBINDINGS.md` **and** the `SECTIONS` catalog in `src/app/keybindings.rs` in the same change; the in-app manual is user-facing documentation.
- Editing semantics that vary by file type but still operate on text buffers should live in `src/editor.rs`; path-based/mode selection can stay in `src/app/`.
- Dired filesystem behaviors (navigation, refresh, copy/move/delete, goto destinations) belong in `src/app/dired.rs`.
- Terminal PTY lifecycle, shell spawning, and terminal-mode input forwarding belong in app-level orchestration, not `src/ui.rs`.
- Keep dired rendering-only concerns in `src/ui.rs`; avoid moving file operation semantics into UI.
- LSP protocol handling changes belong in `src/lsp.rs`; keep app layer on domain-level operations.
- Keep pane/split invariants in `src/app/panes.rs` (avoid duplicating pane-selection logic in UI/input modules).

## Dired Behavior Invariants
- Dired uses one shared buffer instance across directories (single-dired-buffer invariant).
- Dired navigation wraps on single-step arrows:
  - `Up` on first row goes to last row.
  - `Down` on last row goes to first row.
- Marking via `Space` toggles mark and advances to next row when possible.
- File operations requiring confirmation are confirmation-gated in minibuffer (`y/n`), including delete and archive.
- `Ctrl+V` clears staged dired file clipboard for both copy and cut flows after paste.
- Dired records a crumb (directory + selected entry) on every successful directory change, capped at `DIRED_HISTORY_LIMIT`. `Backspace` pops the trail, restores the remembered selection, and skips directories that no longer exist. Stepping back never pushes a crumb, so the trail cannot ping-pong; route new directory changes through `open_dired` so they are recorded.
- Dired regex filtering is live while the minibuffer is open; `Enter` keeps the filter, its active regex is shown in the status bar, and `Esc` restores the previous filter.
- Dired creation refreshes with the newly created file or directory selected.
- `Ctrl+Alt+Z` / `M-x comment-current-line` toggles a file-type-aware comment on the current text line.
- `Enter` on image files launches `feh`; `Enter` on video files launches `mpv`; on Linux `Enter` on PDF files launches `evince`; missing programs surface an error in the status line.
- Dired goto leader paths that depend on home should be derived from `$HOME` (e.g. `g t` -> `~/Projects/project`).
- Text buffers show a cursor-anchored LSP completion popup, inline diagnostics, and dim inlay hints when the active server supports them.
- The editor maintains both an internal text clipboard and OS clipboard commands (`copy-to-system-clipboard`, `paste-from-system-clipboard`).

## AI Contributor Checklist
- If you change keybindings, update `KEYBINDINGS.md` and `src/app/keybindings.rs` in the same patch.
- Prefer adding behavior in app/domain modules first (`src/app/dired.rs`, `src/app/mod.rs`) and keep `src/ui.rs` display-only.
- Add or update tests in `src/app/tests/dired.rs` or `src/app/tests/core.rs` for any behavior change; avoid untested dired input changes.
- Run `cargo test` before finishing, and keep AGENTS.md behavior notes in sync with actual implementation.
