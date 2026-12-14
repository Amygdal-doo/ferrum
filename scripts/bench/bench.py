#!/usr/bin/env python3
"""Outside-in startup, memory and CPU benchmark for Ferrum apps and competitors.

  scripts/bench/bench.py run editor ~/src/some-repo --runs 5
  scripts/bench/bench.py run "/Applications/Visual Studio Code.app" ~/src/some-repo --runs 5
  scripts/bench/bench.py run Zed ~/src/some-repo --runs 5 --dry-run
  scripts/bench/bench.py report scripts/bench/results/2026-12-14-*.json -o compare.md

See scripts/bench/README.md. Python 3 standard library only; macOS only for `run`.
"""

from __future__ import annotations

import argparse
import datetime
import json
import os
import shlex
import sys
import time

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

from ferrumbench import __version__  # noqa: E402
from ferrumbench import procs as P  # noqa: E402
from ferrumbench import report as R  # noqa: E402
from ferrumbench import target as T  # noqa: E402
from ferrumbench import windows as W  # noqa: E402
from ferrumbench.measure import Settings, real_env, run_once  # noqa: E402
from ferrumbench.stats import aggregate  # noqa: E402

RESULTS = os.path.join(os.path.dirname(os.path.abspath(__file__)), "results")


def log(msg: str) -> None:
    print(f"[bench] {msg}", file=sys.stderr, flush=True)


def settings_from(a: argparse.Namespace) -> Settings:
    return Settings(end_s=a.duration, idle_from_s=a.idle_from, interval_s=a.interval,
                    settle_pct=a.settle_cpu, settle_window_s=a.settle_window,
                    window_timeout_s=a.window_timeout, quit_timeout_s=a.quit_timeout)


def already_running(t: T.Target) -> list:
    return sorted(p.pid for p in P.ps_table().values() if P.in_dir(p.path, t.prefixes))


def cmd_run(a: argparse.Namespace) -> int:
    if sys.platform != "darwin":
        log("`run` needs macOS (proc_pid_rusage, CGWindowList, AppleScript)")
        return 2
    try:
        t = T.resolve(a.app, a.label)
    except LookupError as e:
        log(str(e))
        return 2
    open_path = os.path.abspath(os.path.expanduser(a.path)) if a.path else None
    if open_path and not os.path.exists(open_path):
        log(f"no such file or folder: {open_path}")
        return 2
    s = settings_from(a)
    if not s.interval_s > 0 or not 0 <= s.idle_from_s < s.end_s:
        log("need --interval > 0 and 0 <= --idle-from < --duration")
        return 2
    launch = T.launch_command(t, open_path, a.open_with)
    quit_cmd = T.quit_command(t)
    date = datetime.date.today().isoformat()
    out = os.path.join(a.out_dir, f"{date}-{t.slug}")
    running = already_running(t)
    helper = W.helper_path()

    print(f"""Plan
  app          {t.label} {t.version or ''} ({t.kind}{', ' + t.catalog_id if t.catalog_id else ''})
  path         {t.path}
  bundle id    {t.bundle_id or '-'}
  open         {open_path or '(nothing)'}
  launch       {shlex.join(launch)}
  quit         {shlex.join(quit_cmd) if quit_cmd else 'SIGTERM to the main processes'}, then SIGTERM/SIGKILL after {s.quit_timeout_s:g} s
  tree         new processes under {t.path} and their descendants
  sampling     every {s.interval_s:g} s for {s.end_s:g} s (libproc + proc_pid_rusage); footprint(1) and ps cross-check at the end
  window       {'compiled Swift CGWindowList helper ' + helper + (' (cached)' if os.access(helper, os.X_OK) else ' (compiled on first run)')}
  ready        tree < {s.settle_pct:g} % of one core for {s.settle_window_s:g} s after the window
  idle CPU     {s.idle_from_s:g}-{s.end_s:g} s
  runs         {a.runs}, {a.cooldown:g} s pause between runs (~{a.runs * (s.end_s + a.cooldown + 5) / 60:.1f} min)
  output       {out}.json and {out}.md""")
    if running:
        print(f"  WARNING      already running: pids {running}; quit it first or pass --allow-running")
    if a.dry_run:
        print("Dry run: nothing launched.")
        return 0
    if running and not a.allow_running:
        log("the app is already running; quit it first (or --allow-running to ignore those processes)")
        return 1

    exe = W.build_helper()
    if not exe:
        log("swiftc not available; falling back to System Events (needs Accessibility)")
    probe = W.WindowProbe(exe)
    rusage = P.try_rusage()
    env = real_env(launch, quit_cmd, probe, rusage)

    result = {
        "tool": "ferrum-bench", "tool_version": __version__, "date": date,
        "app": {"label": t.label, "kind": t.kind, "path": t.path, "bundle_id": t.bundle_id,
                "version": t.version, "catalog_id": t.catalog_id},
        "settings": dict(s._asdict(), runs=a.runs, cooldown_s=a.cooldown,
                         open_path=open_path, open_with=a.open_with),
        "method": {"launch_command": launch, "quit_command": quit_cmd,
                   "window_probe": probe.method,
                   "memory": "proc_pid_rusage ri_phys_footprint" if rusage else "unavailable",
                   "rss": "ps -o rss", "cpu": "proc_pid_rusage user+system" if rusage else "ps time"},
        "machine": R.machine(),
        "runs": [],
    }
    os.makedirs(a.out_dir, exist_ok=True)
    for i in range(a.runs):
        if i:
            time.sleep(a.cooldown)
        log(f"run {i + 1}/{a.runs}: {t.label}")
        run = run_once(env, t.prefixes, s, log)
        if not a.keep_series:
            run.pop("series", None)
        result["runs"].append(run)
        m = run["metrics"]
        log("  " + ", ".join(f"{k}={v:.2f}" for k, v in m.items() if v is not None))
        result["summary"] = aggregate([r["metrics"] for r in result["runs"]])
        result["settings"]["runs"] = len(result["runs"])
        with open(out + ".json", "w") as f:
            json.dump(result, f, indent=1)
    with open(out + ".md", "w") as f:
        f.write(R.markdown([result], f"{t.label} benchmark"))
    print(R.comparison_table([result]))
    log(f"wrote {out}.json and {out}.md")
    return 0


