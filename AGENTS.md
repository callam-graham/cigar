# Project Structure Summary

## Overview
`cigar` is a terminal text editor implemented in Rust. The architecture is split into:
- app orchestration and command/minibuffer flows
- editor core state and editing semantics (including multi-cursor)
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
- Defines `App`, app-level state, command identifiers, candidate/action types, minibuffer modes, and most feature flows (buffer switching, find, ripgrep, marks, LSP actions, file open/save).

- `src/app/editor_input.rs`
- Keyboard input handling for editor mode, leader keys, and minibuffer key handling.
- Uses an action-layer pattern:
  - decode key events into `EditorAction` / `MinibufferAction`
  - execute actions in dedicated dispatch functions
- Handles macro toggle/run input and macro event replay.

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
  - diagnostics panel and hover popup.
- Uses theme-driven editor background and status/minibuffer styling.
- Shows `REC` in the status line while macro recording is active.

### `src/lsp.rs`
LSP manager and JSON-RPC transport.

- Starts/stops server subprocess, sends requests/notifications.
- Maintains separate response and notification backlogs.
- Tracks diagnostics per file URI.
- Parses definition/hover/completion/diagnostics responses.
- Uses `url::Url` for robust file URI/path conversion.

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
- Highlight output is cached by `(buffer_id, text_revision, language_key)` to avoid re-highlighting unchanged buffers every frame.
- Converts highlight events into Ratatui `Text`/`Line`/`Span` for rendering.

## Other Files
- `Cargo.toml`: dependencies and crate metadata.
- `KEYBINDINGS.md`: source-of-truth keybinding reference for users/contributors.
- `test.md`: sample content file used for manual testing.

## Runtime Data Flow (high-level)
1. `main` creates `App` and enters app run loop.
2. Run loop polls LSP, draws UI, reads key events.
3. Input handlers in `app/editor_input.rs` call app actions.
4. Text/cursor/selection mutations happen in `editor::Buffer`.
5. App syncs changes to LSP (`did_open/did_change/did_save`).
6. Pane state in `app/panes.rs` decides which buffer(s) and viewport(s) are active/visible.
7. UI asks syntax engine for highlighted `Text` per visible pane buffer.
8. Syntax cache invalidates automatically when `Buffer.text_revision` changes.
9. UI renders highlighted text and overlays each frame.

## Notes for Contributors
- Cursor and selection invariants should be implemented in `src/editor.rs`, not duplicated in app/UI.
- UI should stay presentation-focused; avoid embedding editing semantics there.
- When adding keybindings, route dispatch in `src/app/editor_input.rs` and call existing app/editor primitives.
- When changing keybindings, update `KEYBINDINGS.md` in the repository root in the same change.
- LSP protocol handling changes belong in `src/lsp.rs`; keep app layer on domain-level operations.
- Keep pane/split invariants in `src/app/panes.rs` (avoid duplicating pane-selection logic in UI/input modules).
