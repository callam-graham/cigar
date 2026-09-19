# Iced GUI prototype status

## Build and run

```sh
cargo run --locked -p cigar-gui -- path/to/file
cargo test --locked
cargo check --locked --no-default-features --lib
cargo test --locked -p cigar-gui
cargo build --locked -p cigar-gui
```

The default workspace member is the original terminal package. GUI dependencies
are isolated in the explicitly selected GUI package. Iced is pinned to 0.14.0
with advanced widgets, Tokio timers, X11, Wayland, and the tiny-skia software renderer.
A Linux desktop with a working X11 or Wayland session and system fonts is needed
to launch. The prototype requests the system monospace font. No GPU renderer or
release job has been added.

## Implemented

- Core service step drains at most 64 events and advances PTY, LSP, completion,
  syntax, and git gutter work. Both frontends call it. A polling interval is
  returned; direct asynchronous worker wake integration remains pending.
- Neutral key dispatch reuses existing bindings and mode-aware handlers.
  Direct text/undo/redo commands schedule shared edit side effects. Buffer and
  status events now describe actual revision, buffer, and status changes.
- Initial-path opening, a custom widget over the authoritative Rope, keyboard editing,
  status, and a basic minibuffer candidate list.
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

The terminal frontend keeps its existing process clipboard backend. GUI native
clipboard requests do not invoke those helper processes. Iced exposes no write
success acknowledgement and returns `None` for unavailable/non-text reads;
actual OS clipboard round trips still require platform verification. A macro
that issues more commands before an asynchronous system paste arrives cancels
that paste; internal clipboard paste remains synchronous.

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
- Splits, terminal screen presentation, mode-specific rendering, LSP overlays,
  leader help and accessibility remain pending. Native GUI clipboard integration
  is implemented, with interactive platform checks still pending.
  Core commands are available but their full UI is not yet represented.
- Pixel viewport reporting, asynchronous cold project discovery, remaining
  synchronous filesystem/Git auditing, and worker wake integration remain pending.
- Linux X11/Wayland and Windows interactive execution, IME/clipboard/focus/close
  checks, clean-machine dependency audits, and performance/idle measurements
  have not been established. No reference-machine timing claim is made.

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
- The session has neither `DISPLAY` nor `WAYLAND_DISPLAY`; interactive launch
  and platform behavior remain unverified. Windows execution is also unverified.
- Existing unused-code warnings remain in the core-only configuration.
