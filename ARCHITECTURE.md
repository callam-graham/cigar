# Cigar architecture

Cigar 1.3.1 has one repository and two Cargo targets:

- `cigar_core` is the shared Rust library. It exports editor buffers and state,
  application command identifiers, LSP/domain APIs, and the small
  `frontend::{FrontendCommand, FrontendEvent, FrontendController}` in-process
  integration boundary.
- `cigar` is the existing terminal binary. It consumes `cigar_core` and retains
  terminal setup, Crossterm/Ratatui rendering, embedded PTYs, keybindings, and
  the `--health`, `--git-askpass`, and initial-path CLI behavior.

Build and test the terminal editor with:

```sh
cargo build --locked --bin cigar
cargo test --locked
```

## GUI status

There is not yet a `cigar-gui` target. The repository had no suitable GUI
dependency to reuse, and selecting a large windowing/rendering stack without a
tested product direction would make the default server build and cross-platform
release riskier. The frontend contract is the intentional first vertical
boundary: a future GUI should implement an in-process controller around shared
state, then add a real window/editor view behind an explicit package or feature.
Only after it compiles and runs on supported Linux and Windows environments
should CI or release automation build it.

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
