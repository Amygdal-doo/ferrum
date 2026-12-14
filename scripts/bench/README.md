# ferrum-bench

Startup, memory and CPU figures for Ferrum apps and the apps they replace,
measured from outside the app, the same way for every app. It covers any `.app`
or binary, so FerrumIDE can be compared with VS Code, Zed and RSCode on the
same machine and with the same method.

Python 3 standard library only (3.9 or later, the version macOS ships), no
dependencies. `run` works on macOS only.

## Usage

```sh
# Print the plan: which bundle, the launch and quit commands, the output files. Launches nothing.
scripts/bench/bench.py run editor ~/src/some-repo --runs 5 --dry-run

# Measure. Each run takes about 95 s (90 s of sampling, then quit and a 5 s pause).
scripts/bench/bench.py run editor ~/src/some-repo --runs 5
scripts/bench/bench.py run vscode ~/src/some-repo --runs 5
scripts/bench/bench.py run Zed ~/src/some-repo --runs 5
scripts/bench/bench.py run ~/Downloads/RSCode.app ~/src/some-repo --runs 5

# Compare: one column per app, in the order given.
scripts/bench/bench.py report scripts/bench/results/2026-12-14-{ferrumide,visual-studio-code,zed,rscode}.json \
    --title "Editors, folder open" -o scripts/bench/results/2026-12-14-editors.md
```

The `app` argument can be:

- a Ferrum id or name from `catalog.json` (`editor`, `term`, `FerrumGIT`, …):
  the installed bundle in `~/Applications/Ferrum` or `/Applications`, or else
  `target/release/<binary>` of this repository (build it with `cargo build --release`);
- the name of any app in `/Applications`, `~/Applications` or
  `/Applications/Utilities` (`Zed`, `Warp`, `"Visual Studio Code"`), or a short
  alias (`vscode`, `iterm`, `gitkraken`, `tableplus`, …);
- a path to a `.app` bundle or to an executable.

The optional second argument is the folder or file to open. It is passed as
argv (`open -a App --args PATH`); `--open-with document` sends it as an
open-document event instead (`open -a App PATH`), for apps that ignore argv.

| Option | Default | |
|---|---|---|
| `--runs N` | 5 | figures are the median of N runs |
| `--dry-run` | | print the plan and exit |
| `--duration S` | 90 | sample for S seconds; "memory at" is read here |
| `--idle-from S` | 60 | idle CPU is measured from S to `--duration` |
| `--interval S` | 0.1 | sampling period |
| `--settle-cpu P` / `--settle-window S` | 5 / 1 | "ready": the tree below P % of one core for S seconds |
| `--cooldown S` | 5 | pause between runs |
| `--quit-timeout S` | 20 | then SIGTERM, then SIGKILL (the run is marked killed) |
| `--label NAME` | app name | column title |
| `--allow-running` | | measure even if the app already runs (its existing processes are ignored) |
| `--keep-series` | | store every sample in the JSON, for plotting |
| `--out-dir DIR` | `scripts/bench/results` | |

