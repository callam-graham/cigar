# Iced GUI prototype status

## Build and run

```sh
cargo run --locked -p cigar-gui -- path/to/file
cargo test --locked
cargo check --locked --no-default-features --lib
cargo test --locked -p cigar-gui
cargo build --locked -p cigar-gui
cargo build --locked -p cigar-gui --target x86_64-pc-windows-gnu
```

The default workspace member is the original terminal package. GUI dependencies
are isolated in the explicitly selected GUI package. Iced is pinned to 0.14.0
with advanced widgets, Tokio timers, X11, Wayland, and the tiny-skia software renderer.
A Linux desktop with a working X11 or Wayland session and system fonts is needed
to launch. The prototype requests the system monospace font. No GPU renderer or
GUI release artifact has been added. Forgejo CI and the terminal release workflow
validate the GUI package separately (Linux tests/build and Windows GNU cross-build),
but only the terminal executable is packaged and published. Cross-building does
not establish that the GUI launches or behaves correctly on Windows.

The dependency graph was checked with `cargo tree --locked -p cigar-gui -e normal`:
the GUI's direct core dependency disables default features, and the resulting graph
contains no Crossterm, Ratatui, WGPU, or web runtime. The selected native-facing
features are Iced's X11/Wayland windowing and clipboard backends, tiny-skia/softbuffer
software rendering, and Tokio for timers. Linux launch needs a desktop session and
system fonts; Windows GNU cross-build needs MinGW tools (installed in CI). Native
runtime and clean-machine behavior still need platform execution checks.

## Implemented

- Core service step drains at most 64 events and advances PTY, LSP, completion,
  syntax, and git gutter work. Both frontends call it. It returns a polling
  deadline; worker event delivery also emits a bounded/coalesced wake signal that
  Iced listens to, so completed background work is serviced immediately without
  busy polling or blocking the UI thread.
- Neutral key dispatch reuses existing bindings and mode-aware handlers.
  Direct text/undo/redo commands schedule shared edit side effects. Buffer and
  status events now describe actual revision, buffer, and status changes.
  Committed text also follows the ordinary input path's completion trigger and
  dismissal behavior, including for multi-character IME commits.
- The frontend boundary exposes logical cursor movement/selection and a
  `FrontendSnapshot` containing pane identity, focus/minibuffer candidates,
  overlay visibility, and current major-mode row/location metadata. Pointer
  placement remains revision-checked; dispatch events distinguish text changes,
  buffer switches, status changes, and redraw-only movement.
- Project file walks now discover the Git root on the worker, avoiding a
  synchronous Git process launch during picker queries. Dired enumeration and
  recursive copy/move/delete/archive/extract operations run as background work;
  stale directory and operation results are rejected by generation. The GUI owns
  bounded asynchronous previews for the selected file-picker candidate.
- Initial-path opening, a custom widget over the authoritative Rope, keyboard editing,
  status, and a basic minibuffer candidate list.
- New GUI file opens are scheduled off-thread; results install via the service event
  path, and out-of-date requests cannot replace a newer selection. File-picker
  previews are bounded and asynchronous in the GUI.
- Buffer switching and close pickers expose the complete candidate list in a
  scrollable panel; direct row selection dispatches one neutral command rather than
  synthesizing a long sequence of navigation keystrokes. Keyboard candidate
  navigation and click selection both use shared minibuffer state.
- Close requests use the shared quit/unsaved/live-terminal confirmation flow.
  Once confirmed, the next core service step clears pending native clipboard
  work, gracefully stops LSP, kills and reaps PTY children while joining their
  readers, and cancels and joins the syntax worker. Teardown is idempotent, and
  `App::drop` provides the same fallback if a frontend exits before another tick.
- Drawing seeks directly into each visible Rope line and caps output at 512
  rows and 1024 characters per row. Each buffer remembers its GUI viewport;
  closed-buffer viewport entries are removed.
- Vertical and horizontal wheel/trackpad scrolling work over the editor surface.
  Wheel lines move three logical rows/columns; pixel deltas accumulate until a
  row/column is crossed. Scrolling leaves the core cursor and document unchanged.
  Cursor movement and edits reveal the cursor when needed, without recentering
  on every key. Idle service ticks preserve manual scrolling.
- Resizing preserves an independently scrolled view and keeps a previously
  visible cursor visible. Vertical scrolling clamps at the document ends;
  horizontal scrolling clamps to the longest currently visible line, using only
  bounded visible-line metadata. Moving into shorter lines may reduce the
  horizontal offset.
