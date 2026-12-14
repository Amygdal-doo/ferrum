# FerrumGIT

A local-first, GitKraken/Tower-style Git client written in Rust: a native GPUI desktop app
(the UI framework of Zed, a pinned git dependency), the shared `ferrum-ui` crate
(`../shared/ui`), the system `git` binary, SQLite. No backend, no account, no Electron, no webview.
Part of the Ferrum monorepo next to [FerrumData](../data) and [FerrumAPI](../api): same toolchain
and the same Ferrum theme, fonts and icons.

> **Status: M0, first vertical slice.** "Tested" means automated tests against the real
> `git` binary (temp repos plus a local bare remote, so no network). The UI has been
> smoke-launched on a demo repository, but it has not been clicked through by a person since the
> move from Dioxus to GPUI.

## Per-project SSH and identity (profiles)
A **profile** = commit identity (name + email) + SSH authentication (system ssh-agent/config,
or a specific private key). Each repository is assigned one profile (toolbar → **Profile**).

- Commits, merges, pulls and tags get `GIT_AUTHOR_*`/`GIT_COMMITTER_*` from the profile.
  These env vars take precedence over every git config level.
- Fetch, pull, push, clone and remote deletes run with
  `GIT_SSH_COMMAND="ssh -i '<key>' -o IdentitiesOnly=yes"`, so only that key is offered.
- Key passphrases are kept in the **OS keychain** (service `dev.ferrumgit.ssh-passphrase`).
  The FerrumGIT binary is its own `SSH_ASKPASS`: the passphrase goes to a 0600 temp file for the
  duration of one command and is answered only for passphrase prompts. ssh never prompts on a TTY.
- Profile editor: pick a key from `~/.ssh` or browse for one, generate a new ed25519 key, show and
  copy the public key, and **Test connection** (`ssh -T`; trusts a first-seen host key with `accept-new`).
- HTTPS remotes keep using git's credential helper (e.g. osxkeychain).

