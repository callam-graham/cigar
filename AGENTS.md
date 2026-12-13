# Project Structure Summary

## Overview
`cigar` is an editor implemented in Rust with a shared `cigar_core` library and
an existing terminal frontend. The architecture is split into:
- frontend-neutral editor/domain state and an in-process frontend command/event boundary
- app orchestration and command/minibuffer flows
- editor core state and editing semantics (including multi-cursor)
- buffer major modes (text, dired, agenda, terminal, keybindings manual)
- rendering/UI
- LSP process and protocol integration
- syntax highlighting

## Entry Point
- `src/main.rs`
- Preserves the terminal CLI (`--health` and initial path) and starts
  `cigar_core::App` from the library.
- Doubles as `GIT_ASKPASS`: when `CIGAR_GIT_ORIGIN` is set, the only argument is
  Git's prompt. `askpass_response` answers only for that `scheme://host[:port]`.

## Crate and frontend boundary
- `src/lib.rs` is the real `cigar_core` library target. It exposes editor state,
  command identifiers, LSP/domain APIs, and the current terminal application.
- `src/frontend.rs` defines frontend-neutral in-process commands, events, and a
  controller trait shared by the terminal frontend and GUI prototype.
- The terminal frontend is the production frontend. `crates/cigar-gui` is an
  isolated Iced 0.14.0 custom-widget prototype; see `docs/iced-gui-plan.md` and
  `docs/iced-gui-status.md` for implemented behavior and remaining gates.
  GitHub Actions CI (`.github/workflows/ci.yml`) tests/builds the GUI on Linux and
  cross-builds it for Windows GNU, but does not publish anything. Do not add GUI release
  artifacts until a real Linux and Windows GUI target is implemented and verified.
- GUI viewport state lives in `crates/cigar-gui/src/viewport.rs`: per-buffer
  logical windows, bounded visible-line limits, fractional wheel scrolling, and
  cursor reveal. It does not reuse terminal pane geometry. `editor_view.rs`
  caches shaped visible lines by buffer/revision/window, invalidates on scale
  changes, and uses those paragraphs for pointer placement, drag selection and
  primary/secondary selection and caret painting. Closed-buffer viewport entries
  are dropped. Drag hit testing clamps to the visible surface; timed edge
  autoscroll extends selections with bounded steps and stops at document edges.
  Release, focus loss, keyboard input and stale buffer/revision state cancel
  dragging. `line_layout.rs` caches grapheme cells from finite-width shaped
  paragraphs for hit testing, caret placement and disjoint bidi selection paint.
  Carets use downstream affinity and the logical last cluster at line end. Complete
  lines within the bounded limit are shaped with full bidi context and pixel-offset
  horizontal scrolling. Longer slices snap to Rope-fed grapheme boundaries with a
  fixed context budget. Bidi context across arbitrarily long slices remains pending.
- GUI IME composition lives in `crates/cigar-gui/src/ime.rs`. Preedit stays outside
  core state and is supplied to Iced's over-the-spot overlay. Commit uses one neutral
  text command; multi-cursor selection replacement is one undo transaction. Focus,
  commands and stale editor origins cancel composition and reject late commits.
- GUI presentation conversion lives in `crates/cigar-gui/src/presentation.rs`.
  Shared themes color the editor and Iced chrome. Text-only line/Git gutters
  reserve their own pixel space; Git markers are borrowed from the core cache
  via `App::git_gutter_marks`, never computed during drawing. Toolbar font-size
  controls update shaping, viewport and pointer/scroll metrics together, invalidate
  layouts and cancel dragging. Font family remains system monospace.
- GUI syntax colors use `SyntaxEngine::request_buffer` during app updates and
  read-only `styles_for_range` queries for bounded visible source windows. The
  worker builds an indexed source-byte style cache from Rope snapshots; parsing
  and whole-document serialization stay off the UI thread. GUI rich paragraphs
  retain their source mapping, and syntax cache revisions trigger recoloring.
  Style reads require an exact document/language/theme match; pending parses show
  current plain text. Terminal unchanged-line stale-style reuse is preserved.