- Bounded shaped paragraphs are shared by drawing, hit testing and caret placement;
  unchanged visible lines reuse layouts. Display scaling invalidates layouts.
  Tabs expand to four spaces. Drawing is clipped to the text surface, excluding
  gutters. The font family remains system monospace; size is adjustable.
- Click-to-place, Shift-click extension, and left-button drag selection use shared
  core cursor/selection semantics. Drag hit testing clamps to the visible surface.
  Beyond its edges, vertical/horizontal autoscroll extends the selection on a
  50 ms redraw deadline even with a stationary pointer. Speed increases with
  distance, capped at eight rows/columns per step, without catch-up bursts.
  Autoscroll stops scheduling at document boundaries or when the pointer returns
  inside. Release, focus loss, keyboard input, or detected buffer/revision changes
  cancel the drag and its timer.
- Primary and secondary selections and carets are painted using shaped positions.
  Cached grapheme cells derived from glyph source ranges are shared by caret
  placement, hit testing and selection painting. Fallback glyphs in one grapheme
  are aggregated; ligatures spanning several graphemes divide their advance.
- Mixed-direction selections paint disjoint visual segments, avoiding unselected
  text between runs. Partial scalar selections paint the intersected grapheme.
  RTL paragraphs use finite measured widths; logical line-end carets use the last
  logical grapheme's trailing edge. At directional boundaries, the caret uses
  the following logical grapheme (downstream affinity); an interior scalar caret
  is drawn at its grapheme's trailing edge. Core positions remain unchanged.

## Presentation controls

- Shared `set-theme` previews and committed theme changes now color the GUI editor,
  selections, primary/secondary carets, line/Git gutters, status and controls.
  The selected minibuffer candidate uses the shared selected foreground/background.
  `presentation.rs` converts neutral RGB, ANSI and indexed colors into Iced colors.
  UI colors repaint directly; changed syntax styles rebuild affected paragraphs.
- Text buffers support the existing off/relative/absolute line-number modes
  (`leader`, then `Shift+N`). The active relative row shows its absolute number.
  Gutters reserve pixel space separately from the text viewport and pointer origin.
- The Git gutter reads shared cached markers through `App::git_gutter_marks`;
  drawing performs no repository work. Added/modified lines have colored vertical
  marks; deleted seams have a short bottom mark. Tracked clean buffers reserve a
  blank Git gutter, while untracked/non-text buffers do not. `M-x git-gutter`
  toggles the shared setting.
- Toolbar `A−`, `A+`, and `Reset size` controls adjust editor font size from 10 to
  32 logical pixels (default 16). This session-wide GUI setting updates paragraph
  shaping, row heights, viewport budgeting, hit testing, carets, selections and
  pixel-wheel/autoscroll conversion. Size changes invalidate layouts and cancel
  active dragging. Toolbar/status/minibuffer text retain their own UI sizing.

## Shared syntax highlighting

- The GUI uses the core Tree-sitter grammars and theme styles for text buffers.
  Requests are scheduled during application updates; drawing only reads completed
  styles. `App::service_step` polls results and the GUI cache tracks the syntax
  engine's revision, so completed highlights recolor an otherwise unchanged view.
- Highlight jobs carry shared Rope snapshots. Serialization, parsing and building
  the source-style index run on the worker, including for terminal requests.
- `SyntaxEngine::styles_for_range` binary-searches source byte spans and returns
  clipped Rope-character ranges. The GUI requests only its bounded visible text,
  including horizontally scrolled windows of very long lines. It does not clone
  full styled lines or scan their prefixes to find the visible styles.
- Iced rich paragraphs apply the shared foreground styles while preserving the
  GUI's tab expansion and character mapping. Those same colored paragraphs supply
  glyph geometry for cursor placement, pointer hits and selections.
- GUI style reads require an exact buffer/revision/language/theme match. While a
  new parse is pending, current Rope text is shown without syntax colors; old
  document text is never rendered. Superseded worker results cannot replace newer
  cached results. The terminal's unchanged-line stale-style reuse is preserved.
- Layout reuse checks bounded source text and relative styles; buffer path/mode,
  syntax revision, viewport and font/scale changes invalidate the relevant cache.

## GUI workflow controls (2026-09-26)

- The toolbar now exposes shared Open, Buffers, Save, M-x, Dired, Agenda, Git,
  Terminal and Keybindings actions. These dispatch
  through the same `FrontendCommand`/mode-aware key path as keyboard input.
