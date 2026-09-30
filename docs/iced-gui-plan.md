# Iced GUI Implementation Plan

## Goal and status

Add an Iced desktop frontend for Linux and Windows that uses the same
`cigar_core` editing and application behavior as the terminal frontend.
An Iced 0.14.0 GUI prototype now exists in `crates/cigar-gui`.
Implementation is in progress; see [prototype status](iced-gui-status.md).
Phase acceptance gates remain open.

Keep application and GUI code in Rust. Platform windowing, graphics drivers,
clipboard services, and existing native dependencies remain permissible;
this is not a promise of a dependency graph containing only Rust code.

## Architecture decisions

- Share the Rust library in-process. Each frontend owns its own application
  instance; there is no daemon, transport, or cross-process shared session.
- Keep `Buffer`, Rope storage, undo/redo, selections, multi-cursor semantics,
  commands, major modes, LSP, and background work in the core.
- Build a custom Iced editor widget. Do not make Iced's stock `text_editor`
  content a second authoritative document or undo history. Ordinary GUI input
  widgets may be used for GUI-only fields.
- Keep Iced types out of core APIs. Translate neutral styles into Iced styles
  at the rendering boundary.
- The GUI owns window lifecycle, pixel layout, font shaping, pointer hit testing,
  input-method composition, and platform integration. The core owns logical
  buffer positions and editing rules.
- Render and lay out the visible viewport with bounded overscan. Never convert
  the whole Rope to a string during drawing or typing. Bound work for extremely
  long lines too; vertical virtualization alone is insufficient.
- Preserve existing terminal CLI and default builds. Do not add GUI release
  automation until the real target runs on Linux and Windows.

## Proposed code layout

Use a separate workspace package so GUI dependencies cannot enter the terminal
build accidentally. Final filenames may change during implementation.

```text
Cargo.toml                   # workspace; default-members = ["."]
src/frontend.rs              # shared commands, events, controller/read APIs
src/app/                    # shared orchestration and background processing
crates/cigar-gui/
  Cargo.toml                # cigar_core package dependency with defaults off
  src/main.rs               # Iced startup and initial path
  src/application.rs        # messages, updates, subscriptions, shutdown
  src/editor_view.rs        # custom editor widget and viewport layout cache
  src/input.rs              # keyboard, pointer, IME -> core operations
  src/theme.rs              # neutral style -> GUI style conversion
  src/modes/                # presentation for dired, terminal, Git, etc.
```

The dependency uses `package = "cigar"`, `path = "../.."`, and
`default-features = false`. Select and pin an appropriate stable Iced version
when implementing the prototype; verify its actual custom-widget, text, IME,
and subscription APIs before committing to adapters.

## Phase 1: Complete the shared application boundary

- [x] Extract a frontend-neutral, nonblocking service step from `App::run_loop`:
  drain a bounded number of app events, poll LSP and PTY sessions, collect
  syntax results, and advance debounced work without terminal setup or drawing.
- [x] Let both frontends call that service step. Preserve generation checks,
  event batching, and deterministic inline background work under tests.
- [x] Expose a bounded worker wake signal alongside the service-step polling
  deadline. Iced listens to coalesced worker notifications and retains timed
  polling for service deadlines and terminal output without blocking its UI thread.
- [x] Audit direct `FrontendController::dispatch` edits against the existing
  input path. Direct text commits now share completion trigger/dismiss behavior;
  text, undo, and redo retain the shared LSP, cache invalidation, dirty-state,
  and redraw side effects. Regression tests compare direct and keyboard history.
- [x] Extend commands/read APIs for logical movement and selection, pointer
  placement, panes, minibuffer state, overlays, and visible mode metadata.
  `FrontendController::snapshot` exposes the shared presentation state, and
  logical movement is available independently of frontend key encoding. Dispatch
  continues to return revision, buffer-switch, status/error, and redraw events.
- [x] Separate terminal cell geometry from shared pane state. GUI pane viewport
  reports now update editor geometry only; the terminal widget reports a separate
  cell grid used exclusively to resize/render its PTY.
- [x] Add a frontend-neutral pane snapshot containing logical buffer identity,
  active state, split orientation, and last logical viewport.
- [x] Lay out separate pane surfaces, focus them through shared commands, and
  report logical viewport dimensions derived from each GUI surface.