- GUI clipboard integration opts into ordered neutral `ClipboardRequest` effects;
  Iced performs native reads/writes. `src/app/frontend_clipboard.rs` rejects stale
  asynchronous paste replies by request ID and origin editor state. New core
  commands/keys cancel pending reads. The terminal frontend uses a lazy retained
  native desktop clipboard handle in `src/app/system_clipboard.rs`, with process
  helpers as fallback. Helper IO uses anonymous files to avoid pipe/daemon hangs;
  each helper has a two-second timeout, failed children are reaped, and errors keep
  diagnostic details. The native handle is dropped during shared shutdown.
  Internal clipboard/multi-cursor paste semantics remain shared.
- Confirmed quit is finalized at the shared `App` boundary. The next service step
  clears pending frontend clipboard work, stops LSP and PTY children, joins LSP,
  PTY reader, syntax and consult-line worker threads, and returns `running = false`;
  `App::drop` invokes the same idempotent teardown for abnormal frontend exits.
- Cigar deliberately has no daemon/client or client/server mode. Frontends share
  Rust library state and commands in-process.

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
  - dired visit history (breadcrumb trail) used by `Backspace`
  - `FileSystem` trait + real filesystem implementation.

- `src/app/user_config.rs`
- Dired goto destinations (`key = directory` lines) and agenda categories
  (`agenda-categories = First, Second`), parsed from `~/.config/cigar/keybindings`.
  Nothing else is user-configurable. The file is reread each time the goto popup
  or a category prompt opens; invalid lines are reported in the popup. A missing
  file binds only `h` to home and offers only the `General` category.
- Tests never read the real config: set `App::keybindings_config_path` explicitly.

- `src/app/saving.rs`, `src/file_io.rs`
- All buffer saves and reloads. `write_file` replaces files atomically through a
  temporary sibling (in place for hard links, other owners and unwritable
  directories). `Buffer::disk` is the last known disk state; `changed_on_disk`
  compares metadata first and contents only when that differs.
- `save_command` (Ctrl+S) prompts on an external change. `save_current_buffer` is
  for non-interactive callers and fails instead. Both report through `App::status`.
- Finished Git operations call `reload_unmodified_buffers`; buffers with unsaved
  edits are never replaced. Reloads are ordinary undoable edits.

- `src/app/crash.rs`
- `App::run` catches panics: the terminal is restored, panic messages from all
  threads are printed afterwards, and modified text buffers are copied to
  `$XDG_STATE_HOME/cigar/recovered` (default `~/.local/state`).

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
- Terminal buffers route through `handle_terminal_key`, which checks reserved editor
  keys, then terminal scrollback mode (which consumes every key), then terminal-only
  passthrough bindings, and only then forwards the key to the PTY.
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

- `src/app/git_gutter.rs`
- Git change markers for text buffers:
  - repository discovery for a buffer path
  - diff of the git baseline (`HEAD` blob, then staged index blob) against the
    in-memory buffer text
  - mapping of diff ops onto a sparse `line -> GutterMark` map
    (`Added` / `Modified` / `Deleted`)
- Identical leading/trailing lines are trimmed before diffing, for speed.
  `git_status::diff_lines` is a real Myers diff at any size; hunk stage, unstage
  and discard depend on it keeping separate edits separate.
- Contains no `App` state so it can run on a background worker; the app schedules it
  and receives results via `AppEvent::GitGutterReady`.

- `src/app/helpers.rs`
- Utility helpers used by app logic:
  - command candidate list generation
  - prepared fuzzy queries with streamed candidate scoring
  - path normalization
  - line/column to char mapping
  - git branch detection
  - jump hint generation (currently numeric hints using `1-9`)
  - language-id mapping for LSP document open.

- `src/app/consult_line.rs`
- A lazy `cigar-consult-line` worker owns line indexing, fuzzy ranking and index
  disposal. It caches two buffer/revision indexes of bounded 160-character
  previews and normalized keys; already-lowercase labels share their search key.
  It never serializes a full Rope line to create a preview. Blank classification
  can inspect longer whitespace prefixes on the worker, with cancellation checks.