- Candidate rows include annotations and selection position. Shared LSP completion,
  hover, diagnostic and inlay-hint data is surfaced in bounded GUI panels.
- Shared leader/help popups now render in the GUI, and minibuffer prompts include
  Accept/Cancel controls wired to the normal key dispatcher.
- This is an initial accessibility/workflow slice, not mode parity: major modes
  still use the shared text surface with mode-specific row markers, LSP panels
  are not caret-anchored, and complete mode interactions remain open.
- `App::frontend_panes` now exposes stable frontend-neutral pane identities,
  active state, split orientation, and last logical viewport values. A regression
  test covers split snapshots. The GUI has Split H/V, Close split, and Focus other
  pane controls wired through shared core operations, reports the active pane,
  and lays out two surfaces in the shared split orientation. Each pane uses an
  isolated presentation snapshot with a structurally shared Rope and no duplicate
  undo history; pointer placement focuses that pane atomically. Pixel-derived
  logical viewport rows/columns are reported per pane and stale buffer revisions
  are rejected. Interactive resize/focus behavior still needs platform validation.
- Terminal buffers now use a bounded Iced terminal widget backed by the shared
  terminal cell model. It paints per-cell foreground/background and text-attribute runs, shows the
  terminal cursor and scrollback selection, follows live output, and reports the
  measured GUI cell grid through a terminal-specific report, separate from editor
  pane viewport rows/columns; the core resizes the PTY from that grid. Scrollback wheel/click-drag is
  wired to core selection. DEC mouse tracking modes 1000/1002/1003 and SGR 1006
  now forward button, motion, modifier and wheel events from the GUI. Interactive
  terminal apps and platform acceptance still need testing.
- Text panes now paint LSP diagnostic underlines and show completion, hover, and
  inlay-hint content in shaped buffer paragraphs. Inlay labels reserve visual width;
  pointer hits inside them map back to the hint's source position, and source carets
  and selections use the reflowed geometry. Popup placement follows the active pane's
  cached line layout and viewport. Minibuffer candidates and completion rows are
  clickable through shared navigation/acceptance; hover-card clicks are consumed
  without moving the text cursor. Hover keyboard focus and platform overlay behavior
  remain open.
- Non-text major modes reserve a dedicated mode gutter. Dired folder/mark state,
  agenda header/task/done state, Git status row kinds, Git diff signs, blame rows,
  and keybinding section/entry kinds have distinct markers; clicking a row moves
  the shared core selection. Visible row text is also styled from bounded cached
  metadata: directory/mark state, agenda priority/done, Git change/stage/error,
  diff add/delete, blame columns, and keybinding headings/key columns. Full custom
  layouts and operation coverage are still needed.
- Contextual toolbar actions now appear for dired, agenda, Git status/diff, and
  keybindings, Git blame, and terminal buffers. They dispatch existing shared key
  bindings, so destructive actions still use the core's confirmation gates. Rich
  mode-specific panels, previews and complete operation coverage remain future work. A bounded context
  card shows the selected dired entry, agenda task, Git row/target, blame record,
  or keybindings section without filesystem or Git work during drawing.
- Dired/Git/agenda selected-file detail cards now show up to five nearby lines
  from a matching already-open text buffer, with each line clipped to 120
  characters. Closed files and directories do not trigger synchronous reads.
- When no open buffer is available, dired, agenda links, Git status/diff, and blame
  preview the selected path on a background worker. File reads are capped at 64 KiB
  and rendered to at most eight 120-character lines; directory previews take at
  most 24 entries. Generation/path checks discard stale results.
- Mode detail cards now sit inside their owning pane rather than sharing one
  active-buffer panel, so split panes retain distinct mode context and selected-row
  previews.
- Split panes use Iced's draggable pane-grid divider and retain their ratio through
  ordinary updates. Resizing changes each pane's measured bounds, which triggers
  the existing revision-checked editor viewport or terminal cell-grid reports;
  platform pointer acceptance remains pending.
- Clicking in the editor outside an active completion card now dismisses the card
  and cancels its pending request; revision-stale pointer hits do not dismiss it.
- Shared project search, macro playback, buffer switching, and Git status refresh
  are covered together with two panes to guard against pane-state drift.
- The common/contextual toolbar now scrolls horizontally when its controls exceed
  window width. Active editor and terminal panes have a visible focus outline;
  full screen-reader semantics for custom widgets remain open.

## Native clipboard slice

