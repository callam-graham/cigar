# Cigar architecture

Cigar 1.3.3 has one repository and two Cargo targets:

- `cigar_core` is the shared Rust library. It exports editor buffers and state,
  application command identifiers, LSP/domain APIs, and the small
  `frontend::{FrontendCommand, FrontendEvent, FrontendController}` in-process
  integration boundary.
- `cigar` is the existing terminal binary. It consumes `cigar_core` and retains
  terminal setup, Crossterm/Ratatui rendering, embedded PTYs, keybindings, and
  the `--help`, `--version`, `--health`, and initial-path CLI behavior. Git also
  runs it as `GIT_ASKPASS` to answer HTTP credential prompts.

Build and test the terminal editor with:

```sh
cargo build --locked --bin cigar
cargo test --locked
```

## GUI status

`crates/cigar-gui` is an isolated Iced 0.14.0 software-rendered prototype.
It uses a custom widget backed by the core Rope and shared mode-aware input.
Both frontends advance background services with `App::service_step`; the
returned polling interval lets a GUI schedule its next service update.
GUI-owned per-buffer viewports support vertical/horizontal wheel scrolling,
fractional trackpad deltas, and cursor reveal without terminal geometry.
The widget caches bounded shaped paragraphs for drawing and pointer hit testing,
reusing unchanged visible lines and invalidating on scaling. Click/Shift-click,
drag selection, and primary/secondary caret and selection painting use shared
core positions. Timed edge autoscroll extends selections vertically/horizontally
with bounded steps and no catch-up bursts; it stops at document boundaries and
cancels with the drag on release, focus loss, keyboard input or stale state.
Cached glyph-derived grapheme geometry drives hit testing, downstream-affinity
carets and disjoint bidi selection painting. RTL paragraphs use finite measured
widths and logical line-end positions. Complete bounded lines preserve paragraph
bidi context and scroll by visual pixel offset. Longer bounded slices snap to
grapheme boundaries with finite Rope context; bidi context across arbitrarily long
slices remains pending.
IME preedit is frontend-owned and rendered by Iced's over-the-spot overlay at the
shaped caret. It cannot dirty or revise the core document. A commit crosses the
neutral command boundary once and replaces all selections in one undo transaction.
Focus, commands or stale origin state cancel composition and reject late commits.
GUI presentation maps shared theme colors into Iced, renders text-only line and
Git gutters, and exposes session-wide font-size controls. `App::git_gutter_marks`
provides a borrowed frontend-neutral cache view; rendering never performs Git I/O.
Gutters are excluded from text hit testing. Font-size changes invalidate shaped
layouts and update viewport, pointer, selection and scroll geometry together.
Shared syntax colors use indexed source ranges from the core highlighter. Jobs
carry Rope snapshots and serialize/parse on the worker. The GUI queries only
bounded visible character ranges and caches rich paragraphs by current text and
styles. Pending highlights show current plain text; accepted syntax-cache revisions
trigger recoloring. Stale document/language/theme styles are not applied.
Native GUI clipboard effects are drained after command/service updates and run
through Iced tasks. Asynchronous paste replies are guarded by request ID and
origin buffer/revision/cursor/selection; later input cancels pending reads.
The internal clipboard and terminal desktop backend remain in the core. The latter
keeps a native clipboard handle alive for Linux selection ownership and falls back
to helper processes with bounded waits and reported diagnostics.
Confirmed quit is also owned by the shared `App` boundary. The service step
performs idempotent teardown: pending frontend clipboard work is discarded, LSP
is shut down, PTY children are reaped and reader threads joined, and the syntax
worker is cancelled and joined. `App::drop` repeats this safely as a fallback
when a frontend exits without another service tick.
The default workspace member remains the terminal package. See the
[Iced GUI implementation plan](docs/iced-gui-plan.md) and
[prototype status](docs/iced-gui-status.md) for remaining implementation and
platform validation gates. GUI release automation remains deferred until
Linux and Windows execution has been verified.

This design is Emacs-like in sharing one editor/application core across
frontends, but it explicitly does **not** implement Emacs daemon/client behavior.
There is no transport, serialization protocol, server process, or remote client.

Terminal-rendering types no longer leak into shared domain code: themes
(`theme.rs`), syntax highlighting (`syntax.rs`), keyboard input (`keys.rs`),
and the embedded terminal emulator (`app::terminal`, the VT100/PTY screen
model) are all built on neutral types in `style.rs`/`keys.rs`, independent of
any rendering library. Only `ui.rs` (the actual Ratatui draw pass) and a
handful of functions in `app::mod` (the Crossterm event loop and terminal
setup/teardown) still touch Crossterm/Ratatui directly.

That remaining surface is gated behind the `terminal-frontend` Cargo feature
(`default = ["terminal-frontend"]`), so `cigar_core` can be built without
pulling in Crossterm or Ratatui at all:

```sh
cargo check --locked --no-default-features --lib
```

CI runs this alongside the normal default-features build, so a change that
accidentally reintroduces a Crossterm/Ratatui dependency into shared code
fails the build. `portable-pty` (the embedded terminal's PTY spawner) is not
gated the same way — it isn't a GUI/rendering dependency in the sense above,
just a frontend-agnostic terminal-emulation dependency `cigar_core` is free
to keep unconditionally.