- Ranking normalizes each query once and retains the best 200 matches in a bounded
  heap, preserving score/label ordering and document order for an empty query.
  Main-thread commands only hand off Rope snapshots and copy bounded results.
- One job runs at a time with only the latest pending query retained. Query
  cancellation does not interrupt indexing of an unchanged source; source/session
  cancellation does. Results validate generation, picker session/origin, pane,
  buffer/revision, focus and query. Cursor-only picker previews do not invalidate
  the index. Closing buffers drops their indexes on the worker; final shutdown
  cancels work and joins it. Most app tests process jobs inline; dedicated tests
  exercise the real worker's event delivery, forgetting and shutdown.
- Enter while results are loading keeps the picker open. Acceptance refreshes
  stale-revision results before applying a line action. Command-picker completion
  finishes the old picker before dispatch so commands opening a picker preserve
  the new picker origin and background requests.

- `src/app/previews.rs`
- Owns terminal Dired and consult-find preview scheduling, bounded caches, and
  generation/origin validation. Drawing and candidate navigation perform no
  preview filesystem IO. Each flow has at most one active worker and retains only
  the latest pending selection; cancellation does not free the active slot until
  its reply arrives. Tests load inline through service steps with explicit clocks.
- Dired caches up to six previews by buffer id, revision and selected path. Its
  loader in `dired.rs` caps reads at 2 MiB, directory enumeration at 1,000 entries,
  output at 200 rows, and each line at 1,024 characters plus a truncation marker.
  Directory previews sort only the bounded sample and indicate limited output.
  Directory refreshes/mutations invalidate old cached content.
- Consult-find debounces new reads for 120 ms and caches up to four complete Rope
  snapshots within a picker session. Automatic reads skip oversized, binary and
  non-regular files; explicit opening remains available. Replies require the
  matching query, candidate, pane, picker origin, buffer id/revision and cursor.
  Existing open buffers take precedence over replies. Acceptance promotes a full
  transient buffer; cancellation removes clean previews and preserves edited ones.
  Frontends providing their own previews opt out of these core loads.

### `src/editor.rs`
Editor data model and editing semantics.

- Defines `EditorState` (buffer list/current buffer) and `Buffer`.
- Owns text content (`ropey::Rope`), cursor model, undo/redo snapshots.
- CRLF is one navigation/deletion unit. End and vertical movement clamp before
  the complete line terminator. Enter (including Markdown bullets) and duplicate
  line separators preserve the local ending, checking at most two Rope lines.
  Deleting the unterminated final line removes the preceding complete terminator.
- Defines major-mode data model:
  - `MajorMode::Text`
  - `MajorMode::Dired(DiredState)`
  - `MajorMode::Agenda(AgendaState)`
  - `MajorMode::Terminal(TerminalState)`
  - `MajorMode::Keybindings(KeybindingsState)`
  - dired entry metadata used by UI/details rendering.
- Tracks `text_revision` to signal text mutations to rendering/highlighting caches.
- Smart Enter and structural indent/dedent infer indentation from the current
  line plus at most 128 preceding Rope lines, inspecting at most 256 leading
  characters per sampled line. Blank or inconclusive long-whitespace samples
  are ignored; tabs win within the local window, then the smallest space indent,
  then the existing file-type/default preference. Blank-line inheritance uses
  the same local window. Enter shares transaction-local samples and per-line
  inference across cursors against the pre-edit Rope. It copies only the actual
  indentation to insert and bounds block-delimiter lookaround to 256 characters
  on each side; distant indentation and delimiters beyond that budget do not
  influence insertion.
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
- Selection and replacement-match overlays intersect document ranges with the
  visible viewport before traversing rows. Row and column offsets are bounded as
  `usize` before converting to terminal coordinates, so large offsets cannot wrap
  into the visible surface.
- Renders terminal buffers as terminal screen text without syntax highlighting.
- Uses dired-specific row rendering for dired buffers (icons, extension-based colors, optional details columns).
- Dired, Agenda, and keybindings rendering materializes only the visible row
  window. Dired caches its global details-column name width in `DiredState` when
  entries are loaded/replaced; marking does not change that width. Replace entry
  lists through `DiredState::replace_entries` to keep the cache current.
