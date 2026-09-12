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

The current library still exposes the mature terminal application modules while
the boundary is migrated incrementally. Crossterm and Ratatui remain dependencies
of this package for that frontend; no GUI dependencies are present or pulled by
the default terminal/server build.
