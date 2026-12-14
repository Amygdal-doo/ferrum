"""Machine description, result JSON and the side-by-side markdown table."""

from __future__ import annotations

import json
import platform
import subprocess
from typing import List, Optional

from .stats import METRICS


def _cmd(args: List[str]) -> str:
    try:
        return subprocess.run(args, capture_output=True, text=True, timeout=10,
                              check=False).stdout.strip()
    except OSError:
        return ""


def machine() -> dict:
    mem = _cmd(["sysctl", "-n", "hw.memsize"])
    power = _cmd(["pmset", "-g", "batt"]).splitlines()
    return {
        "model": _cmd(["sysctl", "-n", "hw.model"]),
        "cpu": _cmd(["sysctl", "-n", "machdep.cpu.brand_string"]),
        "cores": _cmd(["sysctl", "-n", "hw.ncpu"]),
        "memory_gib": round(int(mem) / 2**30) if mem.isdigit() else None,
        "macos": f'{_cmd(["sw_vers", "-productVersion"])} ({_cmd(["sw_vers", "-buildVersion"])})',
        "arch": platform.machine(),
        "power": power[0].replace("Now drawing from ", "").strip("'") if power else "",
    }


def fmt(value: Optional[float], unit: str) -> str:
    if value is None:
        return "–"
    if unit == "s":
        return f"{value:.2f} s" if value < 10 else f"{value:.1f} s"
    if unit == "mib":
        return f"{value:,.0f} MB"
    if unit == "pct":
        return f"{value:.1f} %"
    return f"{value:.0f}"


def label_for(key_label: str, result: dict) -> str:
    s = result["settings"]
    return key_label.format(end=_n(s["end_s"]), idle_from=_n(s["idle_from_s"]))


def _mb(v: Optional[float]) -> Optional[float]:
    return None if not v else v / (1024 * 1024)


def _n(x: float) -> str:
    return f"{x:g}"


def comparison_table(results: List[dict]) -> str:
    """Rows: metrics. Columns: apps (median of N runs). Lower is better."""
    if not results:
        return ""
    head = "| Metric (median, lower is better) | " + " | ".join(
        f'{r["app"]["label"]} {r["app"].get("version") or ""}'.strip() for r in results) + " |"
    sep = "|---|" + "---:|" * len(results)
    rows = [head, sep]
    for key, label, unit in METRICS:
        cells = [fmt(r["summary"][key]["median"], unit) for r in results]
        rows.append(f"| {label_for(label, results[0])} | " + " | ".join(cells) + " |")
    rows.append("| Runs | " + " | ".join(str(r["settings"]["runs"]) for r in results) + " |")
    return "\n".join(rows)


def samples_section(r: dict) -> str:
    lines = [f'### {r["app"]["label"]}', "",
             f'`{r["app"]["path"]}` · {r["app"]["kind"]} · '
             f'version {r["app"].get("version") or "?"} · '
             f'opened `{r["settings"].get("open_path") or "(nothing)"}` · {r["date"]}', ""]
    n = len(r["runs"])
    lines.append("| Metric | " + " | ".join(f"Run {i + 1}" for i in range(n)) + " | Median |")
    lines.append("|---|" + "---:|" * (n + 1))
    for key, label, unit in METRICS:
        agg = r["summary"][key]
        cells = [fmt(v, unit) for v in agg["samples"]]
        lines.append(f"| {label_for(label, r)} | " + " | ".join(cells)
                     + f" | **{fmt(agg['median'], unit)}** |")
    notes = []
    for i, run in enumerate(r["runs"]):
        if run.get("killed"):
            notes.append(f"run {i + 1}: did not quit within the timeout and was killed")
        if run.get("lingering_after_quit"):
            notes.append(f"run {i + 1}: still running after quit and killed: "
                         + ", ".join(run["lingering_after_quit"]))
    for i, run in enumerate(r["runs"]):
        fp = (run.get("footprint_tool_at_end") or {}).get("total")
        ps = run.get("ps_rss_at_end")
        if fp or ps:
            notes.append(f"run {i + 1} cross-check at end: footprint(1) {fmt(_mb(fp), 'mib')}, "
                         f"ps RSS {fmt(_mb(ps), 'mib')}")
    if r["runs"] and r["runs"][-1].get("process_names"):
        notes.append("processes: " + ", ".join(r["runs"][-1]["process_names"]))
    if notes:
        lines += [""] + [f"- {x}" for x in notes]
    return "\n".join(lines)


def method_section(r: dict) -> str:
    s = r["settings"]
    return f"""All figures are measured from outside the app, over its whole process tree
(every process whose executable is inside the app bundle, plus their
descendants), and are the median of {s['runs']} runs. Clock starts just before
the launch command.

- **Window shown**: first poll (every {s['interval_s']:g} s) where a process of the
  tree owns an on-screen, layer-0 window of at least 100×100 px
  ({r['method']['window_probe']}).
- **Ready**: start of the first {s['settle_window_s']:g} s stretch after the window
  appeared in which the tree used less than {s['settle_pct']:g} % of one core.
- **Peak memory**: highest sum over the tree, sampled every {s['interval_s']:g} s for
  {_n(s['end_s'])} s; phys_footprint from `proc_pid_rusage` (`ri_phys_footprint`, what
  Activity Monitor calls Memory); RSS is the resident size from the same call,
  the number `ps -o rss` shows. Both are checked once at the end against
  `footprint(1)` and `ps`.
- **Memory at {_n(s['end_s'])} s**: the same sums at {_n(s['end_s'])} s.
- **CPU time until ready**: user + system time of the tree at ready.
- **Idle CPU**: tree CPU time between {_n(s['idle_from_s'])} s and {_n(s['end_s'])} s divided by the
  wall time, in % of one core.
- **Quit time**: AppleScript `quit` (SIGTERM for bare binaries) until the
  window-owning processes have exited.
- Launch: `{' '.join(r['method']['launch_command'])}`; {s['cooldown_s']:g} s pause between runs."""


def machine_section(m: dict) -> str:
    return (f"{m.get('model')} · {m.get('cpu')} · {m.get('cores')} cores · "
            f"{m.get('memory_gib')} GB · macOS {m.get('macos')} · power: {m.get('power')}")


def markdown(results: List[dict], title: str = "Ferrum benchmark") -> str:
    if not results:
        return f"# {title}\n\nNo results.\n"
    parts = [f"# {title}", "", comparison_table(results), "",
             "## Machine", "", machine_section(results[0]["machine"]), ""]
    others = {machine_section(r["machine"]) for r in results[1:]} - {
        machine_section(results[0]["machine"])}
    if others:
        parts += ["Warning: these results come from different machines:", ""]
        parts += [f"- {o}" for o in sorted(others)] + [""]
    parts += ["## Method", "", method_section(results[0]), "", "## Raw samples", ""]
    for r in results:
        parts += [samples_section(r), ""]
    return "\n".join(parts)


def load(path: str) -> dict:
    with open(path) as f:
        return json.load(f)