- Suppresses line-number gutter for dired buffers.
- Text buffers can render line numbers in three modes: `none` (default), `relative`, or `absolute`.
- Consult-line paints the selected candidate's full visible text row with the theme selection background while the picker is active. Accept/cancel removes the preview highlight.
- Cursor centering is reapplied after the next active-pane measurement so closing a picker centers against the expanded editor surface. PageUp/PageDown keep their half-page movement and center the resulting cursor, clamped to document edges.
- `draw` finishes with `neutralize_control_characters` over the whole frame, so file
  contents and names can never send escape sequences to the terminal. Each control
  character occupies one cell; `text_metrics::char_width` must agree.
- The status box title shows `App::status`, the only place messages and errors appear.
- Popups are clipped to the frame and LSP annotations past the last line are skipped;
  `overlays_fit_every_terminal_size` draws them at small sizes.
- Terminal redraws hide the hardware cursor before painting changed cells to avoid exposing transient drawing positions.
- Text buffers can render a two-column git change gutter between the line-number gutter and the text, driven entirely by `App::has_git_gutter` / `App::git_gutter_row_marks`.
- Terminal buffers render a scrollback row selection by repainting the selection background over the already-drawn rows, and suppress the terminal cursor while scrollback is active.
- Renders dired rows without a heading row; entries start at the first line.
- Highlights the active dired row instead of rendering a terminal cursor/marker in dired.
- Uses theme-driven editor background and status/minibuffer styling.
- Shows `REC` in the status line while macro recording is active.
- Shows `SCROLLBACK` in the status line while terminal scrollback mode is active.
- In dired buffers, status line can show staged file clipboard state (`Copy: ...` / `Cut: ...`).
- Renders the read-only keybindings manual with styled title/section/entry/note rows; entry key and description columns come from `app::keybindings`, so rendered text always matches the buffer text.

### `src/lsp.rs`
LSP manager and JSON-RPC transport.

- `src/lsp/client.rs` exposes the nonblocking `LspManager` boundary. A lazy,
  dedicated `cigar-lsp` worker owns the transport, subprocess startup/initialize,
  normal stop/restart, URI filesystem resolution, document serialization/diffing,
  response/diagnostic parsing and editor-request timeouts. Reader/writer threads
  own pipe IO and JSON framing. Main-thread methods enqueue commands with Rope
  snapshots and collect at most 64 domain results per service step.
- Starts immediately report `starting`; the requested command is visible during
  initialization so revisiting the same language does not repeatedly restart it.
  Every queued command/result carries a session generation. Restart/stop cancels
  obsolete initialization and discards obsolete queued commands/results. Opens,
  edits, saves and requests queued during initialization keep their order.
- Worker results issue coalesced `AppEvent::LspWake` notifications. Hover,
  definition, completion and hint requests are sent/polled independently; an
  unanswered request does not hold up later requests. Editor `lsp-health` probes
  also run on the worker; the standalone CLI health report is synchronous.
- `src/app/lsp_requests.rs` owns pending hover/definition origins. Subsequent
  input, focus/buffer/revision/cursor changes or a new LSP generation reject late
  replies. Unopened definition destinations load off-thread; the UTF-16 target
  is applied only after a matching file-open result and origin validation.
- Ordinary stop/restart never joins on the main thread. Final `shutdown` cancels
  outstanding work, terminates/reaps the server and joins transport and worker
  threads. Failed/cancelled initialization also cleans up its partial session.
- One server session is active at a time; language switches still restart it,
  but that work now happens off the editor thread.