- [ ] Verify pixel-derived viewport reporting on Linux and Windows. Interactive
  split resizing is implemented with Iced's pane-grid divider; resizing relayouts
  each surface so its revision-checked viewport/cell-grid report is recomputed.
  Platform execution and pointer-interaction acceptance remain outstanding.
- [x] Move cold `consult-find` project discovery to a generation-checked worker
  event. Stale roots are discarded and matching candidates refresh the minibuffer.
- [x] Audit project-scale filesystem and Git work reachable from the GUI and move
  it behind background events. Repository-root discovery and file walks, Dired
  directory enumeration, and recursive Dired transfer/delete/archive/extract
  operations now use worker results with generation checks. Explicit single-file
  open/save and metadata probes remain direct operations.

Acceptance: core builds with no default features; the TUI uses the extracted
service path; integration tests show equivalent edits and side effects through
the shared boundary. Existing behavior remains covered by `cargo test`.

## Phase 2: Validate the Iced editor surface

Progress: the prototype has per-buffer wheel/trackpad scrolling, bounded viewport
limits, resize/cursor-follow behavior, shaped visible-line reuse, pointer placement,
drag selection with timed edge autoscroll, and multi-cursor painting. Cached
grapheme geometry supports disjoint bidi selections and RTL line-end carets.
Shared syntax colors now flow through bounded source-style queries into cached
rich paragraphs. Complete lines within the 1,024-character budget preserve full
bidi context and use visual pixel scrolling; longer slices snap to grapheme
boundaries. IME composition is integrated. Arbitrarily long-line bidi context and
interactive platform acceptance remain pending. See
[prototype status](iced-gui-status.md) for checks and remaining limitations.

- [x] Add the isolated GUI package, an Iced window, and initial-path opening.
- [x] Render a read-only buffer viewport using shared syntax styles, a monospace
  font, horizontal/vertical scrolling, and a GUI-owned layout cache.
- [x] Key caches by buffer/revision, viewport, font/size, scale, and theme;
  discard closed-buffer entries. Reuse unchanged lines where practical.
- [x] Map shaped glyph positions to Rope character offsets for hit testing;
  explicitly handle tabs, combining marks, emoji, and non-ASCII text. Keep
  UTF-16 conversion confined to the LSP boundary.
- [x] Prove committed text input and IME preedit/commit/cancel in the custom
  widget. Preedit must not enter buffer history until committed.
- [ ] Validate input, display scaling, window resizing, and renderer startup
  on Linux (Wayland and X11 where supported) and Windows.
- [ ] Measure large-file scrolling/typing, a very long line, and idle CPU.
  Record fixtures, hardware, and timings; target a 16.7 ms interactive frame
  budget on the documented reference machine without file-size-dependent
  drawing or key handling.

Acceptance: a working custom surface demonstrates the text/input APIs and
bounded rendering needed by Cigar. Record the Iced version, renderer choice,
platform results, and any blockers before expanding the interface.

## Phase 3: Usable text-editor MVP

- [ ] Complete Open, edit, save, undo, redo, and buffer switching through core
  commands. GUI file reads now run on a worker and reject stale results; Open/Save/
  Buffers controls dispatch shared commands. Buffer picker and close-picker rows
  are now fully scrollable and directly selectable; interactive workflow
  acceptance remains pending.
- [x] Implement keyboard navigation, selection, multi-cursor display/editing,
  pointer placement, drag selection, and selection autoscroll.
- [x] Distinguish shortcut key events from committed text to prevent duplicate
  insertion. Preserve shared keybindings and mode-aware input dispatch.
- [ ] Complete status line, minibuffer, command selection, leader help, and shared
  confirmation flows. Status, candidate annotations/position, leader/help popup,
  prompt Accept/Cancel controls, clickable candidates, and confirmation-specific
  choices are present; full workflow acceptance remains pending.
- [x] Integrate clipboard copy/paste through a frontend adapter while retaining
  the core's internal clipboard and selection semantics.
- [x] Add line numbers, git gutter, theme mapping, and font-size controls.
- [x] Handle close requests with unsaved-buffer confirmation and orderly
  shutdown of workers, LSP processes, and PTY sessions.

Acceptance: the GUI can be used to edit and save real files with core-owned
undo/multi-cursor behavior. Automated tests cover shared commands; platform
checks cover IME, clipboard, focus, and close handling.

## Phase 4: Shared feature parity