## What works today
| Area | State |
|------|-------|
| Workspace, pinned toolchain (1.99.1), workspace lints, `cargo git-ui` / `cargo lint` | ✅ |
| Open / clone (with profile, cancellable) / init; repository tabs restored after restart; recent list | ✅ tested (service level) |
| Commit graph: lane layout (straight lanes, merges, branch-offs, colours), ref badges, WIP row, virtualized, 2000 commits + "load more" | ✅ layout unit-tested; rendered on demo repo |
| Working copy: unstaged / staged / conflicted lists, stage / unstage / discard file or all | ✅ tested |
| Diff viewer; **stage / unstage / discard per hunk and per selected lines** | ✅ tested end-to-end with `git apply` |
| **Side-by-side diffs**: Unified / Split switch in the diff and commit-details headers, remembered in settings; line staging works in both | ⚠️ line pairing + setting persistence unit-tested; UI built but not clicked through |
| **File history** (commits touching a file, follows renames, from the diff header or a file in commit details) and **blame** (short id, author, relative date per run of lines; uncommitted lines marked; clicking selects the commit in the graph; "Blame" at any history entry) | ⚠️ git layer + parsers tested against real repos; UI built but not clicked through |
| **Commit search**: toolbar search matches summary, author name/email and SHA prefix instantly, plus full message bodies via `git log --grep`; matches highlighted in the graph, ↑/↓ (Enter = next) select and scroll, optional "only matches" filter | ⚠️ matching + navigation unit-tested, `--grep` tested; UI built but not clicked through |
| **Undo** (toolbar) of the last local commit / amend (soft reset, changes stay staged, not offered once pushed) or checkout (switch back), read from the HEAD reflog and re-checked before running; discards, resets, merges, rebases, pulls are never undoable | ✅ tested (service level); UI not clicked through |
| Commit with summary + description, amend (pre-fills last message), ⌘↩ | ✅ tested |
| **AI drafts**: *Draft with AI* in the commit box writes the message from the staged diff; in *New pull request* it writes the title and description from the branch's commits and diffstat (against `<remote>/<base>`, else the local base). Models, providers and keys are the shared agent core's (`~/.ferrum/agent` + keychain, as in every Ferrum app's chat; FerrumAI is not offered); the chip next to the button picks a model for the session, otherwise the agent's default. Drafts only fill the inputs: nothing is committed or created until you confirm | ✅ prompts, answer parsing, model choice and "never commits" tested with a scripted model (service level and headless UI); real providers not called in tests |
| Branches: create (from anything), checkout, checkout remote (tracking), rename, delete, delete on remote, merge, rebase | ✅ tested |
| Commits: checkout detached, cherry-pick, revert (merge commits use `-m 1`), reset soft/mixed/hard, create branch/tag here, copy SHA | ✅ tested |
| Merge/rebase/cherry-pick/revert in progress: banner, take ours/theirs, mark resolved, continue, abort | ✅ tested |
| **Conflicts in three columns**: clicking a conflicted file shows ours / theirs / result per conflict (names follow the operation: merge, rebase, cherry-pick, revert); take ours, theirs, both (either order) or the base per conflict, *Edit result* writes the choices so far (open conflicts keep git's markers) and opens the file in the editor, *Mark resolved* writes and stages it. Sides come from the index stages via `git merge-file --diff3`, so a half-edited file does not confuse the view; deleted-on-one-side and binary files keep the whole-file Ours / Theirs | ✅ parser + git layer tested during merge, rebase and cherry-pick; resolve flow tested headless; not clicked through |
| **Interactive rebase**: commit menu → *Interactive rebase onto this commit…*; reorder by drag or ⌥↑/⌥↓, pick / reword / edit / squash / fixup / drop per commit (buttons or P R E S F D), preview of the resulting history, then git's own `rebase -i` runs with the generated todo list (rewording is a `pick` plus an `exec git commit --amend`, so no editor opens); stops on conflicts and `edit` lines with step progress in the banner, **Skip** next to continue / abort | ✅ git layer tested end to end (reorder, squash, fixup, drop, reword, edit stop, conflict skip / abort, stale plans, merges refused); dialog keyboard flow tested headless; drag not clicked through |
| **Bisect**: commit menu → *Bisect: this commit is good, HEAD is bad* (or *start with this commit bad*), then *mark this commit good / bad / skip*; while bisecting a banner on every page says what to do next, which commit is checked out and roughly how many steps are left, with Good / Bad / Skip for it and Reset (back to the branch it started from); once git names the first bad commit the banner shows it with *Show* | ✅ git layer tested end to end (finds the culprit with a skip, start with both ends, misuse refused); menu → session → reset tested headless; not clicked through |
| Tags: lightweight/annotated, push, delete local/remote | ✅ tested |
| Stash: save (message, include untracked), apply, pop, drop, view stash diff | ✅ tested |
| Remotes: fetch (all / one, prune), pull (ff-only / merge / rebase), push (auto-sets upstream; force-with-lease), add/remove remote | ✅ tested against local bare remote |
| Profiles with per-repo assignment, keychain passphrases, askpass, key generation, test connection | ✅ env/identity tested; real SSH servers not tested automatically |
| **Pull / merge requests (GitHub, GitLab, GitHub Enterprise, self-managed GitLab)**: forge detected from the remote (SSH, `ssh://` with ports, HTTPS, nested GitLab groups, `insteadOf` aliases); per-repo override of forge type, API base URL and remote (sidebar → *Pull Requests* → ⚙, or Repository settings → *Token & forge…*) | ✅ URL parsing / detection unit-tested; settings persisted and tested |
| Tokens: a personal access token per forge host in the **OS keychain** (service `dev.ferrumgit.forge-token`, account = host), or for GitHub the `gh` CLI login (`gh auth token --hostname <host>`, read on demand and kept only in memory). Onboarding lists the scopes (GitHub `repo`, GitLab `api`) and opens the token page | ✅ keychain/session store + gh source tested with fakes (no real token or CLI in tests); dialog built, not clicked through |
| PR list: PRs/MRs with title, number, author, branch → base, draft, open / closed / merged state, labels, review decision and CI status, updated time; state filter **Open / Closed / Merged / All** combined with All / Mine / Review requested; **Load more** pages through everything (50 per page, GitHub `Link` header, GitLab `x-next-page`); a **search box** filters the loaded entries by title, author, branch, `#number` or label; open in browser | ✅ REST mapping, paging and status aggregation tested against recorded GitHub v3 / GitLab v4 JSON fixtures; filters, search and Load more tested headless against a fake GitHub; not clicked through. Search covers the pages loaded so far (it is not a server-side search) |
| PR detail: description (basic Markdown), conversation (comments, reviews, line comments, GitLab system notes), commits, CI checks (GitHub check runs + commit statuses, GitLab pipeline jobs), **changed files in the existing diff view** — the PR head (`refs/pull/<n>/head` / `refs/merge-requests/<n>/head`) and base are fetched into `refs/ferrumgit/pr/<n>/…` (hidden from the graph) with the repo's profile, and diffed against the merge base | ✅ fetch + merge-base diff tested end to end against a local bare remote; Markdown parser unit-tested; UI built, not clicked through |
| PR actions: check out (same-project branch → tracking branch of the same name; fork → `pr-<n>-<branch>`; existing branch fast-forwarded), create from the current branch (title, description, base, draft; pushes first when needed), comment, review (approve / request changes / comment), **merge** with a confirmation and only the methods the project allows (head SHA must be unchanged) | ✅ checkout/create tested end to end (local bare remote + fake API); review/merge payloads fixture-tested; UI not clicked through |
| **Inline review comments** (GitHub and GitLab): in a pull request's *Files*, existing threads sit under their lines (GitHub review comments grouped by the comment they reply to, GitLab diff discussions with their resolved state; outdated GitHub threads stay in the conversation only); a click on a line opens a composer for a new thread (GitHub `side`/`line` on the head commit, GitLab `position` from the MR's `diff_refs`, unchanged lines carry both line numbers), *Reply* answers in a thread; *Comment now* posts at once | ✅ thread grouping and request payloads fixture-tested for both forges; UI built, not clicked through |
| **Pending (batched) reviews**: *Add to review* keeps a line comment locally instead of posting it; shift-click a second line for a **range** (either side of the diff, within a hunk). Pending comments sit under their lines marked *Pending* with Edit / Delete, are saved per repository and PR in the local database (they survive a restart), and *Review… (N pending)* shows them with the summary: Comment / Approve / Request changes submits everything at once — GitHub one `POST …/pulls/{n}/reviews` with `comments[]` (`path`, `line`, `side`, `start_line`, `start_side`); GitLab `draft_notes` then `bulk_publish`, then approve / unapprove. *Discard review…* asks first | ✅ payloads fixture-tested for both forges; persistence tested (restart = new services on the same data); submit + discard tested headless; not clicked through. GitLab ranges send a `line_range` with computed line codes (`sha1(path)_old_new`, the line's own number for the missing side), not checked against a live GitLab |
| **AI review**: *Review with AI* on a PR sends its diff (with old / new line numbers, in parts of at most 60 KB, by file then by hunk; answer budget 8,192 tokens, 5 min per part) with a careful-reviewer prompt — correctness bugs first, then security, performance, maintainability, high-confidence findings only, each on a new-side line — asking for JSON `{summary, findings:[{path, line, end_line?, severity, title, body, suggestion?}]}`. Findings are checked against the hunks (moved onto the nearest line when at most 3 lines outside, dropped otherwise), become **hints** in the pending review marked *AI* with their severity and a ```` ```suggestion ```` block when given, and the summary fills the review body. Hints are left out on submit until you accept or edit them; nothing is posted without Submit. Progress per part and Cancel while it runs. The chip next to the button picks the reviewer: a provider model from the shared agent settings, or an **ACP agent** (Claude Code, Codex, Gemini CLI) started in a temporary worktree of the PR head in Ask mode (it may read files there; writes and commands are refused), removed afterwards | ✅ chunking, line validation, JSON parsing (fences, prose around it, bare arrays, truncated / prose answers) unit-tested; provider path tested with a scripted model (service level and headless UI); ACP path tested end to end against a scripted fake ACP agent (worktree, read-only mode, cleanup); real providers and agents not called in tests; not clicked through |
| API errors and rate limits: 401 explains the needed scopes, 403/404/409/422 show the forge's message; rate-limit headers are tracked per API, an exhausted limit is reported with the reset time and not retried, and lists skip per-PR status lookups when fewer than 100 requests remain | ✅ unit + fixture tested |
| Auto-refresh when the repo changes outside the app (3 s fingerprint poll) | ⚠️ implemented, not hand-tested |
| "One Dark" theme, resizable + persisted panels | ✅ (light theme not available yet) |

## Not built yet
Redo, and undo beyond the last commit / amend / checkout (merges, rebases, cherry-picks, resets);
interactive rebase of merge commits (`--rebase-merges`) or of the root commit, submodules, LFS, worktrees, GPG/SSH commit signing UI (signing configured in
git config still works), issue integrations; for pull requests: resolving threads, editing / closing PRs, creating PRs whose head is in a fork, server-side PR search,
pagination beyond the first 100 commits / comments / checks of one PR, GitHub team review requests in the
"Review requested" filter, and the GitLab "requested changes" reviewer state (GitLab REST v4 has no
call for it on every edition: *Request changes* withdraws your approval and posts the comment);
search beyond the loaded history
(matches are limited to the commits in the graph; "Load more" extends it), blame of a line's
previous revision ("blame parent"), horizontal scrolling of long lines in blame and split diffs
(they are clipped), conflict view for files deleted on one side or binary (use ours/theirs), line-level picks inside one conflict,
progress percentages for network ops, and packaging and signing.

## Prerequisites
- Rust via rustup; `rust-toolchain.toml` installs **1.99.1**.
- `git` ≥ 2.32 and OpenSSH on `PATH` (`ssh`, `ssh-keygen`).
- Optional: the GitHub CLI (`gh`) to reuse its login for pull requests.
- macOS: Xcode (GPUI compiles Metal shaders). Linux: the GPUI/Zed build dependencies
  (listed in `../packaging/linux/Dockerfile`).

## Commands
Run from the monorepo root (`..`):
```bash
cargo git-ui                      # run the app (cargo run -p ferrumgit-desktop)
cargo test -p 'ferrumgit-*'       # unit + integration tests (real git, temp dirs, no network)
cargo clippy -p ferrumgit-ui -p ferrumgit-desktop --all-targets -- -D warnings
cargo fmt -p ferrumgit-ui -p ferrumgit-desktop

FERRUMGIT_DATA_DIR=/tmp/fg cargo git-ui        # isolated local state
cargo test -p ferrumgit-credentials -- --ignored   # real OS keychain round trip
cargo test -p ferrumgit-forge     # GitHub / GitLab mapping from recorded fixtures (no network)
```

### Styling
No CSS: views are GPUI elements styled with the Ferrum theme (`ferrum_ui::theme::ActiveTheme`)
and built from `ferrum-ui` components (buttons, labels, menus, text inputs, modal, splitter,
notices). App-only
widgets live in `crates/ui/src/components/widgets.rs`.

## Layout
```
apps/desktop/        thin binary: window, menus, data dir / askpass, and one `ferrumgit_ui::GitView`
crates/ui/           the whole interface as an embeddable view (`GitView`): root view in app.rs, embed.rs (options,
                     events, init, shared services); components/{shell (toolbar, compact toolbar, layout),sidebar,graph,
                     detail,diff,split,file_panel,dialogs,home,widgets}, state/ (plain data owned by the view),
                     commands/ (methods on the view)
crates/domain/       pure types: Commit, GitRef, WorkingStatus, FileDiff/Hunk (+ side-by-side pairing), Stash,
                     FileCommit/Blame, Undo (planned from the reflog), commit search, Profile/SshAuth, RepoEntry, RepoOp
crates/git/          git CLI runner (non-interactive env, cancellation), porcelain/log/refs/diff/blame/reflog parsers,
                     RepoOp executor, file history / blame / message grep / undo plan, hunk/line patch builder,
                     per-profile SSH env + askpass, ssh -T test
crates/graph/        commit-graph lane layout
crates/persistence/  SQLite: repos, profiles, settings, workspace, pending reviews
crates/forge/        GitHub REST v3 / GitLab v4 pull & merge requests behind a `Transport` trait (reqwest; JSON fixtures in tests),
                     remote URL → forge/owner/repo, rate limits, error mapping, status aggregation, basic Markdown, checkout plan
crates/credentials/  OS keychain (keyring) + session fallback for passphrases and forge tokens
crates/application/  AppServices runtime; applies each repo's profile to every operation
docs/                ARCHITECTURE
```

## Embedding FerrumGIT in another Ferrum app
`ferrumgit-ui` is the complete client (graph, hunk/line staging, blame, branches, merge/rebase,
stash, conflicts, pull requests, profiles…) as one GPUI view. The FerrumGIT app uses it with
`GitViewOptions::desktop()`; FerrumIDE and FerrumEngineer show it as a split pane:

```rust
use ferrumgit_ui::{GitView, GitViewEvent, GitViewOptions};

fn main() {
    // The host binary is ssh's SSH_ASKPASS for passphrase prompts.
    if let Some(code) = ferrumgit_ui::askpass_main() {
        std::process::exit(code);
    }
    // … inside the GPUI app, once:
    // ferrumgit_ui::init(cx);
}

// Opening the pane (window: &mut Window, cx: &mut Context<Host>):
let git = GitView::new(Some(project_root), GitViewOptions::embedded(), window, cx);
cx.subscribe(&git, |host, _, event, cx| match event {
    GitViewEvent::OpenFile { path, line } => host.open_file(path, *line, cx),
    GitViewEvent::RepoChanged { .. } | GitViewEvent::CommitCreated { .. } => {}
})
.detach();
// When the host's project changes:
git.update(cx, |git, cx| git.set_repo(&new_root, cx));
```

- `GitViewOptions { compact, show_repo_tabs, show_project_bar, open_files_in_host }`;
  `embedded()` = compact, one repository, no project bar, "Open" buttons that emit `OpenFile`.
  Compact mode works from 320 px (`MIN_WIDTH`): changes/history list over the diff, side by side
  from 720 px (`WIDE_LAYOUT_MIN_WIDTH`); branches, tags and remotes open in a drawer from the
  branch button.
- Key bindings are registered by `init` and scoped to the `FerrumGit` key context, so they only
  apply while the view has focus (quick open is left to the host without repository tabs).
- Background services (Tokio runtime, SQLite store, forge state) are one `GitServices` global per
  process, started by the first view (`init_with_services` passes pre-started ones). Every view
  shares them; each view polls only its own repository. Embedded views never overwrite the
  FerrumGIT app's saved tabs.
- The view does not grab focus; the host focuses it via `Focusable`.

## Local data
`~/Library/Application Support/dev.FerrumGIT.FerrumGIT/ferrumgit.db` (OS-appropriate elsewhere).
It holds repository paths, profiles (key *paths*, never keys or passphrases), per-repo forge
overrides, the token *source* per forge host (keychain or `gh`), and UI state. Tokens live only in
the OS keychain (or in `gh`) and are never logged; HTTP request debug output redacts them.

## Make FerrumGIT your default

FerrumGIT is listed in Open With for folders (it opens the repository) and
can be the default for `.patch` / `.diff` files (it opens the repository the
patch is in). On Windows the installer adds *Open in FerrumGIT* to folders'
context menu.

- **macOS:** Finder lists FerrumGIT under *Open With* for these types after
  installing; **Settings › Default Apps** shows who opens each type now and
  makes FerrumGIT the default for one type (*Make FerrumGIT default*) or all
  (*Make default for all*) through NSWorkspace (macOS 12+; macOS may ask you
  to confirm). *Restore previous* gives each type back to the app that had it
  (remembered in `~/.ferrum/default-apps.json`). Finder's Get Info › Open
  with › Change All works too. FerrumLauncher's **Default apps** view (★ in
  its title bar) has the same buttons for every installed app.
- **Linux:** the `.deb`'s desktop entry lists the MIME types (`MimeType=`);
  the buttons run `xdg-mime default ferrum-<id>.desktop <type>`.
- **Windows:** the installer registers FerrumGIT under *Open With* and in
  Settings › Apps › Default apps; Windows doesn't let apps make themselves
  the default, so the button opens that Settings page.

Every Ferrum app also has **Settings › Default Apps › Inside Ferrum**: the
terminal (FerrumTerm, Ghostty, iTerm, Terminal, Warp) and editor (FerrumIDE,
VS Code, Zed, Cursor) that Ferrum's own *Open in terminal* / *Open in editor*
buttons use, kept in `~/.ferrum/default-apps.json`.