- Starts/stops server subprocess, sends requests/notifications.
- Maintains separate response and notification backlogs.
- Tracks diagnostics per file URI.
- Parses definition/hover/completion/diagnostics responses.
- Uses `url::Url` for robust file URI/path conversion.
- Document sync is incremental when the server advertises it in the initialize response, falling back to full-document sync otherwise.
  - Open-document path-to-URI mappings are retained for the session, avoiding repeated filesystem canonicalization on didOpen/didChange/didSave and keeping the original URI stable until didClose.
  - The session keeps the `Rope` it last sent per open document. `did_change` diffs that against the current buffer and sends a single ranged replacement.
  - The edit range is *derived* from the two texts, not threaded through the editing code, so undo, redo, multi-cursor edits and pastes are all covered and the server's copy cannot drift because a mutation was left uninstrumented.
  - Positions are LSP positions: zero-based line, UTF-16 code units. Diff boundaries are snapped to character boundaries so multi-byte characters are never split.
  - `did_open`/`did_change` take `&Rope`, never `String`: rope clones share structure, so tracking the server's view is O(1).
- Preferred automatic server mapping uses `rust-analyzer` for Rust and `pylsp` for Python. Markdown does not automatically start a server; `lsp-start` can run `markdown-oxide` explicitly.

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
  - Jobs clone the Rope; the worker serializes it and also builds source-byte
    style ranges for bounded GUI queries. Superseded results are discarded before
    cache insertion. `styles_for_range` converts only intersecting ranges back to
    Rope character positions and never renders cached text.
  - `SyntaxEngine::highlight_buffer_lines(buffer, extension, start, count)` always returns immediately with the requested window of lines.
  - A newer revision of the same buffer cancels the parse in flight and supersedes queued jobs.
  - `App::service_step` calls `SyntaxEngine::poll_results()` each iteration to collect finished parses and trigger a redraw.
- Highlight output is cached by `(buffer_id, text_revision, language_key, theme_name)`, most-recently-used first, holding several entries so a split showing two buffers does not re-highlight both every frame.
- While a parse is in flight the window is rendered from the buffer's **current** text, reusing styled lines from the previous parse wherever a line is unchanged. Rendered text must always match the buffer; only styling is allowed to lag.
- Edited visible lines retain provisional prefix/suffix styles using bounded
  Unicode-aware reconciliation (8,192 characters); inserted text inherits the
  neighboring style until the worker's authoritative parse arrives. Longer lines
  use plain current text. GUI source-style queries still require an exact revision.
- Buffers with no grammar (plain text) skip the worker entirely and render the window directly.
- Converts highlight events into Ratatui `Text`/`Line`/`Span` for rendering.
- Highlighted and fallback display lines use Rope's line-break semantics, including
  standalone CR and CRLF split across source events. Never pass line-ending control
  characters to terminal cells: a literal CR moves the physical cursor and corrupts
  diff updates. Rendered row indices must match editor/jump logical row indices.
  Source-byte style ranges retain the original document offsets.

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
- Editing-semantics unit tests (including structural line editing): `src/editor.rs`.
- Regex viewport previews use a lazy coalesced worker in `src/app/regex_preview.rs`.
  Queries serialize/match the selected Rope snapshot off-thread and return only
  visible character ranges; buffer/revision/selection/pane/query generations reject
  stale results. Preview overlays never mutate cursors and disappear on accept/cancel.
- Region discovery in `src/app/region.rs` runs off-thread against a shared Rope
  snapshot and applies each cursor's expansion together through editor primitives.
  Semantic expansions parse once per cursor batch. Input epochs, generations,
  pane/buffer/revision and cursor/anchor origins reject late results; both workers
  are joined during final teardown.
- Agenda `a` / `agenda-capture` add standalone tasks as well as linked captures.
  Agenda defaults to a Monday–Sunday weekly view with dated headings and a today
  marker. `v` toggles a global category-grouped list of all pending tasks, including
  undated tasks; returning to weekly shows the current week. `[` / `]` browse
  weeks and `.` returns to this week. View/week state survives refreshes, edits and
  reopening; selected tasks are preserved across rebuilds when still visible.
  Explicit candidate navigation (including frontend pointer choice) wins on Enter
  for category/priority prompts; blank unchosen categories stay unset, and blank
  category edits clear the field.
