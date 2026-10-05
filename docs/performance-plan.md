# Performance improvement plan

## Scope and status

Created 2026-10-03 from a read-only review of the terminal frontend, shared
editor/application code, and GUI prototype. Findings are based on code inspection;
latency and allocation improvements still need measurement in release builds.

Statuses: pending, in progress, completed. Complete each step after its relevant
regression checks and `cargo test` pass. Record implementation details and results
here. Preserve current editing semantics, origin/generation validation, and
frontend boundaries.

## Ordered implementation steps

### 1. Bound selection and replacement-match overlays — completed

- Intersect selected/matched line ranges with the visible viewport before looping.
- Check row and column offsets as `usize` before narrowing to terminal coordinates.
- Preserve exclusive selection ends, partial rows, horizontal scrolling, tabs,
  wide characters, and primary/secondary selections.
- Add coverage for large offsets, offscreen ranges, viewport intersections, and
  rendered highlights. Avoid wall-clock assertions in regression tests.
- References: `src/ui.rs:draw_selection_overlay`, `draw_ranges_overlay`.
- Acceptance: row traversal is bounded by visible rows per range; offscreen
  offsets cannot wrap into the viewport; regression tests and `cargo test` pass.

### 2. Window major-mode rendering — completed

- Materialize only visible Dired, Agenda, and keybindings rows.
- Cache Dired details-column width when entries/display settings change.
- Follow the existing viewport-bounded Git renderers.
- References: `src/ui.rs:dired_text`, `agenda_text`, `keybindings_text`;
  `src/app/dired.rs:build_rows`.
- Acceptance: scrolling a large directory/agenda does not format all rows;
  displayed text and alignment remain unchanged.

### 3. Cache or bound indentation inference — completed

- Remove document-prefix scans and whole-line allocations from routine Enter.
- Share inferred indentation within a multi-cursor transaction.
- Choose cached/incremental inference if preserving exact global inference;
  document any deliberate semantics change from bounded local sampling.
- Implementation choice: bounded local sampling of the current line and up to
  128 preceding lines, with at most 256 leading characters inspected per sample.
  Transaction-local caches share overlapping samples and per-source-line context
  across cursors without persisting stale inference after edits or undo.
- Deliberate behavior changes: distant indentation no longer controls the local
  unit; blank-line inheritance stops at the same lookback boundary; inconclusive
  long-whitespace samples are skipped; block delimiters beyond a 256-character
  lookaround on either side of the cursor do not influence insertion.
- References: `src/editor.rs:smart_indent_insert`, `IndentationInference`,
  `Buffer::indent_unit`, `Buffer::insert_newline_with_smart_indent`.
- Acceptance: Enter near EOF does not rescan the document prefix; indentation
  and multi-cursor regression cases pass.

### 4. Move previews off the UI thread — completed

- Cache terminal Dired previews; perform reads/enumeration on a worker with
  generation validation and byte/line-length budgets.
- Debounce and asynchronously load consult-find previews; retain a bounded cache.
- References: `src/app/previews.rs` scheduling/cache/origin validation,
  `src/app/dired.rs:load_preview`, `src/app/mod.rs:preview_find_path`.
- Acceptance: drawing and candidate navigation perform no preview filesystem IO;
  late results cannot replace a newer selection's preview.

### 5. Optimize consult-line candidate processing — completed

- Cache bounded line previews and normalized search keys by buffer revision.
- Normalize queries once and select the best 200 without sorting all matches.
- Consider background indexing for large buffers with origin validation.
- References: `src/app/consult_line.rs` worker/cache/index/ranking,
  `src/app/minibuffer.rs:refresh_candidates`, `src/app/helpers.rs:FuzzyQuery`.
- Acceptance: query updates do not rebuild whole-document candidate strings;
  ranking and candidate navigation remain correct.

### 6. Background remaining Git operations and batch stage-all — completed

- Move synchronous stage/unstage/commit/amend/discard work behind the Git worker
  boundary while retaining confirmation and stale-result protections.
- Stage all paths with one repository/index/filter session and one index write.
- References: `src/app/mod.rs` Git action/confirmation flows;
  `src/app/git_status.rs:stage_path`, `stage_all_unstaged_paths`.
- Acceptance: UI stays responsive during operations; stage-all does not rewrite
  the index per file; Git behavior tests pass.

### 7. Bound terminal long-line work — pending

- Render horizontally bounded source windows instead of expanding/cloning whole
  offscreen line contents.
- Share source-to-screen mappings across text, carets, selections, and annotations;
  use Rope iterators rather than repeated indexed character reads.
- References: `src/syntax.rs` terminal display-line construction;
  `src/text_metrics.rs`, `src/ui.rs` horizontal clipping/overlays.
