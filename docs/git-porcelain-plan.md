# Git Porcelain Plan

## Goal

Build a Magit-style git porcelain for Cigar as a dedicated major mode backed by `gix`, without shelling out to the system `git` binary.

## Design Constraints

- Use `gix` for repository discovery, status inspection, index mutations, stash, and commit flows.
- Keep git behavior in app/domain code, not in `src/ui.rs`.
- Model the porcelain as a dedicated major mode with a single shared status buffer per repository, similar to dired's single-buffer workflow.
- Prefer a useful vertical slice over broad but shallow git coverage.

## Proposed Buffer Shape

Status buffer sections should render as plain text rows with stable, app-owned metadata:

- Repository header
- Branch / HEAD / upstream summary
- Staged changes
- Unstaged changes
- Untracked files
- Stashes
- Recent commits (optional later)
- Branches

Each visible row should map to a typed item in app state so key actions can target the current row without reparsing buffer text.

## Phase 1: Vertical Slice

- [x] Add `gix` dependency and a new git porcelain module
- [x] Add a new `MajorMode::GitStatus(...)` state in `src/editor.rs`
- [x] Add a command to open the porcelain from the current project root
- [x] Bind `F6` to open or refresh the current repository status buffer
- [x] Render repository summary, staged, unstaged, and untracked sections
- [x] Support row navigation with a highlighted active row
- [x] Stage current file target
- [x] Unstage current file target
- [x] Discard current unstaged file change with confirmation
- [x] Refresh the buffer

## Phase 2: Common Write Actions

- [x] Commit flow via minibuffer prompt
- [x] Stash push flow with optional message
- [x] Stash apply / pop on selected stash row
- [x] Open diff preview for the selected row
- [x] Open file from selected row

## Phase 3: Quality and Depth

- [x] Dedicated git diff buffer mode with hunk navigation
- [x] Refresh diff preview in place
- [x] Return from diff preview to the originating status buffer
- [x] Hunk-level stage / unstage for file diffs
- [x] Hunk-level discard for unstaged file diffs with confirmation
- [x] Section folding / expansion in the status buffer
- [x] Recent commits section with diff preview
- [x] Amend latest commit from the recent-commits section
- [x] Shared typed git target layer for status and diff actions
- [x] Branch checkout / branch create
- [x] Previous-branch checkout from `HEAD` reflog history
- [x] Branch delete with confirmation
- [x] Upstream / ahead-behind branch summary in the status header
- [x] Recent branches section from `HEAD` reflog history
- [x] `HEAD` reflog commit section with commit diff preview
- [x] Commit / branch transient-style popups
- [x] Section visibility cycling and section-to-section navigation
- [ ] Push / pull if `gix` support is mature enough for the desired UX
- [ ] Patch-level staging if the implementation remains maintainable
- [ ] Better commit history and stash detail rendering

## Suggested Key Model

Initial bindings inside git status mode:

- `g`: refresh
- `Tab`: collapse / expand current section
- `Shift-Tab`: collapse / expand all sections
- `?`: show mode help
- `n` / `p`: next / previous section
- `s`: stage current item
- `u`: unstage current item, or apply selected stash row
- `k`: discard current item with confirmation
- `c`: start commit
- `C`: open commit action popup
- `A`: amend the selected latest commit
- `b`: open branch action popup
- `z`: start stash, or pop the selected top stash row
- `d`: preview diff for the current item
- `Enter`: open file, preview the selected stash or commit-like row, or checkout the selected branch row

This should stay intentionally small for the first pass.

Bindings inside git diff mode:

- `n` / `p`: next / previous hunk
- `s`: stage current hunk from an unstaged file diff
- `u`: unstage current hunk from a staged file diff
- `k`: discard current hunk from an unstaged file diff
- `g`: refresh current diff
- `q`: close diff and return to status

## Suggested Implementation Order

1. Add repository discovery and an app-owned snapshot model for git status data.
2. Add the new major mode and buffer creation / reuse flow.
3. Render sectioned status text plus row metadata.
4. Add `F6`, `M-x git-status`, and mode-specific input dispatch.
5. Implement stage / unstage / refresh.
6. Implement commit and stash minibuffer flows.
7. Add tests for repository discovery, rendering, row targeting, and write actions.

## Open Questions

- Whether the first version should be repository-global only, or support subdirectory-relative filtering later.
- Whether `Enter` should default to file-open or diff-preview.
- Whether hunk-level staging should wait until after file-level actions are stable.