def cmd_report(a: argparse.Namespace) -> int:
    results = [R.load(p) for p in a.files]
    text = R.markdown(results, a.title)
    if a.output:
        with open(a.output, "w") as f:
            f.write(text)
        log(f"wrote {a.output}")
    else:
        print(text)
    return 0


def parser() -> argparse.ArgumentParser:
    p = argparse.ArgumentParser(description=__doc__,
                                formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = p.add_subparsers(dest="cmd", required=True)

    r = sub.add_parser("run", help="launch an app N times and measure it")
    r.add_argument("app", help="Ferrum catalog id or name (editor, FerrumTerm), an app "
                               "name in /Applications (Zed), or a path to a .app or binary")
    r.add_argument("path", nargs="?", help="folder or file to open")
    r.add_argument("--runs", type=int, default=5, help="runs; figures are medians (default 5)")
    r.add_argument("--dry-run", action="store_true", help="print the plan, launch nothing")
    r.add_argument("--label", help="column title in the report (default: app name)")
    r.add_argument("--duration", type=float, default=90.0, help="seconds to sample (default 90)")
    r.add_argument("--idle-from", type=float, default=60.0,
                   help="idle CPU window starts here, ends at --duration (default 60)")
    r.add_argument("--interval", type=float, default=0.1, help="sampling period, s (default 0.1)")
    r.add_argument("--settle-cpu", type=float, default=5.0,
                   help="ready when the tree is below this %% of one core (default 5)")
    r.add_argument("--settle-window", type=float, default=1.0,
                   help="... for this many seconds (default 1)")
    r.add_argument("--window-timeout", type=float, default=60.0)
    r.add_argument("--quit-timeout", type=float, default=20.0)
    r.add_argument("--cooldown", type=float, default=5.0, help="pause between runs, s")
    r.add_argument("--open-with", choices=["args", "document"], default="args",
                   help="pass the path as argv (open --args, default) or as an open-document event")
    r.add_argument("--allow-running", action="store_true",
                   help="run even if the app already runs (its processes are ignored)")
    r.add_argument("--keep-series", action="store_true",
                   help="store every sample (t, cpu, footprint, rss) in the JSON")
    r.add_argument("--out-dir", default=RESULTS)
    r.set_defaults(func=cmd_run)

    rep = sub.add_parser("report", help="side-by-side markdown table from result JSON files")
    rep.add_argument("files", nargs="+")
    rep.add_argument("-o", "--output", help="write here instead of stdout")
    rep.add_argument("--title", default="Ferrum benchmark")
    rep.set_defaults(func=cmd_report)
    return p


def main(argv=None) -> int:
    a = parser().parse_args(argv)
    if getattr(a, "runs", 1) < 1:
        log("--runs must be at least 1")
        return 2
    return a.func(a)


if __name__ == "__main__":
    sys.exit(main())