Each `run` writes `results/<date>-<app>.json` (settings, method, machine, every
run's figures, medians) and `results/<date>-<app>.md` (the same as a page). Running
again on the same day overwrites them. `report` puts any number of JSON files
side by side.

## What is measured

All figures cover the app's whole process tree: every new process whose
executable lies inside the bundle (Electron and Chromium helpers, language
servers shipped in the bundle, a terminal's server) and all their descendants
(shells, git, external language servers). The clock starts right before the
launch command.

| Figure | How |
|---|---|
| Window shown | first poll in which a process of the tree owns an on-screen, layer-0 window of at least 100×100 px. Read with `CGWindowListCopyWindowInfo` from a ten-line Swift helper, compiled once with `swiftc` into `~/Library/Caches/ferrum-bench` (it runs in about 50 ms; `swift` would take a second per call). It needs no Screen Recording or Accessibility permission. Without `swiftc` it falls back to System Events (`osascript`), which needs Accessibility. |
| Ready (CPU settled) | start of the first stretch of `--settle-window` seconds, after the window appeared, in which the tree used less than `--settle-cpu` % of one core |
| Peak memory, phys_footprint | highest sum over the tree of `ri_phys_footprint` (`proc_pid_rusage`, `RUSAGE_INFO_V4`), sampled every 100 ms for 90 s. This is the Memory column of Activity Monitor. |
| Peak memory, RSS | the same with `ri_resident_size`, the number `ps -o rss` shows |
| Memory at 90 s | both sums at 90 s. At that point `footprint(1)` and `ps` are also run once on the tree, and their totals are recorded next to each run as a cross-check. |
| CPU time until ready | user + system time of the tree at ready (from `proc_pid_rusage`, converted with `mach_timebase_info`) |
| Idle CPU, 60–90 s | tree CPU time between 60 and 90 s over 30 s, in % of one core |
| Quit time | AppleScript `tell application id "<bundle id>" to quit` (SIGTERM for a bare binary) until the processes that owned the window have exited. Processes still running afterwards are listed in the report and killed so the next run starts clean. |

The process list is read with libproc (`proc_listallpids`, `proc_pidinfo`,
`proc_pidpath`), not by running `ps` ten times a second: `ps` costs about 70 ms
of CPU per call, which would compete with the app under test. The
benchmark's own processes are never part of the tree.

Limits worth knowing:

- A process that starts and exits between two samples (100 ms) is not seen;
  its CPU time is missing from the totals.
- System services that work for the app (WindowServer, `mds`, XPC services
  launched by launchd outside the bundle) are not counted, for any app.
- Quitting a terminal with running sessions, or an editor with unsaved files,
  can show a dialog; quit then hits the timeout and the run is marked killed.
  Benchmark with a clean profile, and turn off "confirm on quit" where the app
  has it.
- FerrumTerm keeps a server running for persistent sessions. Quit it fully
  (or run with `--allow-running`, which leaves an existing server out of the
  figures) before measuring.

## Getting comparable numbers

- Same machine, on AC power, nothing heavy running; the machine, macOS version
  and power source are recorded in every result.
- One run first that you throw away, so every app has its files in the disk cache
  (or compare only cold starts after a reboot; do not mix the two).
- Open the same folder in every app. A medium repository (this one works) is
  more telling than an empty folder.
- Use each app's default settings, signed in where it requires it, and with
  extensions/plugins off where the app has them, then say so in the title.
- Five runs or more. The raw samples are in the report, so outliers show.

## Suggested comparisons

```sh
B=scripts/bench/bench.py; R=~/src/some-repo; D=$(date +%F); O=scripts/bench/results

# Editors, folder open
$B run editor $R; $B run vscode $R; $B run Zed $R; $B run /path/to/RSCode.app $R
$B report $O/$D-{ferrumide,visual-studio-code,zed,rscode}.json --title "Editors" -o $O/$D-editors.md

# Terminals, empty window (a shell starts in each)
$B run term; $B run Warp; $B run iTerm; $B run Ghostty
$B report $O/$D-{ferrumterm,warp,iterm,ghostty}.json --title "Terminals" -o $O/$D-terminals.md

# API clients
$B run api; $B run Postman; $B run Insomnia
$B report $O/$D-{ferrumapi,postman,insomnia}.json --title "API clients" -o $O/$D-api.md

# Git clients, repository open
$B run git $R; $B run GitKraken $R; $B run Fork $R
$B report $O/$D-{ferrumgit,gitkraken,fork}.json --title "Git clients" -o $O/$D-git.md

# Database clients, no connection open
$B run data; $B run TablePlus; $B run DBeaver
$B report $O/$D-{ferrumdata,tableplus,dbeaver}.json --title "Database clients" -o $O/$D-data.md
```

Check each command with `--dry-run` first: it shows which bundle was found and
whether the app is already running. If an app ignores the folder passed as
argv (the window opens empty), measure it with `--open-with document`, and
note it in the title.

## Tests

```sh
python3 -m unittest discover -s scripts/bench/tests -v
```

They cover the parsers (`ps`, `footprint`, the window list), the median and
aggregation, the "ready" rule, app resolution, the launch and quit commands, the
markdown report, `--dry-run`, and the sampling loop against a simulated app on a
fake clock. Nothing is launched; one test reads the test process's own
`proc_pid_rusage`.