The GUI uses Iced's standard OS clipboard. `Ctrl+C` and `Ctrl+X` retain their
shared selection semantics and also queue a native clipboard write. `Ctrl+V`
retains the core's internal clipboard behavior, including per-cursor segments.
Use `F4` / `M-x` and `paste-from-system-clipboard` to paste external text, or
`copy-to-system-clipboard` to explicitly copy the selection (the whole buffer
when there is no selection). Both commands return focus to the editor.

Native reads are asynchronous. Each paste carries a unique request ID and its
origin buffer/revision/cursor/selection. Subsequent commands cancel a pending
paste; stale, duplicate, and superseded replies cannot mutate the document.
Background/direct state changes are also checked before inserting. Empty or
unavailable results leave the document and internal clipboard unchanged. Paste
is limited to text buffers in both frontends.

The terminal frontend uses a retained native desktop clipboard handle with process
helpers as fallback. GUI native clipboard requests do not invoke those helper
processes. Iced exposes no write
success acknowledgement and returns `None` for unavailable/non-text reads;
actual OS clipboard round trips still require platform verification. A macro
that issues more commands before an asynchronous system paste arrives cancels
that paste; internal clipboard paste remains synchronous.

## Shared feature matrix

| Surface | Implemented behavior | Remaining acceptance / gaps |
| --- | --- | --- |
| Text editor | Shared editing, selection, multi-cursor, undo/redo, async open, save, syntax, LSP annotations, reflowed inlay hints, IME, clipboard | Interactive save/open, bidi affinity/navigation, platform checks |
| Dired | Shared navigation and operations, async directory enumeration and recursive file jobs, row/context previews | Platform acceptance, operation progress/cancel affordances |
| Agenda | Shared task actions, row metadata, link previews and contextual controls | Full tailored layout and platform acceptance |
| Git status | Background status/history/branch operations, staged-state styling and actions | Exercise all workflows in GUI; synchronous single-path metadata probes |
| Git diff/blame | Shared targets, background previews, navigation and contextual controls | Tailored layouts and interactive acceptance |
| Terminal | Styled shared terminal cells, scrollback, mouse protocol forwarding, separate PTY grid reporting | Real terminal-app mouse/resize validation on Linux and Windows |
| Keybindings | Shared manual rows, section navigation and context actions | Screen-reader semantics and interactive acceptance |
| Shared shell | Open/buffer/command pickers, leader help, confirmations, split focus and draggable dividers | Full workflow acceptance and platform-specific focus behavior |

## Input method composition

- The focused text surface requests Iced's native input method at the shaped,
  clipped caret rectangle. Preedit content and its byte-indexed selection remain
  GUI state and are supplied to Iced's over-the-spot composition overlay; they do
  not alter the Rope, dirty state, revision, LSP sync, syntax cache or undo history.
- A non-empty IME commit is sent once through `FrontendCommand::InsertText`.
  Selected text at the primary and secondary cursors is replaced together with
  insertion in one editor undo snapshot, so one undo restores text, cursors and
  selections. Empty and duplicate commits do nothing.
- While a non-empty preedit is active, ordinary keyboard events are left to the
  IME instead of being inserted through shared key handling. `Esc` cancels the
  composition. Editor commands, pointer commands, font changes, clipboard replies,
  focus loss and origin buffer/revision/cursor/selection changes cancel it and
  explicitly disable the requested input method. Late commits are rejected until
  the platform opens a fresh composition. Invalid preedit byte ranges are snapped
  to UTF-8 boundaries.

## Unicode viewport behavior

- Lines whose full text fits the existing 1,024-character bound are shaped as a
  complete paragraph. Horizontal scrolling translates that paragraph in pixels,
  preserving bidi resolution and grapheme context. Hit testing, drawing, selections,
  syntax colors and IME anchoring apply the same offset. Cursor reveal uses shaped
  visual positions and remains correct through resizing and pure RTL line ends.
- Longer lines remain bounded slices. Slice boundaries are snapped with a Rope-fed
  `GraphemeCursor` and fixed context budget, so combining sequences and joined emoji
  are not split. A pathological cluster requiring unbounded context is omitted
  rather than scanned or rendered partially on the UI thread.
- Known limitation: a bidi run crossing a slice boundary on a line longer than the
  1,024-character budget lacks full paragraph context. Resolving that without
  file-size-dependent key/draw work requires background paragraph indexing.

## Open acceptance gates

This is an early prototype, not a GUI MVP or a parity claim.