- [x] Render both panes from shared state with pane focus and per-surface viewport
  reporting. Interactive divider resizing and platform verification remain open.
- [ ] Complete LSP completion, diagnostics, hover, and inlay hints. Diagnostic
  underlines and caret-adjacent completion/hover plus source-positioned inlay
  hints and click-to-accept completion are implemented. Inlay labels now occupy
  shaped paragraph width and preserve source hit/caret mapping; pointer placement
  outside completion dismisses stale popups. Hover keyboard focus and platform
  overlay acceptance remain open.
- [x] Present dired, agenda, keybindings, Git status/diff/blame, and terminal modes
  from shared mode metadata. Mode styling, active-row pointer selection, per-pane
  context cards, bounded cached/background previews, and contextual actions for
  common operations are implemented. Less-common operation coverage and interactive
  platform acceptance remain open.
- [x] Initial mode-specific row markers and active-row pointer navigation are
  implemented for these shared buffers; dedicated view layouts and complete
  mode interactions remain open.
- [ ] Validate the terminal mouse protocol with real apps/platforms. DEC
  1000/1002/1003, SGR 1006, ANSI colors, bold, italic, underline and dim are
  implemented; scrollback selection and live mouse reporting need interactive checks.
- [x] Render bounded styled terminal cells, cursor and scrollback selection, and
  report measured cell geometry to resize the PTY. Scrollback wheel and pointer
  selection use the shared core mode; platform validation remains open.
- [x] Exercise project search, macros, buffer switching, and background Git
  status updates while multiple panes are visible in an integration regression test.
- [ ] Provide keyboard focus indication and accessibility semantics for the
  custom surface; a visible active-pane focus outline is implemented, while
  screen-reader semantics and platform verification remain open.

Acceptance: maintain a feature matrix for each major mode and shared command,
marking implemented, intentionally deferred, and blocked behavior. Do not claim
TUI parity while entries remain unverified.

## Phase 5: Packaging and release readiness

- [x] Document build/run commands, platform prerequisites, renderer choice, and
  fonts in the prototype status. Linux/Windows interactive test configurations
  remain explicitly unverified there.
- [x] Audit enabled Cargo features and native dependencies. GUI dependencies stay
  isolated to the explicitly selected GUI package; no web runtime or GPU renderer
  is enabled.
- [x] Add GUI Linux tests/build and Windows GNU cross-build to CI and the
  terminal release validation, alongside core-only and existing TUI checks.
  Interactive Linux and Windows execution is still required for GUI acceptance.
- [ ] Add release packaging only after clean-machine launch, clipboard, file
  opening, unsaved-close behavior, and process cleanup pass on both platforms.

## Validation throughout implementation

- Run `cargo test` and `cargo check --locked --no-default-features --lib`.
- Once the workspace package exists, also run
  `cargo test --locked -p cigar-gui` and `cargo build --locked -p cigar-gui`.
- Add behavior tests at the owning layer: editor semantics in `src/editor.rs`,
  orchestration in `src/app/tests/`, GUI coordinate/input translation in the GUI
  package. Use platform smoke tests for behavior unit tests cannot establish.
- Update `KEYBINDINGS.md` and `src/app/keybindings.rs` together if bindings
  change. Keep `AGENTS.md` and `ARCHITECTURE.md` aligned with implemented status.
- Check stale background results, closed buffers, rapid typing, and split
  views; displayed text must always reflect the current Rope even if styling
  arrives later.

## Decisions to resolve during the prototype

- Exact Iced release/features and GPU versus software renderer support.
- Font fallback, ligature policy, bidirectional text behavior, and the mapping
  between shaped text positions and existing cursor semantics.
- Initial soft-wrap policy (start unwrapped), scale handling, and font defaults.
- IME and accessibility support available to custom widgets on each platform.
- Event wake integration for existing workers and polling-only services.

## References

- [Current Cigar architecture](../ARCHITECTURE.md)
- [Iced project and architecture](https://github.com/iced-rs/iced)
- [Iced widget APIs](https://docs.iced.rs/iced/widget/index.html)
- [Iced custom widget example](https://github.com/iced-rs/iced/tree/master/examples/custom_widget)
- [Iced text editor content](https://docs.iced.rs/iced/widget/text_editor/struct.Content.html)

Online API documentation may track a different release from the eventual pinned
dependency; implementation should use documentation for that selected version.