- Acceptance: minified/generated lines remain responsive; tabs, Unicode widths,
  syntax source offsets, and horizontal scrolling remain correct.

### 8. Improve high-cursor-count and replacement operations — pending

- Replace per-cursor edit-list scans with a sorted sweep or prefix-sum lookup.
- Convert match byte offsets through Rope indexing or a monotonic character scan.
- Batch query-replace undo bookkeeping where consistent with command semantics.
- References: `src/editor.rs:map_cursor_after_deletions`,
  `map_cursor_after_insertions`; `src/app/mod.rs:find_literal_matches`, regex
  multi-cursor and query-replace flows.
- Acceptance: dense matches/cursors avoid quadratic remapping/prefix recounting;
  Unicode positions, cursor identity, overlap handling, and undo remain correct.

### 9. Reduce redundant background work — pending

- Keep an unfiltered Dired snapshot; update marks/filter/sort without rereading
  the directory; coalesce refresh requests and avoid redundant sorting.
- Share project file lists, unify root-keyed caches, stream file searches, and
  cancel superseded searches between bounded units of work.
- Debounce/coalesce automatic LSP completion; cache Git gutter baseline conversion.
- References: `src/app/dired.rs` reload/filter/mark flows;
  `src/app/mod.rs` project search, completion, and gutter scheduling;
  `src/app/git_gutter.rs`.
- Acceptance: rapid input does not create redundant unbounded worker work or
  delay the newest requested result behind avoidable obsolete work.

### 10. Prevent blocking PTY input writes — pending

- Use an ordered writer queue or nonblocking writes with pending-buffer handling.
- Preserve ordering for keys, paste, mouse events, and parser replies; bound
  queue memory and integrate teardown.
- Reference: `src/app/terminal.rs` write and polling paths.
- Acceptance: a large paste or non-reading child cannot block editor servicing.

### 11. Optimize GUI snapshots and layout caches — pending

- Share immutable major-mode content independently of cursor/selection state.
- Build rich spans with an ordered sweep instead of repeated style-range searches.
- Use per-buffer syntax/inlay generations and consolidate repeated viewport sync.
- References: `crates/cigar-gui/src/main.rs:build_pane_views`,
  `src/editor.rs:frontend_view_snapshot`, GUI `line_layout.rs` and `editor_view.rs`.
- Acceptance: cursor-only movement does not deep-clone mode data; paragraph/cache
  updates remain correct across edits, syntax arrivals, scale changes, and inlays.

## Follow-up candidates

- Index annotations/carets by visible line instead of repeatedly scanning all data.
- Move destruction of large retired syntax caches off the UI thread.
- Avoid synchronous whole-document parsing/scanning for semantic region expansion,
  delimiter expansion, and conflict navigation.
- Stream saves from immutable Rope snapshots on a worker, validating saved revision.
- Virtualize GUI buffer-picker candidates.

## Measurement strategy

Use release builds and record input-handler/draw p50, p95, and p99 durations plus
allocation counts. Exercise large source files, select-all, large directories and
agendas, long single-line files, thousands of cursors, and repositories with many
changed files. Report measured results separately from complexity improvements.

## Implementation log

- 2026-10-03: Tracking plan created. No performance measurements taken yet.
- 2026-10-03: Step 1 completed in `src/ui.rs`. Selection painting now shares the
  replacement-match overlay implementation. Line ranges are intersected with the
  viewport before traversal; visual column ranges are clipped before coordinate
  conversion. Row traversal is bounded by viewport height per range, regardless
  of the selected document length. Existing visual-column calculation costs for
  long lines remain covered by step 7.
  - Added five regression tests covering bounded traversal, a 140,000-line
    selection, offscreen row/column offsets of 65,536, partial rows, horizontal
    scrolling, tabs, wide characters, exclusive ends, EOF, empty surfaces/buffers,
    and disjoint primary/secondary selections. Rendering cases exercise both
    selection and replacement-match paths and verify cells outside the surface.
  - `cargo test`: passed, 471 tests passed, 13 ignored, 0 failed. Initial cold
    compilation exceeded the command timeout; the subsequent run completed.
  - `git diff --check`: passed.
  - `cargo fmt --all -- --check`: reported existing formatting differences across
    the repository. Formatting suggestions for the new code were applied;
    unrelated formatting differences were left for a separate cleanup.
  - Updated `AGENTS.md` with the viewport-bounded overlay invariant.
  - No release-build timings or allocation measurements claimed.
  - Committed as `622e6cf` (`Bound selection overlays to the visible viewport`).