- Scrollbars remain unimplemented. Complete bounded lines now retain bidi context,
  grapheme-safe long-line slicing and visual cursor reveal. Arbitrarily long-line
  bidi context still needs background indexing.
  Dual-affinity carets and visual-order arrow navigation are not implemented.
  Unicode geometry tests cover accented text, combining marks, CJK, joined emoji,
  Hebrew and mixed Arabic/Latin/digit runs; installed-font coverage and interactive
  platform verification remain pending. Native IME event delivery, over-the-spot
  preedit placement and candidate-window positioning require interactive checks.
- Font-family selection remains pending. Shared syntax colors, theme mapping,
  font-size controls and line/Git gutters are implemented. Shaped
  visible-line reuse is implemented, but the full
  shaped-layout acceptance gate remains open.
- Split surfaces, pane-aware focus/viewport reporting, reflowed source-positioned
  inlay hints, styled terminal cells and
  mouse protocol forwarding, mode-specific row styling/context cards/common actions,
  leader help, and visual LSP annotations are implemented. Remaining UI work
  includes specialized per-mode interactions beyond the
  shared controls, completion popup focus/keyboard interaction, and
  screen-reader semantics.
- Font-family selection, scrollbars, dual-affinity carets, visual-order arrows,
  arbitrary-long-line bidi context indexing, worker wakeups, and the audit/removal
  of remaining synchronous filesystem/Git work are still open.
- Native clipboard integration remains interactive-platform unverified. Linux
  X11/Wayland and Windows startup, IME, clipboard, focus, close, terminal sizing,
  clean-machine dependencies, performance, and idle CPU checks have not been done.
- GUI viewport reporting and cold `consult-find` discovery are implemented.
  Remaining synchronous filesystem/Git auditing and worker wake integration are
  pending.
- Linux X11/Wayland and Windows interactive execution, IME/clipboard/focus/close,
  terminal mouse, clean-machine dependency, and performance/idle checks have not
  been established. No reference-machine timing claim is made.