- Data-loss, crash and credential regressions: `src/app/tests/data_safety.rs`.
- Git gutter diff-mapping unit tests: `src/app/git_gutter.rs`.
- Terminal screen/key-encoding unit tests: `src/app/terminal.rs`.
- LSP worker/process tests: `src/lsp/client/tests.rs`, using a mock server subprocess for delayed/failed initialization, ordered synchronization, independent requests, restart cancellation, reaping and editor responsiveness. App tests use immediate domain-result hooks for deterministic stale-origin checks.
- Consult-line indexing/ranking/worker tests: `src/app/consult_line/tests.rs`;
  navigation, revision refresh and command-picker integration tests remain in
  `src/app/tests/core.rs`.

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
- Anything that walks the filesystem or reads git objects for a whole project must run
  off the UI thread and report back through `AppEvent`; never block the run loop on it.

## Background Work Invariants
- Long-running work is dispatched to `std::thread::spawn` and delivered as an `AppEvent`
  on `app_event_tx`; the run loop applies it and requests a redraw.
- Every background flow carries a monotonically increasing generation counter. Results
  whose generation no longer matches the app's current generation are discarded, so a
  slow worker can never overwrite newer state.
- Under `#[cfg(test)]` filesystem/Git flows run inline instead of spawning a thread,
  so tests stay deterministic without needing to pump the event channel. LSP worker
  tests deliberately exercise real threads against a controlled mock subprocess;
  app-level LSP tests can inject immediate domain replies.
- Current background flows: git status refresh, Git previews and diff refreshes,
  deferred Git section and branch-candidate loading, Git hunk/branch/stash/remote
  operations, Git file stage/unstage/commit/amend/discard mutations,
  `consult-ripgrep` project search, and git gutter marker computation.
  Dired and consult-find previews also load through background service events.
  Consult-line indexing and ranking use a lazy dedicated worker with a coalesced
  latest-query slot and generation/origin-validated service events.

## Project Search Invariants
- `consult-ripgrep` never scans the filesystem on the UI thread. `ripgrep_candidates`
  returns the cached results for the last completed query and schedules a new search.
- `consult-find` candidates filter the walked file list by the query *before* the
  `MAX_CANDIDATES` display cap, so files later in walk order stay reachable in
  repositories larger than the cap; the cap only bounds what is displayed.
- At most one search runs at a time; a newer query while one is in flight replaces the
  single pending slot, so only the latest query is queued.
- Completed searches also refresh `project_files_cache` when they walked the app root,
  so `consult-find` benefits from the background walk.
- Cold `consult-find` discovery also runs on a worker through
  `request_project_file_walk`; the synchronous `project_file_paths` helper is
  test-only. Candidate file previews are separately debounced and asynchronous.

## Git Gutter Invariants
- Markers are only computed for `MajorMode::Text` buffers that have a path; terminal,
  dired, agenda, git status and git diff buffers never reserve a gutter column.
- Cache entries are keyed by buffer id and validated against `(path, text_revision)`;
  a mismatch schedules a refresh, debounced by `GIT_GUTTER_DEBOUNCE_MS`.
- Cache entries for closed buffers are dropped each frame.
- `invalidate_git_gutter_cache` is called after a git status refresh lands, because
  repository operations can move the baseline the gutter diffs against.
- `Some(empty map)` means "tracked, no changes" (a blank gutter column is reserved);
  `None` means "no gutter" (untracked, binary, or outside a repository).

## Minibuffer Picker Invariants
- `Up`/`Down` candidate navigation wraps around both ends of the list. Virtual
  selection modes (`FindFile`) treat index 0 as the typed input line, so the
  wrap cycle is input line ↔ last candidate.
- Typing or backspacing in a completions mode re-ranks the list and returns the
  selection to the first entry (`refresh_minibuffer_state_after_input`); only
  explicit navigation or async result landings keep a later index.
- Editor-mode `Esc` dismisses in priority order: completion popup, hover
  overlay, diagnostics panel, secondary cursors, then the active selection.