- 2026-10-03: Step 2 completed. Terminal Dired, Agenda, and keybindings renderers
  accept viewport start/height and format only that window. Drawing consumes those
  lines directly, removing the whole-mode `Text` construction and visible-line
  cloning. Global cursor indices and empty-buffer placeholders are preserved.
  - `DiredState` caches the directory-wide details name width at construction and
    entry replacement. `build_rows_window` uses that width for visible entries,
    preserving alignment when the longest name is offscreen. Whole-model row
    construction remains available for buffer text updates; it skips width
    calculation when details are disabled.
  - Added six regression tests covering 10,000-row windows, global cursor
    highlighting, marked entries, buffer-text consistency, end/empty/zero-height
    windows, Unicode directory names and their trailing slash, offscreen details
    alignment, and cache updates after filter cancellation, refresh, deletion,
    directory changes, and an empty directory.
  - `cargo test`: passed, 477 tests passed, 13 ignored, 0 failed.
  - `git diff --check`: passed.
  - `rustfmt --check --edition 2024 src/ui.rs src/editor.rs src/app/dired.rs
    src/app/tests/dired.rs`: remaining differences are pre-existing formatting;
    new code follows formatter output.
  - Updated `AGENTS.md` with windowed rendering and width-cache invariants.
  - No release-build timings or allocation measurements claimed.
  - Committed with step 3 as `5d72909`
    (`Window major-mode rendering and bound indentation inference`).
- 2026-10-03: Step 3 completed in `src/editor.rs` and app regression coverage.
  Enter and structural indent/dedent now use bounded local inference instead of
  walking/allocating the document prefix. Blank-line inheritance is resolved in
  that same pass. Multi-cursor Enter shares sampled prefixes and same-line
  inference against its immutable pre-edit Rope, retaining each cursor's local
  style and one undo transaction.
  - Smart Enter reads Rope slices/iterators rather than allocating complete text
    before and after the cursor. Only indentation to be inserted is copied;
    copying unusually long actual indentation still scales with that output,
    preserving it rather than truncating it to the sampling budget.
  - Local precedence preserves existing choices: tabs win over spaces; the
    smallest positive space indentation selects one/two spaces or four spaces
    for larger widths; inconclusive samples fall back to the file-type preference
    and then four spaces. The intentional locality changes are documented above
    and in `AGENTS.md`.
  - Added seven regression tests covering 10,000/20,000-line documents, overlapping
    sample reuse, same-line and different-local-style cursors, undo/redo, local and
    distant blank-line inheritance, preference fallback, long whitespace samples,
    delimiter budgets, and a 100,000-character Unicode line.
  - `cargo test`: passed, 484 tests passed, 13 ignored, 0 failed, including existing
    CRLF, Markdown, and multi-cursor tests.
  - `rustfmt --check --edition 2024 src/editor.rs`: passed. The core app test file
    retains pre-existing formatting differences; new-code suggestions were applied.
  - `git diff --check`: passed.
  - No release-build timings or allocation measurements claimed.
  - Committed with step 2 as `5d72909`.
- 2026-10-03: Step 4 completed. `src/app/previews.rs` schedules preview loads from
  service updates and applies `DiredPreviewReady` / `FindPreviewReady` events.
  Drawing borrows cached Dired text; consult-find input only schedules work or
  switches to an already-open/cached buffer, with no preview filesystem checks.
  - Each flow has one active load and one latest desired selection. Cancellation
    bumps its generation but keeps the active slot occupied until the obsolete
    reply arrives, bounding concurrent IO even on slow filesystems.
  - Dired retains six previews keyed by buffer id/revision/path; refreshed entry
    lists invalidate stale content. Its worker caps reads at 2 MiB, directory
    enumeration at 1,000 entries, output at 200 rows, and line text at 1,024
    characters plus a truncation marker. Directory previews now show a sorted
    bounded sample with a limited-output indicator rather than enumerating and
    sorting every child on each redraw.
  - Consult-find uses a 120 ms debounce and a four-Rope picker-session cache.
    Oversized, binary, non-regular and unreadable files produce a preview status
    without installing a partial editable buffer. Explicit file opening remains
    available. Cache entries are cleared on picker completion/reopening and
    filesystem-cache invalidation.
  - Find replies validate generation, query/candidate, focus, pane, picker origin,
    and current buffer id/revision/cursor. Dired replies validate current selection,
    revision, visibility and generation. Existing opened/edited buffers take
    precedence; cancelling a dirty transient preview preserves its edits.
  - Frontend-managed GUI previews opt out of these core loads. Filesystem work runs
    inline only in deterministic tests, which can advance the debounce clock.
  - Added nine tests covering debounce/coalescing, stale origins and generations,
    cache capacities and reuse, missing-file retry behavior, accept/cancel,
    preservation of edited buffers, Dired refresh invalidation, bounded Unicode
    lines/directories, size/binary/UTF-8 checks, and full editable preview contents.
    Updated the terminal redraw regression to collect cached previews in service
    steps before drawing.
  - `cargo test`: passed, 493 tests passed, 13 ignored, 0 failed.
  - `cargo check`: passed for production worker branches; only the pre-existing
    `status_snapshot` dead-code warning remains.
  - `rustfmt --check --edition 2024 src/app/previews.rs`: passed. Other touched
    files retain pre-existing formatting differences; new suggestions were applied.
  - `git diff --check`: passed.
  - Updated `AGENTS.md`, including the existing background cold consult-find walk.
  - No release-build timings or allocation measurements claimed.
  - Committed as `3030e32` (`Move Dired and consult-find previews off the UI thread`).
