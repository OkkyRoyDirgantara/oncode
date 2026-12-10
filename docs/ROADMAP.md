# OnCode Roadmap: v0.4

| | |
|---|---|
| **Status** | Implemented (all phases), not released yet. Where the code differs from the design below is listed in [section 14](#14-implementation-notes) |
| **Date** | December 3, 2026 |
| **Builds on** | [Design v1.0 (native)](DESIGN.md) and the [roadmap for v0.3](archive/ROADMAP-v0.3.md). Both are implemented and released as v0.3.0 |
| **Scope** | The features planned for v0.4, in phases, with a design for each. Candidates for later releases are listed without a design |

v0.3 closed the gap in basic editor actions and added the Git and pull request features of the previous roadmap. The gaps that remain are smaller, but people notice them every day:

- people do not learn that a new version exists;
- there is no quick way to share a link to a line on GitHub or GitLab;
- right-clicking in the editor shows only Cut, Copy, and Paste, without OnCode's own commands;
- the pull request tab lacks the commit list, and review comments are not shown in the diff;
- there are no breadcrumbs and no outline.

This roadmap plans those first. It ends with **SFTP sync and deploy**, for projects that are deployed by copying files to a server.

Code references use a file path and a symbol name, not line numbers, so they stay valid while the code moves. They were checked against the tree on the date above.

## Table of Contents

1. [Summary](#1-summary)
2. [Shared Constraints](#2-shared-constraints)
3. [Phase 0: Release and Packaging Chores](#3-phase-0-release-and-packaging-chores)
4. [Phase 1: New-Version Notification](#4-phase-1-new-version-notification)
5. [Phase 2: Open on Remote and Copy Permalink](#5-phase-2-open-on-remote-and-copy-permalink)
6. [Phase 3: Editor Context Menu](#6-phase-3-editor-context-menu)
7. [Phase 4: Pull Request Tab](#7-phase-4-pull-request-tab)
8. [Phase 5: Breadcrumbs and Outline](#8-phase-5-breadcrumbs-and-outline)
9. [Phase 6: SFTP Sync and Deploy](#9-phase-6-sftp-sync-and-deploy)
10. [Later](#10-later)
11. [Not Planned, or Needs the Project Owner](#11-not-planned-or-needs-the-project-owner)
12. [Open Questions](#12-open-questions)
13. [Changes to the Design Document](#13-changes-to-the-design-document)
14. [Implementation Notes](#14-implementation-notes)

---

## 1. Summary

Sizes: **S** is a day or less of work including tests, **M** is a few days, **L** is a week or more.

| Phase | Contents | Size |
|---|---|---|
| **P0 Chores** | Fail a release whose tag does not match the version; pin cargo-packager; `.deb` maintainer and homepage; repository URL; a real-world check of v0.3 | S each |
| **P1 New-version notification** | Check GitHub Releases at most once a day and offer the download; Help → Check for Updates | M |
| **P2 Open on remote** | Open the active file or a commit on GitHub/GitLab; Copy Permalink with the selected lines | S–M |
| **P3 Editor context menu** | A right-click menu with language, editing, and Git commands | M |
| **P4 Pull request tab** | The PR's commit list; review comments shown and written inside the diff | M |
| **P5 Breadcrumbs and Outline** | Symbol ranges and a shared symbol cache; breadcrumbs above the editor; an Outline view | M–L |
| **P6 SFTP** | Map a local folder to a server folder, with menus placed as in VS Code's SFTP extension: upload on save, upload/download, Upload Changed Files from Source Control, sync with a preview, diff with the server, Remote Explorer with Open SSH in Terminal | L |

Target release: **v0.4** (see [open questions](#12-open-questions) for splitting it). The phases do not depend on each other. Only P3's menu grows when P2 and P6 register their commands, and that happens without changes to P3. Recommended order: P0, then P1–P3 (small, and visible at once), then P4 and P5, then P6, the largest.

---

## 2. Shared Constraints

These apply to every feature below. The editor component's limits described in the [v0.3 roadmap](archive/ROADMAP-v0.3.md#2-shared-constraints) still apply: only the first selection can be read, and a block edit is sent as one `apply_lsp_edits` edit.

**Right-click menus in the editor.** The only working hook is the `Editor` element's `.context_menu(|menu, window, cx| …)` (gpui-component `src/input/editor.rs`). Calling `EditorState::on_context_menu` directly does not last, because the `Input` element sets its own handler again on every render.

The builder receives an empty gpui-component `NativeMenu` (`menu`, `menu_with_disabled`, `submenu`, `separator`). It returns the whole menu; the default items are not added. Items carry a gpui `Action`. OnCode commands are reached through the existing `oncode::MenuCommand { id, key }` action (`crates/oncode-ui/src/app_menu.rs`), which runs the command in the active window. On Linux the menu is drawn as a popup; on macOS and Windows it is the system menu.

**The diff component already supports annotations.** gpui-component's `Diff` (`src/diff/mod.rs`) has:
- `annotations` with one `render_annotation` renderer;
- `gutter_markers` with `render_gutter_marker`;
- `decorations`;
- `on_add_annotation`, which shows a "+" button on hover and at the end of a selection;
- `on_line_click` and `on_line_hover`.

`DiffView::render_body` (`crates/oncode-ui-diff/src/diff_tab.rs`) uses only `annotations`, `render_annotation`, and `on_line_click`, for its stage actions. No other crate has a way to add anything to a diff yet. [7.2](#72-review-comments-inside-the-diff) adds one.

**Network.** HTTP goes through reqwest with rustls and the system proxy, in `oncode-forge` (`http::client`: UA `OnCode`, 10 s connect and 30 s total timeouts). UI crates do not depend on reqwest. New network code lives in a backend crate and is called through an `oncode-core` API with `spawn_core`.

**Trust.** A project file that makes OnCode contact a server or run a program (P6's `.oncode/sftp.json`) is read only in trusted folders, like `.oncode/settings.json` and the `USER_ONLY` keys (`crates/oncode-core/src/settings.rs`).

**Shortcuts and commands.** As before:
- default keys follow VS Code per platform;
- every action is a command with an id that can be rebound in `keybindings.json`;
- every command appears in the command palette and in the relevant menu.

**Tests.**
- Headless view tests (`#[gpui_kit::test]`) run against the real backend.
- Forge features add `wiremock` fixtures in the test file that needs them.
- LSP features extend the mock server (`crates/oncode-lsp/src/mock.rs`).
- SSH features use the private `sshd` started by `crates/oncode-ui-scm/tests/ssh.rs`.
- A test repository can give a remote a github.com-style URL and still fetch from a local bare repository with `git config url.<local path>.insteadOf <url>`. That lets forge view tests use git and the mock API together, which the PR tab tests could not do so far.
- Tests never wait on GPUI timers.

---

## 3. Phase 0: Release and Packaging Chores

All of these are size S.

| Problem | Where | Fix |
|---|---|---|
| **A release can carry the wrong version.** The first v0.3.0 tag pointed at a commit whose `Cargo.toml` still said 0.2.0, so the draft release got `…_0.2.0_…` installers | `.github/workflows/release.yml` | A small `verify-version` job on ubuntu that the `build` job lists in `needs:`. It fails when `${GITHUB_REF_NAME#v}` differs from `version` under `[workspace.package]` in `Cargo.toml`. It runs only for tags, so a mismatch fails once, before the five builds start |
| **cargo-packager is not pinned.** CI installs the newest release, so a new version can change the packages without any change in the repository | `cargo install cargo-packager --locked` in `release.yml` | `--version 0.11.8`, the version the packaging was checked with. Upgrade it on purpose |
| **The `.deb` has an empty `Maintainer:` field and no `Homepage:`.** cargo-packager writes `Maintainer` from the packager's `authors` (falling back to Cargo's `package.authors`), and neither is set | `[package.metadata.packager]` in `app/Cargo.toml` | Set `authors` (the value comes from the project owner, see [open questions](#12-open-questions)) and `homepage`. Keep the package name `on-code`: renaming it would leave 0.3 installs side by side with the new package, and cargo-packager's Debian config has no `Replaces`/`Conflicts` keys to handle that |
| **The code does not know its own repository.** The GitHub slug appears only in `README.md` | `[workspace.package]` in `Cargo.toml` | Add `repository = "https://github.com/OkkyRoyDirgantara/oncode"`. [P1](#4-phase-1-new-version-notification) reads it through `env!("CARGO_PKG_REPOSITORY")`, and the packager's `homepage` can use the same URL |
| **v0.3's forge and LSP features were tested only against mocks** (wiremock and the mock language server), and [DESIGN.md §15.6](DESIGN.md#156-never-run-yet) "Never run yet" predates the release builds on real macOS and Windows runners | — | Before new work, try on real services: merge and review on github.com and gitlab.com; signature help and Go to Symbol with a real language server (rust-analyzer, typescript-language-server); each installer on its OS. The project owner updates §15.6 with what has been run |

---

## 4. Phase 1: New-Version Notification

**What.** OnCode tells people when a newer release exists. About 10 seconds after launch, at most once a day, it asks GitHub for the latest release. When that release is newer than the running version, a notification offers it:

```
┌───────────────────────────────────────────────┐
│ OnCode 0.4.0 is available                     │
│ You are using 0.3.0.                          │
│                [Skip This Version] [Download] │
└───────────────────────────────────────────────┘
```

**Download** opens the release page in the browser, where the installers are. **Skip This Version** hides that version for good; a newer one is offered again. Help → **Check for Updates…** checks right away. It ignores the daily limit and the skipped version, and says "OnCode is up to date" when there is nothing newer.

**Design.**

- **Backend.** New `crates/oncode-forge/src/release.rs` with `latest_release(api_base, repo: &RepoRef) -> Result<Release { tag, html_url }>`.
  - It sends an unauthenticated `GET {api_base}/repos/{owner}/{name}/releases/latest`. GitHub leaves drafts and pre-releases out of this answer, so a draft never triggers a notification.
  - It reuses `http::client()`, so the system proxy and the timeouts apply.
  - The repository comes from `env!("CARGO_PKG_REPOSITORY")` ([P0](#3-phase-0-release-and-packaging-chores)), parsed with the existing `parse_remote_url` (`crates/oncode-forge/src/remote.rs`). A fork that changes that one line checks its own releases.
- **Decision as a pure function.** `should_notify(current, latest, skipped, last_check, now)` in a new `crates/oncode-core/src/api/update.rs`.
  - Tags are `vX.Y.Z`; versions are compared with the `semver` crate, already in `Cargo.lock` as an indirect dependency, which becomes a direct one.
  - The core API `update_check(core, manual)` wraps the request and this decision.
- **Remembered state.** `Persisted` in `crates/oncode-core/src/store.rs` (`state.json`) gains `last_update_check` and `skipped_version`, with a getter and setter each on `Store`.
- **Setting.** `workbench.checkForUpdates` (bool, default `true`).
  - `WorkbenchSettings` derives `Default`, which would give `false`, so it gets a manual `Default`, as `FilesSettings` does.
  - The key is added to `USER_ONLY`, so a project cannot turn the check on or off.
  - It is shown in Settings → Workbench through a new entry in `FIELDS` (`crates/oncode-ui-settings/src/model.rs`), and the test that lists every field in order is updated.
- **When.** One task per process, started in `app/src/main.rs` after the first window opens. It is not started in `oncode_ui::init`, which the test harness calls.
- **The notification.**
  - It uses gpui-component's `Notification` with `.action` / `.content`, as `crates/oncode-ui-scm/src/prompts.rs` (`toast`, `ToastAction`) already does for toasts with buttons.
  - It has a fixed id (`id1::<UpdateNotice>(version)`), so it never shows twice.
  - Download uses `cx.open_url` and accepts only `http`/`https` URLs, as `safe_external_url` in `crates/oncode-ui-forge/src/util.rs` does.
- **Command.** `update.check` "Check for Updates…", added to the Help menu in `crates/oncode-ui/src/menubar.rs`.
- **Errors.**
  - An automatic check that fails (offline, rate limit, no release yet) is only logged.
  - A manual check shows the error in a toast.
- **Privacy.** The request carries no identifier: just the user agent, and the IP address that any connection reveals. The setting turns it off completely.

**Limits.** Notify only. Downloading and installing the update needs a signing key and a published manifest ([section 11](#11-not-planned-or-needs-the-project-owner)). A `.deb` in `/usr/bin` could not replace itself without root anyway.

**Tests.**
- wiremock tests for `latest_release`: a normal answer, 404 when the repository has no release, and 403 for a rate limit.
- Unit tests for `should_notify`:
  - an older or equal version;
  - the skipped version, and a newer one after it;
  - within 24 hours, and a manual check that ignores both.
- A view test with the API base pointed at wiremock (the base is a field of `Core`, default `https://api.github.com`): `update.check` shows the notification, and Skip stores the version.

**Size.** M.

---

## 5. Phase 2: Open on Remote and Copy Permalink

**What.**
- **Copy Permalink** puts on the clipboard a link to the active file at the current commit, with the selected lines. Example: `https://github.com/acme/app/blob/3f2c…/src/main.rs#L10-L14`.
- **Open on Remote** opens that link in the browser.
- In the Graph, a commit's menu gets **Open Commit on Remote** and **Copy Commit Link**.

These are the links people paste into chats, issues, and reviews.

**Design.**

- **URL builder.** New pure module `crates/oncode-forge/src/web_links.rs`:

  | Link | GitHub | GitLab |
  |---|---|---|
  | File at a commit | `{web}/{owner}/{name}/blob/{sha}/{path}` | `{web}/{owner}/{name}/-/blob/{sha}/{path}` |
  | Lines | `#L10` or `#L10-L14` | `#L10` or `#L10-14` |
  | Commit | `{web}/{owner}/{name}/commit/{sha}` | `{web}/{owner}/{name}/-/commit/{sha}` |

  Each path segment is percent-encoded (spaces, `#`, `?`). GitLab subgroups are already part of `RepoRef.owner`. The base `{web}` is `ForgeHost::web_base` when a logged-in account matches the host, which covers GitHub Enterprise and self-hosted GitLab. Otherwise it is `https://{host}`, as `forge_context` (`crates/oncode-core/src/api/forge.rs`) builds it.
- **Which remote.**
  - First choice is the remote of the current branch's upstream (`RepoSnapshot.upstream.name`, for example `origin/main`). It is matched against `Repo::remotes()` by the longest name that prefixes it, because remote names may contain `/`.
  - Otherwise `origin`, then the first remote.
  - The forge kind is decided as in `forge_context`. A remote that is neither GitHub nor GitLab (Gitea, Bitbucket) gets the message "Only GitHub and GitLab remotes are supported".
- **Which commit.**
  - The full sha of HEAD, so the link keeps pointing at the same text after the branch moves.
  - New `Repo::is_on_remote(sha, remote)` in `crates/oncode-git/src/ops.rs` runs `git for-each-ref --contains <sha> --count=1 refs/remotes/<remote>/`.
  - When HEAD is not on the remote yet, the link is still copied or opened, with a warning toast: "HEAD is not pushed to origin yet; the link will not work until it is."
- **Which lines.**
  - The selection becomes lines as in `line_history_of_active` (`crates/oncode-ui-graph/src/lib.rs`).
  - Those lines are mapped to HEAD's lines with `map_lines_to_head` (`crates/oncode-ui-graph/src/paths.rs`), so unsaved edits above the selection do not shift the anchor.
  - Lines that exist only in the editor give a link without an anchor and a note.
- **Commands.**
  - `git.openFileOnRemote` "Open on Remote" and `git.copyPermalink` "Copy Permalink".
  - They are registered in `crates/oncode-ui-graph/src/lib.rs` next to `git.lineHistory`, whose crate already has `locate_in_repo` and `map_lines_to_head`.
  - Like the other Git commands there, they exist only in trusted folders inside a repository.
  - They appear in the Git menu, the command palette, and [P3](#6-phase-3-editor-context-menu)'s editor menu. The Explorer's file menu (`build_menu` in `crates/oncode-ui-explorer/src/explorer.rs`) gets "Open on Remote", without lines.
- **Graph.** `commit_menu` (`crates/oncode-ui-graph/src/menus.rs`) gets two items:
  - "Open Commit on Remote", through a new `GitAction::OpenUrl`;
  - "Copy Commit Link", through the existing `GitAction::Copy`.

**Limits.**
- GitHub and GitLab only.
- A self-hosted server reached over plain `http` or a custom web port is linked as `https://{host}` unless a logged-in account gives its real base.

**Tests.**
- Unit tests for the builder: GitHub and GitLab, a GitLab subgroup, a GitHub Enterprise base, a path with spaces and `#`, one line and a range.
- A git test for `is_on_remote`: pushed, then not pushed.
- A view test with a repository whose remote URL is `https://github.com/acme/app.git` (nothing is fetched): select lines, run `git.copyPermalink`, and read the expected URL from the test clipboard. An unpushed commit shows the warning.

**Size.** S–M.

---

## 6. Phase 3: Editor Context Menu

**What.** Right-clicking in the editor shows OnCode's own commands, as in VS Code:

```
Go to Definition                F12
Find References                 Shift+F12
Rename Symbol                   F2
Show Code Actions               Ctrl+.
────────────────────────────────────────
Go to Symbol in Editor…         Ctrl+Shift+O
Format Document                 Shift+Alt+F
Change All Occurrences          Ctrl+Shift+L
────────────────────────────────────────
Cut                             Ctrl+X
Copy                            Ctrl+C
Paste                           Ctrl+V
────────────────────────────────────────
Toggle Line Comment             Ctrl+/
Toggle Block Comment            Shift+Alt+A
────────────────────────────────────────
Git                           ▸ Open Changes, Toggle Blame, Line History,
                                File History, Open on Remote, Copy Permalink
SFTP                          ▸ Upload, Download, Diff with Remote   (P6)
────────────────────────────────────────
Command Palette…                Ctrl+Shift+P
```

**Design.**

- `FileView::render` (`crates/oncode-ui/src/editor/view.rs`) passes `.context_menu(context_menu::build)` to the `Editor` element.
- New `crates/oncode-ui/src/editor/context_menu.rs` builds the menu the way `crates/oncode-ui/src/menubar.rs` builds the title-bar menus:
  - a static list of command ids, grouped by separators;
  - an id that is not registered in this window is left out, and one whose `when` is false is shown disabled.

  So other crates add items **just by registering their commands**. The Git items appear only in trusted repositories, the LSP items are disabled without a server, and P2's and P6's items appear once those phases exist. No new extension point is needed.
- Items run through `MenuCommand { id, key }`. The listed commands take no arguments and act on the active editor, which is the one just clicked. The key shown comes from the command's binding.
- Cut, Copy, Paste, and Select All dispatch the component's own actions (`gpui_base::input::{Cut, Copy, Paste, SelectAll}`). Their enabled state comes from `state.context_menu_capabilities()`: nothing to cut without a selection, nothing to paste in a read-only editor.
- New command `editor.showCodeActions` "Show Code Actions" dispatches the component's `ToggleCodeActions`. It gets no binding of its own, because the component already binds `Ctrl+.` (`Cmd+.` on macOS), as VS Code does. Before this, code actions had no command and no menu item.
- Right-clicking outside the selection first moves the cursor to the clicked position (component behavior). Go to Definition, Line History, and Copy Permalink therefore act on the line that was clicked.
- This also resolves a deviation recorded in the [v0.3 roadmap](archive/ROADMAP-v0.3.md#12-implementation-notes): Line History is now in the editor's right-click menu.

**Limits.** The menu is the same for every file type, apart from items hidden or disabled by their command's state. Per-language items are left for later.

**Tests.**
- A unit test of the list-to-entries step: an unregistered id is hidden, a false `when` disables, and separators collapse when a group is empty.
- A view test: right-click a line, find "Line History" by label, click it, and Line History opens for the clicked line (the pattern of `crates/oncode-ui-explorer/tests/explorer.rs`). If the drawn fallback menu cannot be found in headless tests, the test checks the builder's output instead.

**Size.** M.

---

## 7. Phase 4: Pull Request Tab

### 7.1 Commit list

**What.** The PR tab lists the pull request's commits (short hash, subject, author, time, oldest first), where today it shows only their number. Clicking a commit shows its changed files, and each file opens its diff. v0.2 had this list ([DESIGN.md §15.4](DESIGN.md#154-different-from-v02-or-not-yet-done)).

**Design.**

- The commits come from the repository, not the API. `forge_pr_files` (`crates/oncode-core/src/api/forge.rs`) already fetches the PR head into the hidden ref `refs/oncode/pr/<n>` and computes `base` with a merge-base. It now also runs `git_log` with `LogQuery { revs: ["{base}..refs/oncode/pr/<n>"], .. }`.
  - It costs no extra API calls, works the same for GitHub and GitLab, and always matches the changed files shown next to it.
  - `check_ref` accepts the range as it is.
- `PrFiles` gains `commits` (capped at 250, the most GitHub's API lists, with "and N more") and `head_oid`, the sha of the fetched head. Today `head` is only the ref name.
- Clicking a commit expands it in place with its files (`git_commit_detail`). Each file opens `DiffSource::Commit { oid, parent: None }` through `oncode_ui_diff::open_diff`, as the Graph's commit details do (`crates/oncode-ui-graph/src/graph_tab.rs`).
  - It does not use `git.showCommit`. The Graph runs with `--exclude=refs/oncode/*`, so a commit reachable only from the PR ref never becomes a row, and the reveal hunt would page through up to 20,000 rows before giving up.
- When the fetch fails, or the folder is restricted, the count from the API stays, as today.

**Size.** S–M.

### 7.2 Review comments inside the diff

**What.** Opening a changed file from the PR tab shows each review thread under the line it belongs to, with a marker in the gutter. Hovering a line, or selecting lines, shows a "+" button that starts a new comment there. Replies and pending comments appear in the same place. Today all of this is a list in the PR tab, and a new comment needs its line number typed in.

**Design.**

- **An extension point in `oncode-ui-diff`.** A provider registry follows the pattern of `Buffers::set_line_hint_provider` (`crates/oncode-ui/src/editor/buffer.rs`).
  - Providers are keyed by repository root, `DiffSource`, and path.
  - A provider returns extra `DiffAnnotation`s (each with its own id name), `DiffGutterMarker`s, and an optional "add" handler.
  - The diff view observes a small notifier entity, so the PR tab can make it refresh after posting.
  - A registry survives the tab being rebuilt, because `TabKind::build` only sees the tab's parameters; holding the view after `open_diff` would not.
  - The dependency already points the right way: `oncode-ui-forge` depends on `oncode-ui-diff`.
- **`DiffView::render_body`.**
  - Drop the early return for sources without stage actions (`actions_for`), which today means a `Range` diff never gets annotations.
  - Merge the provider's annotations with the existing `diff-change` ones.
  - Let `render_annotation` dispatch by id name.
  - Pass the provider's markers to `gutter_markers` / `render_gutter_marker` and its handler to `on_add_annotation`.
- **Mapping.** `ReviewSide::Left` → `DiffSide::Original` and `ReviewSide::Right` → `DiffSide::Modified`, with the same line number, at `DiffLinePosition::new(PATCH_PATH, side, line)`. Outdated comments (`line: None`) stay in the PR tab's list, under "Outdated".
- **Thread block.**
  - Author, time, and body of each comment.
  - **Reply**, which reuses the tab's existing prompt and `reply`.
  - Pending comments, marked "Pending" with a remove button.
- **New comment.** The "+" handler receives a `DiffLineRange`. It asks for the body and calls `add_pending_comment` (`crates/oncode-ui-forge/src/views.rs`) with the side and the last line of the range: a single-line comment, as before. Multi-line comments are [later](#10-later).
- **Consistency.** A review is submitted against `detail.pull_request.head_sha`, while the diff shows the locally fetched head. When `PrFiles.head_oid` differs (someone pushed in between), the tab shows "The pull request changed since it was loaded" with Refresh, and Submit is disabled until then.
- **GitLab renames.** A comment on the old side of a renamed file sends `old_path` = the original path. Today both paths are the new one.

**Limits.** The diff keeps full context up to 40,000 lines; larger files keep 200 lines around each change. A comment outside those lines stays in the list only.

**Tests.**
- Diff provider: annotations render under their ids; clicking `("add-annotation", ix)` calls the handler with the right side and line.
- PR tab view test, with git fetching through `insteadOf` and the API on wiremock:
  - open a file diff from the tab;
  - the thread shows under its line;
  - "+" adds a pending comment;
  - the submitted review's body has the right path, line, and side;
  - a head that changed blocks Submit.
- A core test for the commit list, built like the existing `refs/pull/3/head` test in `crates/oncode-core/src/api/forge.rs`.

**Size.** M.

---

## 8. Phase 5: Breadcrumbs and Outline

### 8.1 Symbol ranges and a shared cache

Go to Symbol already gets a file's symbols, from the language server (`document_symbol_provider` in `crates/oncode-ui-lsp/src/symbols.rs`) or from text patterns (`text_outline` → `oncode_workspace::outline`). Its `SymbolItem` (`crates/oncode-ui/src/editor/goto_symbol.rs`) has only a start position and a depth. To know which symbols **contain** the cursor, it needs an end.

- **`SymbolItem` gains `end_line` and `end_column`.**
  - From the language server: `range.end`, the symbol's full extent. `selection_range` stays the position that the list jumps to.
  - From text patterns: the line before the next symbol at the same or a lower depth, or the end of the file. This is exact for indentation-based languages and approximate elsewhere. A tree-sitter outline is [later](#10-later).
- **New per-buffer cache `DocumentSymbols`** in `crates/oncode-ui/src/editor/`.
  - Refreshed 300 ms after `BufferEvent::Edited`, and right away on `Loaded`, `Saved`, and when a language server starts.
  - A generation counter drops answers to older requests.
  - The breadcrumbs and the Outline read it, and Go to Symbol in Editor can use it instead of asking again.

### 8.2 Breadcrumbs

**What.** A row above the editor shows where the cursor is:

```
src › services › auth.py  ›  class AuthService  ›  def login
```

It is updated as the cursor moves. Clicking a symbol opens Go to Symbol in Editor with that symbol highlighted. Clicking a folder or file reveals it in the Explorer.

**Design.**

- The row is drawn at the top of `FileView::render`'s ready state, with the same flat style as the conflict banner there. It uses gpui-kit's `Breadcrumb` / `BreadcrumbItem` (`on_click`), which OnCode does not use yet.
- The path is relative to the folder (`relative_to` in `crates/oncode-ui/src/editor/mod.rs`).
- The symbol chain is every cached symbol whose range contains the cursor, outermost first.
- The cursor is followed like `EditorStatus` (`crates/oncode-ui/src/editor/mod.rs`) and `SignatureWatch` (`crates/oncode-ui-lsp/src/signature.rs`) do it: observe the `EditorState` and compare the cursor. The row re-renders only when the chain changes.
- New command `explorer.revealInExplorer` "Reveal in Explorer View" reveals a path in the Explorer tree through the existing `Explorer::reveal`. The breadcrumb's path segments use it, and the editor tab menu can too. (`explorer.revealActiveFile` reveals in the system file manager instead.)
- Setting `editor.breadcrumbs` (default `true`). Images have no row.

### 8.3 Outline view

**What.** A sidebar view lists the active file's symbols as a tree. The symbol at the cursor is highlighted, and the list scrolls to keep it visible. Clicking a symbol moves the cursor there and focuses the editor.

**Design.**

- A `SidebarView` with id `outline`, registered with `register_sidebar` (`crates/oncode-ui/src/workbench.rs`).
  - Order 60, after Pull Requests (50), so the existing icons keep their places.
  - It follows the active editor through `WorkbenchEvent::ActiveTabChanged`, like `EditorStatus`.
- The cached symbols are already flattened in document order with a depth. The view draws them in a `uniform_list` (as the Explorer does), indented by depth, with a collapse toggle per symbol that has children.
- It has empty states for "No editor", "No symbols", and "Loading…".

**Tests** (8.1–8.3).
- The mock language server answers `documentSymbol` with nested symbols and full ranges: a `class` with indented `def`s inside it. Today it returns a flat list whose range is just the name.
- Unit tests: the containment chain at several cursor positions, the ends computed for the text-pattern fallback, and an older generation dropped.
- View tests:
  - the breadcrumb follows the cursor across two functions;
  - a click on a symbol highlights it in Go to Symbol;
  - the Outline is nested, and a click moves the cursor.

**Size.** M–L.

---

## 9. Phase 6: SFTP Sync and Deploy

### 9.1 What

Many projects are deployed by copying files to a server: PHP sites, static sites, scripts, configuration. P6 maps the open folder to a folder on a server over SFTP, in the style of VS Code's SFTP extension:
- **upload on save**;
- Upload and Download of files and folders;
- **Upload Changed Files**: every file Git reports as changed, in one step;
- **Sync** in either direction, with a preview of what will be transferred;
- **Diff with Remote**;
- a **Remote Explorer** to look at the server's files, with **Open SSH in Terminal**.

Files are always edited locally, so Git, language servers, and search work as usual. This is file transfer, not remote development, which stays a [non-goal](DESIGN.md#13-non-goals).

### 9.2 Where SFTP appears

The menus follow the placement of VS Code's SFTP extension (the Natizyskunk fork, v1.16.4), so people who switch find everything where they expect it.

**Starting.** There is **no SFTP menu in the title bar**. The one entry point before a folder is configured is **SFTP: Configure** in the command palette, which writes `.oncode/sftp.json` ([9.4](#94-configuration-and-trust)). Until that file exists, every other item below is hidden, and folders that do not use SFTP look exactly as before. The README's feature list names the command so it can be found.

**Once `.oncode/sftp.json` exists** (and the folder is trusted):

| Place | Items |
|---|---|
| Explorer, right-click a **file** | Upload, Download, Diff with Remote, Reveal in Remote Explorer |
| Explorer, right-click a **folder** | Sync Local → Remote, Sync Remote → Local, Upload Folder, Download Folder |
| Editor, right-click ([P3](#6-phase-3-editor-context-menu)) | Submenu `SFTP ▸` Upload, Download, Diff with Remote |
| Editor tab, right-click | Reveal in Remote Explorer |
| **Source Control** panel | An **Upload Changed Files** button in the header of the Changes and Staged Changes groups, next to Stage All ([9.6](#96-upload-download-and-sync)) |
| **Remote Explorer** (an SFTP icon at the bottom of the activity bar) | Refresh in the view title; a Download button on the row under the pointer; right-click a file: Open, Download, Diff with Local, Reveal in Explorer, Delete; right-click a folder: Download Folder, Delete; right-click the root: **Open SSH in Terminal** ([9.7](#97-diff-with-remote-and-remote-explorer)) |
| **Status bar** | "SFTP: staging" with the transfer in progress; a click switches profile |
| **Panel** | SFTP Output tab |
| **Command palette** | Every command: Configure, Test Connection, Set Profile, Upload/Download Active File, Upload Changed Files, Sync Local → Remote, Sync Remote → Local, Diff Active File with Remote, Open SSH in Terminal, Cancel All Transfers |

**Shortcut.** `Ctrl+Alt+U` runs Upload Changed Files on every platform, the extension's only binding. It is free in OnCode.

The items in other crates' menus (Explorer, Source Control, editor, tab) are shown when the SFTP command they run is registered in the window, as the title-bar menus already do in `crates/oncode-ui/src/menubar.rs`. `oncode-ui-scm` and `oncode-ui-explorer` therefore do not depend on the SFTP crate.

### 9.3 Connection

**Design.**

- New backend crate `oncode-sftp` (no UI) with the `russh-sftp` 4 dependency (Apache-2.0). Its `SftpSession::new` accepts any `AsyncRead + AsyncWrite + Unpin + Send + 'static` stream and needs only tokio. It does not need its own SSH implementation.
- **The SSH connection is the system `ssh`, as for Git.** A session is a child process started with the options OpenSSH's own `sftp` uses:

  ```
  ssh -oForwardX11=no -oPermitLocalCommand=no -oClearAllForwardings=yes
      -oRemoteCommand=none -oRequestTTY=no -oForwardAgent=no
      [-p port] [-l user] [-i identityFile] -s -- <host> sftp
  ```

  `RemoteCommand=none` and `RequestTTY=no` keep a `~/.ssh/config` entry from breaking the protocol.
- The environment is the one git commands get in `crates/oncode-git/src/runner.rs`:
  - `SSH_ASKPASS` = `oncode-helper`;
  - `SSH_ASKPASS_REQUIRE=force`;
  - `ONCODE_IPC_ENDPOINT` and `ONCODE_IPC_TOKEN`, from the same `HelperServer::register(OpContext)`.

  So the host key confirmation, the key passphrase, and the password become the dialogs OnCode already shows for Git (`classify_prompt`, `PromptKind::{Confirm, Secret}`). `~/.ssh/config` aliases, ssh-agent, ProxyJump, `known_hosts`, and hardware keys work exactly as they do for `git push`.
- The child's stdout and stdin are joined into one stream (`tokio::io::join`) and handed to `SftpSession::new`. Its stderr goes to the SFTP Output panel ([9.8](#98-output-status-bar-and-errors)).
- **Why not a pure-Rust SSH client.**
  - The behavior is the same as for Git, with the same config, agent, and known hosts.
  - The dialogs are already built and tested against a real `sshd`.
  - There is no crypto stack to maintain or update.

  The cost is that `ssh` must be on `PATH`. macOS and Linux have it; Windows 10 and later ship OpenSSH, and Git for Windows brings its own. Without it, connecting fails with a clear message. An optional user-only setting `sftp.sshPath` points to another `ssh`.
- **Session lifecycle.**
  - One session per folder and profile.
  - Requests run concurrently on it; folder transfers move at most 4 files at a time.
  - It is closed after 10 minutes without use and when the folder closes.
  - When the child has exited (network change, server restart), the next operation reconnects transparently.
- **Remembered passwords (opt-in).** The password dialog of an SFTP connection gets a "Remember in the system keychain" checkbox.
  - The password is stored with the `keyring` crate, already used for forge tokens (`crates/oncode-forge/src/store.rs`), under `user@host`.
  - `OpContext` gains an optional keychain key. When it is set, a `Secret` prompt ending in `'s password:` is answered from the keychain before any dialog.
  - If the server rejects it (ssh asks again), the dialog appears and offers to replace the stored password.
  - Passwords never go into files.

```mermaid
sequenceDiagram
    participant UI as OnCode window
    participant Core as oncode-sftp
    participant SSH as ssh (system)
    participant Helper as oncode-helper
    participant Server as SSH server
    UI->>Core: first SFTP operation for this folder and profile
    Core->>Core: HelperServer.register(OpContext) returns a token
    Core->>SSH: spawn ssh -s -- host sftp with SSH_ASKPASS set
    SSH->>Server: connect and exchange keys
    alt host key not in known_hosts
        SSH->>Helper: Are you sure you want to continue connecting?
        Helper->>Core: prompt over the local socket
        Core->>UI: confirm dialog with the fingerprint
        UI-->>Core: Yes
        Core-->>Helper: yes
        Helper-->>SSH: yes, ssh records the key
    end
    SSH->>Server: authenticate with agent, key, or password
    opt passphrase or password needed
        SSH->>Helper: passphrase or password prompt
        Helper->>Core: prompt
        Core->>Core: answer from the keychain if remembered
        Core->>UI: secret dialog otherwise
        Core-->>Helper: answer
        Helper-->>SSH: answer
    end
    Server-->>SSH: sftp subsystem running
    Core->>SSH: SFTP requests on stdin and stdout
    Core-->>UI: session ready
```

### 9.4 Configuration and trust

**Design.**

- `.oncode/sftp.json` in the folder. It is read only in trusted folders. Command `sftp.configure` "SFTP: Configure" writes a template and opens it:

  ```json
  {
    "defaultProfile": "staging",
    "profiles": {
      "staging": {
        "host": "staging.example.com",
        "port": 22,
        "username": "deploy",
        "remotePath": "/var/www/app",
        "uploadOnSave": true
      },
      "production": {
        "host": "prod",
        "remotePath": "/srv/app",
        "uploadOnSave": false
      }
    },
    "ignore": [".git", ".oncode", "node_modules"],
    "useGitignore": true
  }
  ```

- Fields:

  | Field | Meaning |
  |---|---|
  | `host` | A host name, or an alias from `~/.ssh/config` (`"prod"` above) |
  | `port`, `username`, `identityFile` | Optional; when left out, `ssh` takes them from its config |
  | `remotePath` | Absolute path on the server |
  | `localPath` | Subfolder that is mapped; defaults to the folder itself |
  | `uploadOnSave` | Upload a file every time it is saved |
  | `ignore` | Globs never transferred (`globset`) |
  | `useGitignore` | Skip files ignored by Git (`ignore` crate) |

  A `password` field is refused, with a message that points to the keychain option. Unknown or invalid fields are reported as a problem, like a broken `settings.json` (`take_settings_problem`).
- **Trust per destination.** The first transfer to a given `user@host:remotePath` from this folder asks: "Upload files of this folder to deploy@staging.example.com:/var/www/app?" (Allow / Deny). The answer is remembered in `state.json`. Folder trust alone is not enough: a cloned repository could ship an `sftp.json` with `uploadOnSave` pointing at a server its author controls, and every save would upload the code there.
- `sftp.testConnection` "SFTP: Test Connection" connects, resolves `remotePath` (`canonicalize`), and reports success or the exact `ssh` error.

### 9.5 Upload on save

**Design.**

- Triggered by `BufferEvent::Saved`, after the save pipeline (Format on Save and `.editorconfig`), so the uploaded text is the saved text.
- The file is written as `<name>.oncode-tmp` next to the target, then moved over it with `posix_rename` (or remove and rename where the server lacks it). A reader on the server never sees half a file. An existing file keeps its permissions.
- **The remote-changed check.** After every transfer, a cache in the data directory (one file per folder and profile) stores the remote file's modification time and size. Before an upload, the remote file is checked. If it changed since the last transfer (someone else deployed, or it was edited on the server), OnCode asks **Overwrite / Compare / Cancel** instead of silently replacing it. A file with no cache entry is uploaded without asking.

```mermaid
flowchart TD
    A["File saved"] --> B{"Profile has uploadOnSave?"}
    B -- no --> Z["Nothing to do"]
    B -- yes --> C{"Inside localPath and not ignored?"}
    C -- no --> Z
    C -- yes --> D{"Destination allowed for this folder?"}
    D -- "not asked yet" --> E["Ask: upload files of this folder to user@host:path?"]
    E -- Deny --> Z
    E -- Allow --> F["Check the remote file"]
    D -- yes --> F
    F --> G{"Changed since the last transfer?"}
    G -- yes --> H["Ask: Overwrite, Compare, or Cancel"]
    H -- Cancel --> Z
    H -- Compare --> I["Diff with Remote"]
    H -- Overwrite --> J["Write name.oncode-tmp, then rename over the file"]
    G -- no --> J
    J --> K{"Succeeded?"}
    K -- yes --> L["Remember remote time and size, status bar shows done"]
    K -- no --> M["Toast with Retry and an entry in SFTP Output"]
```

### 9.6 Upload, download, and sync

**Design.**

- **Upload / Download** of a file or folder:
  - from the Explorer's context menu, the command palette (active file), and [P3](#6-phase-3-editor-context-menu)'s editor menu (the SFTP submenu);
  - commands `sftp.upload`, `sftp.download`, `sftp.uploadFolder`, `sftp.downloadFolder`.
- Folders are walked with the `ignore` crate (the `ignore` globs, plus `.gitignore` when `useGitignore` is on), as project search does. A progress notification has Cancel; a summary toast follows: "Uploaded 12 files, skipped 3".
- A download over a file that is open with unsaved changes goes through the existing external-change conflict flow. Unsaved work is never overwritten silently.
- **Upload Changed Files** (`sftp.uploadChangedFiles`, `Ctrl+Alt+U`) uploads what Git says changed, which is usually exactly what a deploy needs after a piece of work.
  - The files come from the repository's status snapshot (`oncode_ui::repos`): modified, added, renamed, and untracked files, in both the working tree and the index, inside `localPath` and not ignored.
  - A short confirmation lists them: "Upload 5 changed files to staging?".
  - Files deleted locally are listed separately. They are removed from the server only when "Also delete 1 file deleted locally" is ticked, which is off by default.
  - It goes through the same queue, destination trust, and remote-changed check as every upload.
  - It runs from the Upload button in the Source Control group headers (next to Stage All in `crates/oncode-ui-scm/src/view.rs`), the command palette, and its shortcut. Outside a Git repository it is disabled.
- **Sync** (`sftp.syncLocalToRemote`, `sftp.syncRemoteToLocal`):
  - it first computes a plan, a pure function over the two listings: new files, changed files (by size and modification time), unchanged files, and files only on the target;
  - a preview tab shows the plan; nothing is transferred until **Sync** is pressed;
  - deleting files that exist only on the target is off by default and needs an explicit checkbox.

```
┌ Sync: Local → staging (deploy@staging.example.com:/var/www/app) ────────────┐
│ 14 to upload · 211 unchanged (hidden) · 2 only on the server                │
│                                                                             │
│ [x] Upload  src/index.php          new                                      │
│ [x] Upload  src/lib/db.php         changed   8.4 KB → 8.6 KB                │
│ [x] Upload  public/app.css         changed   12 KB → 13 KB                  │
│     …                                                                       │
│ [ ] Delete  cache/old.tmp          only on the server                       │
│                                                                             │
│ [ ] Also delete files missing from the source       [Cancel]  [Sync 14]     │
└─────────────────────────────────────────────────────────────────────────────┘
```

```mermaid
sequenceDiagram
    actor User
    participant Tab as Sync preview tab
    participant Core as oncode-sftp
    participant Server as SSH server
    User->>Tab: SFTP Sync Local to Remote
    Tab->>Core: plan for this folder, profile, and direction
    Core->>Core: walk the local folder with the ignore rules
    Core->>Server: list remotePath recursively
    Server-->>Core: names, sizes, and times
    Core-->>Tab: new, changed, unchanged, only on the server
    User->>Tab: untick files, then Sync
    Tab->>Core: run the plan
    loop at most 4 files at a time
        Core->>Server: write a temporary file, then rename
        Core-->>Tab: progress
    end
    Core-->>Tab: summary of done, skipped, and failed
```

### 9.7 Diff with Remote and Remote Explorer

**Design.**

- **Diff with Remote** (`sftp.diffWithRemote`) downloads the server's copy to a temporary file and opens a diff: server on the left, local on the right.
  - The diff view today only loads git sources (`DiffSource` in `crates/oncode-git/src/model.rs`).
  - `oncode-ui-diff` gets a second kind of input, a pair of texts with labels, shown by the same `DiffView` without stage actions.
  - Compare in the remote-changed dialog opens the same diff.
- **Remote Explorer.**
  - A `SidebarView` with id `sftp`, order 70, registered only when the folder has an `sftp.json`.
  - A profile switcher sits at the top.
  - Directories are listed lazily (`read_dir`) in a `uniform_list` tree.
  - Actions: **Download** (also a button on the row under the pointer); **Open** (downloads to the mapped local path and opens it; for a file outside the mapping, a read-only temporary view); **Diff with Local**; **Reveal in Explorer**; **Delete** (with a confirmation); **Refresh**.
  - **Reveal in Remote Explorer** (`sftp.revealInRemoteExplorer`), from the Explorer and the editor tab menu, goes the other way: it opens the view at the server path of a local file.
- **Open SSH in Terminal** (`sftp.openSshInTerminal`), on the Remote Explorer's root and in the command palette.
  - It opens a new integrated terminal running the user's own `ssh` with the profile's host, port, user, and key: `ssh -t [options] <host> "cd '<remotePath>' && exec \$SHELL -l"`. The path is quoted for the remote shell.
  - The terminal handles the password and host key prompts itself, so no askpass is involved.
  - `TerminalPanel` gains a way to start a session with its own program, arguments, and title. `SpawnOptions` in `crates/oncode-terminal/src/manager.rs` already has `shell`, `args`, and `cwd`.
  - OnCode runs nothing on the server by itself: this is the same as typing `ssh` in a terminal.

```
SFTP                     [staging ▾]   ⟳
▾ /var/www/app             ┌ Open SSH in Terminal ┐  ← right-click on the root
  ▸ public                 └──────────────────────┘
  ▾ src
      index.php          2.1 KB   Dec 2 14:05   ⤓   ← Download button on the row under the pointer
    ▸ lib
    .htaccess            312 B    Nov 30 09:12
```

### 9.8 Output, status bar, and errors

- **SFTP Output** panel (`Workbench::register_panel`, like Git Output in `crates/oncode-ui-scm/src/output.rs`): one entry per operation, with time, profile, action, path, result, and what `ssh` printed on stderr.
- **Status bar item** (`StatusItem`) "SFTP: staging". It shows `↑ index.php` while uploading, then a check mark or an error mark. Clicking it opens a quick pick to switch profile.
- Errors name the cause, and every failed transfer can be retried from its toast:
  - permission denied on the server;
  - `remotePath` missing;
  - host key changed (from `ssh`: never accepted silently);
  - `ssh` not found.

### 9.9 Limits

- SFTP only: no FTP or FTPS.
- OnCode runs no commands on the server (Open SSH in Terminal only starts the user's `ssh` in a terminal), and there are no editable buffers for files that live only on the server (that would be remote development).
- No automatic two-way sync, and no upload when files change outside the editor. `uploadOnChange` is [later](#10-later).
- Symbolic links are skipped, with a note in the output.

### 9.10 Tests and screenshots

**Tests.**
- Unit tests:
  - parsing `sftp.json`, including its error messages and a refused `password`;
  - the ignore rules;
  - the sync plan, with fake listings in both directions and with and without deletes;
  - the remote-changed check.
- Backend tests against the private `sshd` of `crates/oncode-ui-scm/tests/ssh.rs`, with `Subsystem sftp internal-sftp` added to its config. They are skipped on Windows and where `sshd` is missing, like the existing SSH tests. They cover:
  - connect through the askpass dialogs (host key, then key passphrase);
  - an atomic upload, download, and listing;
  - a reconnect after the `ssh` child is killed.
- View tests:
  - saving a file uploads it;
  - the destination prompt appears once;
  - the Explorer, editor, and Source Control show the SFTP items only once `sftp.json` exists;
  - Upload Changed Files uploads the modified and untracked files, and deletes a locally deleted file only when ticked;
  - the Remote Explorer lists the server folder;
  - Open SSH in Terminal starts a session with the expected program and arguments;
  - the sync preview transfers exactly the ticked files.

**Screenshots.** When P6 is implemented, the flow is also checked in the running app. It runs under Xvfb with `ONCODE_DEV_SCRIPT` (`app/src/dev.rs`) against a local `sshd`, with one screenshot per step:
1. Configure;
2. Test Connection;
3. save, then the upload in the status bar;
4. the destination prompt;
5. Upload Changed Files from Source Control;
6. the Sync preview;
7. Diff with Remote;
8. the Remote Explorer and its menus;
9. Open SSH in Terminal.

### 9.11 Size and split

**L** in total, in two parts that can ship separately:

| Part | Contents | Size |
|---|---|---|
| **6a** | Backend crate and sessions, configuration and destination trust, upload on save with the remote-changed check, Upload/Download, Upload Changed Files, the menu items of [9.2](#92-where-sftp-appears), SFTP Output, status bar item | M–L |
| **6b** | Sync with preview, Diff with Remote (new text input in the diff view), Remote Explorer with Reveal in Remote Explorer, Open SSH in Terminal | M–L |

---

## 10. Later

Candidates after v0.4, without a design yet.

| Item | Note |
|---|---|
| Snippets in completion | The client tells servers `snippetSupport: false` (`crates/oncode-lsp/src/capabilities.rs`), so completing a function inserts no argument placeholders. Tab stops would have to be handled by OnCode |
| Document highlight | Mark every use of the symbol under the cursor (`textDocument/documentHighlight`) |
| Inlay hints | Types and parameter names drawn inside the line; needs text drawn between characters, which the editor component has no hook for |
| Task runner | Pick a script (npm, cargo, make) and run it in a terminal |
| CI status in the status bar | The checks of the current branch's last commit; the PR tab already fetches checks |
| Issues | List GitHub/GitLab issues; complete `#123` in commit messages |
| Signature status in the Graph | Show whether a commit's signature is verified |
| Stage, unstage, or revert selected lines from the editor | The diff tab can already do this; registered as commands, they appear in [P3](#6-phase-3-editor-context-menu)'s Git submenu without further work |
| Multi-line review comments | GitHub `start_line` / GitLab `line_range` |
| Gitea and Bitbucket links | More URL patterns in [P2](#5-phase-2-open-on-remote-and-copy-permalink)'s builder |
| SFTP `uploadOnChange` | Upload files changed outside the editor (build output), through the file watcher |
| More SFTP commands from VS Code's extension | Sync Both Directions, Upload To All Profiles, Force Upload / Force Download (skip the remote-changed check), Create File / Create Folder on the server. Each is small, but the first three make overwriting the wrong copy easier, so they wait until the basic flows have been used |
| Comment toggling inside embedded languages; a tree-sitter outline | Upgrades noted in the [v0.3 roadmap](archive/ROADMAP-v0.3.md#9-not-planned-or-needs-the-project-owner); the tree-sitter outline would also give [P5](#8-phase-5-breadcrumbs-and-outline) exact ranges without a language server |

---

## 11. Not Planned, or Needs the Project Owner

| Item | Why |
|---|---|
| **Installing updates automatically** | [P1](#4-phase-1-new-version-notification) only notifies. Installing needs a signing key owned by the project, a manifest published after each release, and per-format handling. Size L once the key exists |
| **Code signing and notarization** | Need certificates owned by the project (Apple Developer ID, a Windows code-signing certificate) |
| **Editable diff view** | Stays out, as decided in [DESIGN.md §2.3](DESIGN.md#23-intentional-differences-from-v02) |
| **Extension marketplace, debugger, remote development, notebooks, settings sync, AI assistant in the editor** | Non-goals, unchanged ([DESIGN.md §1.3](DESIGN.md#13-non-goals)). SFTP sync ([P6](#9-phase-6-sftp-sync-and-deploy)) is file transfer of a local folder, not remote development |

---

## 12. Open Questions

Decisions for the project owner. Each has a recommendation, and the designs above assume it.

| Question | Recommendation |
|---|---|
| Should the update check be on by default? | Yes, at most once a day. It sends one request to api.github.com with no identifier, and `workbench.checkForUpdates` turns it off |
| What should the `.deb` `Maintainer:` field say? | The owner decides (a name and address, or a project contact). Until then it stays empty |
| Rename the Debian package from `on-code` to `oncode`? | No. Existing installs would not be replaced, and cargo-packager cannot declare `Replaces`/`Conflicts` |
| Where does the Outline icon go? | Last (after Pull Requests), so existing icons do not move |
| SFTP over the system `ssh` or a built-in SSH client? | The system `ssh`, as Git already does: same config, agent, known hosts, and dialogs, and no crypto code to maintain |
| Delete files during an SFTP sync? | Off by default; an explicit checkbox in the preview |
| Remember SFTP passwords? | Only when asked, per host, in the system keychain |
| Release everything as v0.4, or P0–P3 as v0.4 and P4–P6 later? | Everything as v0.4, in the order of [section 1](#1-summary). If P6 takes much longer, release without it and keep P6 for v0.5 |

---

## 13. Changes to the Design Document

As each feature lands:
- its rows in [DESIGN.md §2.4](DESIGN.md#24-still-out-of-scope) and [§15.4](DESIGN.md#154-different-from-v02-or-not-yet-done) are updated (the commit list and comments in the diff are recorded there today);
- the README's feature list is extended;
- where the code differs from the design above, the difference is listed in a new "Implementation Notes" section here, as in the [v0.3 roadmap](archive/ROADMAP-v0.3.md#12-implementation-notes).

The design document keeps describing what the code does; this document keeps describing what is planned.

---

## 14. Implementation Notes

All phases are implemented, with unit tests, headless view tests, and, for SFTP, tests against a private `sshd`. The open questions were decided as recommended (the `.deb` `Maintainer:` field is still the owner's to fill in). Where the code differs from the designs above:

| Item | Design | Implementation | Reason |
|---|---|---|---|
| Phase 0 | `repository` in `[workspace.package]` | Also `repository.workspace = true` in every crate | `env!("CARGO_PKG_REPOSITORY")` is empty in a crate that does not inherit it |
| New-version notice ([P1](#4-phase-1-new-version-notification)) | A notification with buttons | As designed, through a new general helper `overlay::notify` (title, message, buttons); the setting is in Settings → Files, next to the startup settings. The automatic check records its time before asking | A failing check (offline, rate limit) is not repeated at every launch |
| Which remote ([P2](#5-phase-2-open-on-remote-and-copy-permalink)) | `RepoSnapshot.upstream` | `Repo::upstream_name` (`git rev-parse @{upstream}`) | The link is built in the core, where no snapshot is at hand |
| Explorer items ([P2](#5-phase-2-open-on-remote-and-copy-permalink), [P6](#9-phase-6-sftp-sync-and-deploy)) | Items in the Explorer menu | A general list of other features' commands in `build_menu` (`FILE_COMMANDS`, `FOLDER_COMMANDS`), shown when registered in the window; file tabs got the same (`FILE_TAB_COMMANDS`: Reveal in Explorer View, SFTP: Reveal in Remote Explorer) | No dependency from the Explorer on Git or SFTP |
| Selected lines ([P2](#5-phase-2-open-on-remote-and-copy-permalink)) | As in Line History | One helper, `remote_links::selected_lines`, now used by both | A selection that ran past the end of the file counted one line too many |
| PR tab and diffs ([P4](#7-phase-4-pull-request-tab)) | — | A PR tab opened as a preview is pinned before it opens a diff | The diff (also a preview) replaced the PR tab, an older bug that the commit list made visible |
| Comments in the diff ([P4](#72-review-comments-inside-the-diff)) | A provider registry | `oncode_ui_diff::extras` (blocks under lines, gutter markers, the "+" handler), general for any feature | — |
| PR view tests ([P4](#7-phase-4-pull-request-tab)) | `url.<path>.insteadOf` | The mock server also serves a bare repository over git's "dumb" HTTP protocol | `git remote -v` shows the rewritten URL, so the forge was no longer recognized |
| Breadcrumbs ([P5](#82-breadcrumbs)) | gpui-kit `Breadcrumb` | A row drawn by OnCode, with ids per part | The component's items have no ids that tests (or a stable layout) can use |
| Outline ([P5](#83-outline-view)) | A `SidebarView` (order 60) with its own activity-bar icon; the kind as text | A collapsible section under the Explorer, as in VS Code (`SidebarSection`, `Workbench::register_sidebar_section`): collapsed at first, expanded by its header or **Focus on Outline View** (`outline.focus`), with a draggable border; the state is kept in `state.json`. Each symbol has an icon and color for its kind, after VS Code's (`outline::symbol_icon`) | Asked for after v0.4.0 was built: people coming from VS Code look for the Outline under the Explorer |
| Minimap | Not in this roadmap | Added on request: `editor::minimap` lays the lines out on a background thread with a highlighter of its own (the editor's is private to gpui-component), a little after each edit; a block per word in its syntax color, lines that differ from Git along its left edge (green added, blue modified, red deleted, from the change markers through `Buffers::set_line_marks`), the cursor line, and a slider over the visible lines. Click centers that line, dragging the slider and the wheel scroll the editor. Setting `editor.minimap` (default on), command **Toggle Minimap** (`editor.toggleMinimap`, View menu). Files over 5 MB are drawn in one color | gpui-component 0.10 has no minimap |
| Remote Explorer refresh ([P6](#97-diff-with-remote-and-remote-explorer)) | Refresh in the view title | Also lists the shown folders again after an upload or delete, once per operation (`FolderEvent::RemoteChanged`) | The list stayed as it was before a sync; found when the Outline left the activity bar |
| Quick Open and ignored files | Not in this roadmap | Added on request: files Git ignores are listed when their folder is not ignored (`.env`, `debug.log`), after the files Git tracks with an equal score; ignored folders (`node_modules/`, `target/`) stay out whole, as in Zed. The watcher reports such files apart (`WatchEvent::IgnoredFiles`), so only the index follows them; one that is gone is left out of the results | VS Code leaves every ignored file out of Quick Open (`search.useIgnoreFiles`), so `.env` could not be found |
| Explorer: the project folder's menu | — | The empty space below the rows and the bar with the folder's name have the folder's menu, now with Reveal in File Explorer (Finder; Open Containing Folder on Linux), Copy Path, and the SFTP folder items | Reveal needed a file or folder row to right-click |
| SFTP with several profiles ([P6](#97-diff-with-remote-and-remote-explorer)) | A profile switcher at the top of the Remote Explorer, showing one profile | Added on request: with more than one profile, the Remote Explorer lists each profile as a root (name, destination, an "active" badge), opened and listed on its own; Open, Download, Diff with Local and Delete in a profile's tree use that profile, whichever is active. The active profile (upload on save, the commands, the status bar) is switched from the status bar (`SFTP: staging ⇕`), the header, **SFTP: Set Profile…** (the active one is marked), or a profile's menu (**Set as Active Profile**, which also has Open SSH in Terminal and Refresh), and is remembered per folder in `state.json` (`sftp_profiles`) | Several servers (staging, production, an API) are compared and browsed without switching back and forth |
| Quick Open modes | — | Added on request, as in VS Code: Go to File and the command palette are one box (`quick_access`) whose first character picks the mode: nothing for files (`name:12` opens it at line 12), `>` commands, `@` symbols in the file, `:` a line (and `:column`), `#` symbols in the project, `?` the list (picking an entry types its prefix). `Mod+Shift+P`/`F1`, `Mod+G`, `Mod+Shift+O` and `Mod+T` open it with their prefix typed, so deleting the prefix goes to the files. The editor registers `@`, `:` and `#` (`quick_access::register`); a mode is built when first entered, and the modes left are told nothing was picked, so a previewed line or symbol is undone. Go to Line is no longer a dialog | Typing `>` in Go to File found nothing |
| Explorer: Copy, Cut and Paste | Not in this roadmap | Added on request, as in VS Code: **Cut**, **Copy**, **Paste** in the menu of a file or folder (Paste also in the project folder's menu) and `Mod+X`/`Mod+C`/`Mod+V` while the tree has focus (`explorer.cut`, `explorer.copy`, `explorer.paste`). Copied entries are pasted with a free name when it is taken (`notes copy.txt`, `copy_into_keeping_both`); cut ones are moved once, with their tabs, and drawn faded until then. The copy is app-wide (`paste::ExplorerClipboard`) and puts the paths on the system clipboard as text, which is how the Explorer recognizes it. Paste also takes files copied in the system's file manager (a file list on Windows and macOS; their paths or `file://` URIs as text on Linux, which GPUI only reads as text) and an image, written as `image.png`, `image-1.png`, … (`write_new_file`; a bitmap, as Windows hands screenshots over, is stored as PNG) | Pasting a screenshot into a folder, as VS Code does |
| Terminal names | — | **Rename Terminal…** (`terminal.rename`, Terminal menu, the list's menu, or a double click on a terminal in the list, or on its name in the panel bar when there is one terminal); the name stays when the shell sets a title, an empty name goes back to it. Windows program paths in titles (`C:\WINDOWS\System32\…\powershell.exe`, set by the console host) are shown as the program's name (`powershell`), as in VS Code | The tab showed `C:\…\powershell.exe`, which read like a folder on drive C: whatever folder the terminal was in |
| Large files on Windows | — | Fixed on request: `vendor/gpui-base` (gpui-base 0.10.0 with a patch, `[patch.crates-io]`, see its `ONCODE.md`). A multi-line editor over 32 KiB gives accessibility clients about 4 KiB around the caret, in whole lines, without its full value; upstream did the same in 0.12 with a 1 MiB limit (gpui-kit #4086) | With any UI Automation client connected, which on Windows is nearly always, the editor copied and split its whole text on every frame (each caret blink and key): files of a few thousand lines stopped responding. With AT-SPI on Linux, 30 keys in a 20,000-line file took 5.7 s instead of 0.45 s; with the patch, 0.44 s, and a screen reader client still reads the lines around the caret |
| Symbols ([P5](#81-symbol-ranges-and-a-shared-cache)) | — | `SymbolItem.extent` (`SymbolExtent`); the cache `editor::document_symbols` is also refreshed when a language server becomes ready | Until then the breadcrumbs and Outline use the text patterns |
| Remembered SFTP passwords ([P6](#93-connection)) | A checkbox in the password dialog | After a connection worked with a typed password, a notification offers **Remember**; "SFTP: Forget Saved Password" removes it. Stored in the same keychain store as forge tokens, under `sftp:user@host[:port]` | The password dialog is shared with Git's prompts |
| Diff with Remote ([P6](#97-diff-with-remote-and-remote-explorer)) | A text-pair input in the diff view | `DiffSource::Files { left, right, … }`: two files on disk, read without a repository | The diff view keeps one loading path; it also works in folders that are not Git repositories |
| Open SSH in Terminal ([P6](#97-diff-with-remote-and-remote-explorer)) | `TerminalPanel` starts a program | As designed, reached through the hidden command `terminal.runProgram`; in the Remote Explorer it is a button in its title and the menu of the empty space below the list | The SFTP crate does not depend on the terminal crate |
| Remote folder check ([P6](#93-connection)) | `canonicalize` | `canonicalize`, then a check that the folder exists | OpenSSH's server resolves paths that do not exist |
| Test server ([P6](#910-tests-and-screenshots)) | The sshd of the Source Control tests | `oncode_sftp::testing::TestSshd` (feature `test-support`): sshd with `internal-sftp`, reached through an `ssh` wrapper with its own config | Shared by the backend, core, and view tests |