## Bracketed Paste Invariants
- The terminal frontend enables crossterm bracketed paste in `setup_terminal`
  (with transactional cleanup) and maps `Event::Paste` to
  `AppEvent::PasteText`; paste must never travel through key dispatch, because
  typed `(`/`[` auto-pair their closer and pasted text would gain extra closers.
- `App::insert_pasted_text` routes verbatim paste by focus: text buffers insert
  it as one block, live terminal buffers forward it to the PTY (not during
  scrollback), and the minibuffer treats it as prompt input.

## Terminal Scrollback Invariants
- Scrollback state is per terminal buffer id and is only active while that buffer is
  focused; it is inert (and invisible) for every other buffer.
- While scrollback is active `handle_terminal_key` consumes every key that is not a
  reserved editor key, so navigation can never reach the PTY.
- Scrollback owns the viewport: `ensure_cursor_visible` defers to
  `ensure_terminal_scrollback_visible`, so live output cannot scroll the view.
- Scrollback rows use the same absolute coordinate space as terminal rendering
  (scrollback rows first, then live screen rows).

## Dired Behavior Invariants
- Dired uses one shared buffer instance across directories (single-dired-buffer invariant).
- Dired navigation wraps on single-step arrows:
  - `Up` on first row goes to last row.
  - `Down` on last row goes to first row.
- Marking via `Space` toggles mark and advances to next row when possible.
- `RealFileSystem` refuses to copy or move a directory into itself (symlinks resolved). Moves fall back to copy-and-delete only across devices.
- File operations requiring confirmation are confirmation-gated in minibuffer (`y/n`), including delete and archive.
- `Ctrl+V` clears staged dired file clipboard for both copy and cut flows after paste.
- Dired records a crumb (directory + selected entry) on every successful directory change, capped at `DIRED_HISTORY_LIMIT`. `Backspace` pops the trail, restores the remembered selection, and skips directories that no longer exist. Stepping back never pushes a crumb, so the trail cannot ping-pong; route new directory changes through `open_dired` so they are recorded.
- Dired regex filtering is live while the minibuffer is open; `Enter` keeps the filter, its active regex is shown in the status bar, and `Esc` restores the previous filter.
- Dired creation refreshes with the newly created file or directory selected.
- `Ctrl+Alt+Z` / `M-x comment-current-line` toggles a file-type-aware comment on the current text line.
- `Enter` on image files launches `feh`; `Enter` on video files launches `mpv`; on Linux `Enter` on PDF files launches `evince`; missing programs surface an error in the status line.
- Dired goto directories come only from the user's config file; never hardcode machine-specific paths.
- Text buffers show a cursor-anchored LSP completion popup, inline diagnostics, and dim inlay hints when the active server supports them.
- Git status `/` searches commit messages across all refs on a background worker and displays up to 100 reusable `Log Search` rows. Stash rows support preview, confirmed apply/pop/drop, and confirmed branch-from-stash. Apply and pop run `git stash --index`, so untracked files and the reflog survive. Hunk operations refuse files that are not UTF-8 and paths that are, or pass through, symlinks.
- Git mutations that touch the worktree or create commits run the `git` CLI through `git_command`; gix is for reads and index edits. Discard restores the staged version (`git restore`), or cleans an untracked path, and refuses anything containing another repository. Commits run hooks, honour signing settings and keep merge parents.
- Agenda changes find the task by content (`locate_agenda_task`), never by line number alone, and rewrite only the changed field. They refuse when the task is gone, or when `agenda.md` changed on disk under unsaved edits.
- The editor maintains both an internal text clipboard and OS clipboard commands (`copy-to-system-clipboard`, `paste-from-system-clipboard`).

## AI Contributor Checklist
- If you change keybindings, update `KEYBINDINGS.md` and `src/app/keybindings.rs` in the same patch.
- Prefer adding behavior in app/domain modules first (`src/app/dired.rs`, `src/app/mod.rs`) and keep `src/ui.rs` display-only.
- Add or update tests in `src/app/tests/dired.rs` or `src/app/tests/core.rs` for any behavior change; avoid untested dired input changes.
- Run `cargo test` before finishing, and keep AGENTS.md behavior notes in sync with actual implementation.