The API adapter was checked against the pinned dependency sources and the
[Iced advanced widget API](https://docs.rs/iced/0.14.0/iced/advanced/trait.Widget.html).
Do not advance packaging or release gates until both platforms pass execution.

## Automated validation (2026-09-19)

- `cargo test --quiet`: 423 passed, 12 ignored, no failures.
- `cargo check --locked --no-default-features --lib`: passed.
- `cargo test --locked -p cigar-gui --quiet`: 36 passed before final validation,
  including IME commit/cancel/stale-origin behavior, one-step selection replacement,
  grapheme-safe long-line clipping and RTL visual scrolling/reveal.
- `cargo build --locked -p cigar-gui`: passed on this Linux development host.
- `cargo test --locked -p cigar-gui`: 37 passed after adding toolbar split-dispatch
  coverage.
- The session has neither `DISPLAY` nor `WAYLAND_DISPLAY`; interactive launch
  and platform behavior remain unverified. Windows execution is also unverified.
- Existing unused-code warnings remain in the core-only configuration.

## Pipeline review (2026-09-26)

- Forgejo CI and terminal release validation now run explicit terminal and GUI
  package checks. The GUI runs Linux all-target checks, 36 unit tests, a Linux
  build, and a Windows GNU cross-build; terminal package tests, release builds,
  Debian validation and published artifacts retain their existing scope.
- Local Linux checks/builds passed for both packages (427 terminal tests passed,
  12 ignored; 36 GUI tests passed). Windows cross-build could not be reproduced
  on this host: the Rust target installed, but `x86_64-w64-mingw32-gcc` is absent.
  Forgejo installs `gcc-mingw-w64-x86-64` for that build. Windows execution and
  graphical interaction remain unverified.

## Split and mode presentation pass (2026-09-26)

- The GUI now renders both pane buffers simultaneously for horizontal and vertical
  splits, caches presentation-only single-buffer editor snapshots (shared Rope,
  no duplicate undo history), routes pointer focus/placement to the owning pane,
  and reports visible logical viewport geometry. Stale viewport reports are
  rejected by buffer revision and pane identity.
- Dired, agenda, Git status/diff/blame, and keybindings rows have dedicated mode
  gutter markers and active-row highlighting. They still need full tailored views
  and UI coverage for all their operations.
- Validation: `cargo test --locked -p cigar` passed (428 passed, 12 ignored),
  `cargo test --locked -p cigar-gui` passed (39 tests), GUI all-target checks and
  `git diff --check` passed. Platform interaction remains unverified.

## Contextual mode actions (2026-09-26)

- Added mode-specific action buttons for dired, agenda, Git status/diff, and the
  keybindings manual. Buttons route neutral key commands through the normal
  mode-aware dispatcher; the toolbar does not duplicate domain operation logic.
- Validation: `cargo test --locked -p cigar-gui` passed (40 tests).
- Added selected-row context cards for dired, agenda, Git status/diff/blame and
  keybindings. These read cached buffer metadata only; they do not perform I/O.

## GUI terminal view (2026-09-26)

- Replaced the plain terminal text preview with bounded styled cell rendering.
  The view uses the shared terminal emulator cells, live cursor position and
  scrollback selection, and its measured viewport updates the matching core pane
  and PTY. Scrollback navigation and copy continue through shared key commands.
- PTY resize behavior is now covered by the same frontend viewport update path;
  wheel input enters shared scrollback mode, and click/drag moves the core
  scrollback selection. Interactive Linux/Windows terminal checks remain pending.

## LSP editor annotations (2026-09-26)

- Diagnostic locations are underlined against shaped source positions. Completion
  and hover are drawn as caret-adjacent popup cards in the active text pane; inlay
  labels are now runs in the shaped source paragraph and reserve visual width.
  Shared core data and stale-response checks remain authoritative.
- Hover keyboard focus and interactive overlay focus behavior remain incomplete;
  inlay text now reflows but still needs platform verification.

## Terminal and LSP continuation (2026-09-26)

- Terminal cells now expose a bounded frontend API and render with shared ANSI
  foreground/background, bold, italic, underline, and dim attributes. The GUI reports its measured pane grid to resize
  the PTY, enters scrollback on wheel-up, and routes pointer click/drag to the
  core's scrollback selection state. Terminal copy remains on the shared key path.
- Completion/hover cards are positioned at the active shaped caret; diagnostic
  underlines and source-positioned inlay hints are drawn in the text surface.
- Validation: `cargo test --locked -p cigar` passed (429 passed, 12 ignored),
  `cargo test --locked -p cigar-gui` passed (40 tests), GUI all-target checks,
  core-only check, and `git diff --check` passed.

## Popup interaction pass (2026-09-26)

- Minibuffer candidate buttons move through candidates using shared Up/Down
  dispatch before accepting. Completion popup hit-testing uses the same bounded
  geometry as drawing; clicks select and accept the matching item. Hover-card
  clicks are consumed instead of moving the editor cursor.
- Validation: `cargo test --locked -p cigar-gui` passed (42 tests), GUI all-target
  checks and `git diff --check` passed.

## Confirmation actions (2026-09-26)

- Confirmation minibuffers now show choices appropriate to the active core mode
  (including save/discard/cancel and save-all cases). Each button sends the same
  confirmation character as keyboard input; no confirmation logic is duplicated.
- Validation: `cargo test --locked -p cigar-gui` passed (43 tests).

## Mode toolbar completion (2026-09-26)

- Filled in contextual actions for remaining common dired archive/copy, Git log
  and section navigation, Git blame visit/navigation, and terminal scrollback/copy
  workflows. All are neutral key commands routed to the existing mode handlers.
- Validation: GUI tests pass (44 tests), GUI all-target checks and diff checks pass.

## Terminal mouse protocol (2026-09-26)

- The terminal parser now tracks DECSET/DECRST mouse modes 1000 (button), 1002
  (button-motion), 1003 (any-motion), and 1006 (SGR coordinates). The GUI forwards
  button, release, motion, modifier and wheel events only for modes requested by
  the running terminal program. Core tests cover SGR encoding, mode reset, and
  button-motion gating.
- Latest validation: `cargo test --locked -p cigar` passed (431 passed, 12 ignored),
  `cargo test --locked -p cigar-gui` passed (44 tests), GUI all-target checks and
  `git diff --check` passed. Interactive mouse terminal apps/platform checks remain.

## Background project discovery (2026-09-26)

- Cold `consult-find` now returns immediately and schedules a project-file walk
  on a worker. Results arrive through generation-checked app events, update the
  file cache, and refresh the still-active picker. New roots supersede stale
  results; under tests the worker path runs inline deterministically.
- Validation for the current overall implementation: `cargo test --locked -p cigar`
  passed (432 passed, 12 ignored), `cargo test --locked -p cigar-gui` passed (47
  tests), GUI all-target check, core-only check and `git diff --check` passed.
- Validation for this pass: `cargo test --locked -p cigar` passed (432 passed,
  12 ignored), `cargo test --locked -p cigar-gui` passed (47 tests), GUI all-target
  check, core-only check and `git diff --check` passed.