- 2026-10-03: Step 5 completed. A lazy `cigar-consult-line` worker now owns line
  indexing, query ranking and disposal of old indexes. Both cold indexing and
  hot-query scans are off the UI thread; the app hands off structurally shared
  Rope snapshots and receives/copies at most 200 candidates.
  - The worker caches two buffer/revision indexes. Preview extraction copies only
    160 characters and strips complete Rope line endings; long whitespace prefixes
    may still be inspected to classify blank lines on the worker, without whole-line
    string allocation. Normalized keys are reused across query updates, sharing the
    label when it is already lowercase. Index memory scales with nonblank line count
    and bounded preview length, rather than arbitrary full-line lengths.
  - Each query is normalized once. A bounded heap selects the best 200 before
    materializing candidates and sorting that final set; score/label tie-breaking,
    line-number search, annotation matches and empty-query document order match the
    prior implementation. The shared `FuzzyQuery` also eliminates repeated needle
    normalization and temporary lowercase character vectors in other pickers.
  - There is one active job and one latest pending query. Changing queries cancels
    obsolete ranking but lets unchanged-source indexing finish for reuse. Changed
    sources, sessions, focus or origins reject obsolete results; source cancellation
    is checked between lines and within long whitespace runs. Closed-buffer cache
    removal and index eviction happen on the worker. Quit/drop cancels and joins it.
  - Enter during loading keeps the picker open instead of treating pending results
    as no matches. Acceptance refreshes stale-revision candidates. Command-picker
    completion now runs its cleanup before executing commands that open a new
    picker, preserving the new consult-line session and cancel origin.
  - Added eight regression tests: full-sort ranking equivalence over 750 entries
    (including Unicode case folding, ties, annotations, empty and unmatched queries),
    bounded long-line previews/line endings, index reuse and revision invalidation,
    cache limits/cancellation, stale origins and reopened sessions, query coalescing
    and loading acceptance, real worker delivery/forget/shutdown, and app navigation
    beyond the first 200 rows plus command-picker and revision-refresh integration.
  - `cargo test --quiet`: passed, 501 tests passed, 13 ignored, 0 failed.
  - `cargo check`: passed; only the pre-existing `status_snapshot` dead-code warning.
  - `rustfmt --check --edition 2024 src/app/consult_line.rs src/app/helpers.rs
    src/app/minibuffer.rs`: passed, including the new worker test module.
  - `git diff --check`: passed. Other touched files retain existing formatting
    differences; new code follows formatter output.
  - Updated `AGENTS.md` with indexing, ranking, cancellation and shutdown invariants.
  - No release-build timings or allocation measurements claimed.
- 2026-10-03: Step 6 completed. The remaining file stage/unstage, stage-all,
  commit, discard-path and amend mutations now use the existing Git operation
  worker/event boundary. Successful results refresh Git status; failures update
  status without blocking editor input. Destructive operations remain confirmation
  gated, and discard/amend still pass through the existing confirmation flow.
  - Stage-all now computes changed paths once, discovers one repository/filter
    context, clones/updates one index for all changed paths, clears extensions once,
    and writes the index once. Single-file staging shares the same path-to-index
    helper. Stash preparation also reuses its filter pipeline across paths.
  - Added a batch staging integration test covering a modified file, multiple
    untracked files, a deletion, and the staged count. Existing stage, stage-all,
    commit, amend, discard, and stale Git-operation tests pass.
  - `cargo test --quiet`: passed, 502 tests passed, 13 ignored, 0 failed.
  - `cargo check`: passed; only the pre-existing `status_snapshot` dead-code warning.
  - `rustfmt --check --edition 2024 src/app/git_status.rs`: passed.
  - `git diff --check`: passed.
  - Updated Git background-work notes in `AGENTS.md`.
  - No release-build timings or allocation measurements claimed.

Next implementation step: **7. Bound terminal long-line work**.
