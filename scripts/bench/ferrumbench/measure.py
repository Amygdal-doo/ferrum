"""One run: launch, sample the process tree until `end_s`, quit, derive metrics.

Every side effect (ps, rusage, window probe, launch, quit, kill, clock) is
injected through `Env`, so the loop is unit-tested with a fake app.
"""

from __future__ import annotations

import os
import signal
import subprocess
import time
from typing import Callable, Dict, List, NamedTuple, Optional, Set

from . import procs as P
from .stats import derive_metrics


class Settings(NamedTuple):
    end_s: float = 90.0  # sample until here, then read "memory at end"
    idle_from_s: float = 60.0  # idle CPU is measured over [idle_from_s, end_s]
    interval_s: float = 0.1  # sampling period
    settle_pct: float = 5.0  # "ready": tree below this % of one core ...
    settle_window_s: float = 1.0  # ... for this long
    window_timeout_s: float = 60.0  # give up waiting for a window
    quit_timeout_s: float = 20.0  # then SIGTERM, then SIGKILL


class Env(NamedTuple):
    ps: Callable[[], Dict[int, P.Proc]]  # process table, polled every tick
    ps_check: Callable[[], Dict[int, P.Proc]]  # `ps` itself, once at the end
    usage: Callable[[int], Optional[P.Usage]]
    windows_of: Callable[[Set[int]], Set[int]]
    launch: Callable[[], Optional[int]]  # returns a root pid (binaries) or None
    quit: Callable[[Set[int]], None]  # graceful quit request
    kill: Callable[[int, int], None]  # os.kill
    clock: Callable[[], float]
    sleep: Callable[[float], None]
    footprint: Callable[[Set[int]], Optional[dict]]


def real_env(launch_cmd: List[str], quit_cmd: Optional[List[str]],
             probe, rusage: Optional[P.Rusage]) -> Env:
    def launch() -> Optional[int]:
        if launch_cmd[0] == "open":
            subprocess.run(launch_cmd, check=False, stdout=subprocess.DEVNULL,
                           stderr=subprocess.DEVNULL)
            return None
        proc = subprocess.Popen(launch_cmd, stdout=subprocess.DEVNULL,
                                stderr=subprocess.DEVNULL, start_new_session=True)
        return proc.pid

    def quit_app(pids: Set[int]) -> None:
        if quit_cmd:
            subprocess.run(quit_cmd, check=False, capture_output=True, timeout=30)
        else:
            for pid in pids:
                _safe_kill(os.kill, pid, signal.SIGTERM)

    return Env(
        ps=P.process_table(),
        ps_check=P.ps_table,
        usage=rusage.get if rusage else (lambda pid: None),
        windows_of=probe.windows_of,
        launch=launch,
        quit=quit_app,
        kill=os.kill,
        clock=time.monotonic,
        sleep=time.sleep,
        footprint=P.footprint_tool,
    )


def _safe_kill(kill, pid: int, sig: int) -> None:
    try:
        kill(pid, sig)
    except (ProcessLookupError, PermissionError):
        pass


def run_once(env: Env, prefixes: List[str], s: Settings, log=lambda m: None) -> dict:
    baseline = set(env.ps().keys())
    t0 = env.clock()
    root = env.launch()
    roots = [root] if root else []

    samples: List[dict] = []
    cpu_seen: Dict[int, float] = {}  # last CPU seen per pid; kept after exit
    seen: Set[int] = set()
    window_s: Optional[float] = None
    window_pids: Set[int] = set()
    tree: Set[int] = set()
    table: Dict[int, P.Proc] = {}
    next_tick = 0.0

    while True:
        t = env.clock() - t0
        table = env.ps()
        tree = P.find_tree(table, baseline, prefixes, roots) | (seen & set(table))
        seen |= tree
        fp = rss = 0
        for pid in tree:
            u = env.usage(pid)
            if u is not None:  # ri_resident_size is the number `ps -o rss` shows
                fp += u.footprint
                rss += u.resident
                cpu_seen[pid] = max(cpu_seen.get(pid, 0.0), u.cpu)
            else:
                rss += table[pid].rss
                cpu_seen[pid] = max(cpu_seen.get(pid, 0.0), table[pid].cpu)
        samples.append({"t": round(t, 4), "cpu": round(sum(cpu_seen.values()), 4),
                        "footprint": fp, "rss": rss, "procs": len(tree)})
        if window_s is None and tree:
            t_probe = env.clock() - t0  # the window list is read from here on
            owners = env.windows_of(tree)
            if owners:
                window_s, window_pids = round(t_probe, 4), owners
                log(f"window after {t_probe:.2f} s")
        if t >= s.end_s:
            break
        if window_s is None and t >= s.window_timeout_s:
            log("no window appeared; giving up on this run")
            break
        next_tick += s.interval_s
        env.sleep(max(0.0, next_tick - (env.clock() - t0)))

    fp_tool = env.footprint(tree) if tree else None
    ps_now = env.ps_check()
    ps_rss = sum(ps_now[p].rss for p in tree if p in ps_now) if tree else None
    quit_s, killed, leftover = _quit(env, table, tree, window_pids, s)
    metrics = derive_metrics(samples, window_s, quit_s, s.end_s, s.idle_from_s,
                             s.settle_pct, s.settle_window_s)
    return {
        "metrics": metrics,
        "footprint_tool_at_end": fp_tool,
        "ps_rss_at_end": ps_rss,
        "killed": killed,
        "lingering_after_quit": leftover,
        "process_names": sorted({os.path.basename(table[p].path) for p in tree if p in table}),
        "series": {k: [x[k] for x in samples] for k in ("t", "cpu", "footprint", "rss", "procs")},
    }


def _quit(env: Env, table, tree: Set[int], window_pids: Set[int], s: Settings):
    """Ask the app to quit. Quit time ends when the main processes (those with
    windows, else the top of the tree) are gone. Stragglers are killed so the
    next run starts clean; they are reported, not timed."""
    if not tree:
        return None, False, []
    main = (window_pids & tree) or P.top_level(table, tree)
    t0 = env.clock()
    env.quit(main)
    quit_s, killed = None, False
    while True:
        alive = set(env.ps().keys())
        if not (main & alive):
            quit_s = env.clock() - t0
            break
        if env.clock() - t0 > s.quit_timeout_s:
            killed = True
            break
        env.sleep(0.02)
    lingering = _same_procs(env.ps(), table, tree)
    names = sorted({os.path.basename(table[p].path) for p in lingering})
    targets = lingering
    for sig in (signal.SIGTERM, signal.SIGKILL):
        if not targets:
            break
        for pid in targets:
            _safe_kill(env.kill, pid, sig)
        env.sleep(1.0)
        targets = _same_procs(env.ps(), table, set(targets))
    return quit_s, killed, names


def _same_procs(now: Dict[int, P.Proc], before: Dict[int, P.Proc], pids: Set[int]) -> List[int]:
    """Pids still alive and still running the same executable (never signal a
    pid that was recycled by an unrelated process)."""
    return sorted(p for p in pids if p in now and p in before and now[p].path == before[p].path)
