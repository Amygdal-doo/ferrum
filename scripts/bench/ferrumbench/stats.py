"""Pure functions: median, metrics derived from a run's samples, aggregation.

No I/O here, so everything is unit-tested without a GUI.
"""

from __future__ import annotations

from typing import Dict, List, Optional, Sequence

# Order and units of the metrics in JSON and in the markdown table.
# (key, label, unit) where unit is one of "s", "mib", "pct".
METRICS = [
    ("window_s", "Window shown", "s"),
    ("ready_s", "Ready (CPU settled)", "s"),
    ("peak_footprint_mib", "Peak memory (phys_footprint, all processes)", "mib"),
    ("peak_rss_mib", "Peak memory (RSS, all processes)", "mib"),
    ("end_footprint_mib", "Memory at {end} s (phys_footprint)", "mib"),
    ("end_rss_mib", "Memory at {end} s (RSS)", "mib"),
    ("cpu_to_ready_s", "CPU time until ready", "s"),
    ("idle_cpu_pct", "Idle CPU, {idle_from}-{end} s", "pct"),
    ("quit_s", "Quit time", "s"),
    ("max_processes", "Processes (max)", "n"),
]

MIB = 1024 * 1024


def median(values: Sequence[Optional[float]]) -> Optional[float]:
    """Median of the values that are not None; None when there are none."""
    xs = sorted(v for v in values if v is not None)
    if not xs:
        return None
    mid = len(xs) // 2
    if len(xs) % 2:
        return float(xs[mid])
    return (xs[mid - 1] + xs[mid]) / 2.0


def value_at(samples: List[dict], t: float, key: str) -> Optional[float]:
    """Value of `key` in the first sample taken at or after time t."""
    for s in samples:
        if s["t"] >= t:
            return s[key]
    return None


def ready_time(
    samples: List[dict],
    window_s: Optional[float],
    settle_pct: float,
    settle_window_s: float,
) -> Optional[float]:
    """Start of the first quiet stretch after the window appeared.

    Quiet: over `settle_window_s` seconds the whole tree used less than
    `settle_pct` percent of one core. Samples carry `t` (s since launch) and
    `cpu` (cumulative CPU seconds of the tree).
    """
    if window_s is None:
        return None
    n = len(samples)
    j = 0
    for i in range(n):
        start = samples[i]
        if start["t"] < window_s:
            continue
        if j < i:
            j = i
        while j < n and samples[j]["t"] < start["t"] + settle_window_s:
            j += 1
        if j >= n:
            return None
        end = samples[j]
        span = end["t"] - start["t"]
        if span <= 0:
            continue
        pct = 100.0 * (end["cpu"] - start["cpu"]) / span
        if pct < settle_pct:
            return start["t"]
    return None


def derive_metrics(
    samples: List[dict],
    window_s: Optional[float],
    quit_s: Optional[float],
    end_s: float,
    idle_from_s: float,
    settle_pct: float,
    settle_window_s: float,
) -> Dict[str, Optional[float]]:
    """Turn one run's samples into the figures of the table.

    Each sample: {"t", "cpu" (s), "footprint" (bytes), "rss" (bytes), "procs"}.
    """
    ready = ready_time(samples, window_s, settle_pct, settle_window_s)
    cpu_ready = value_at(samples, ready, "cpu") if ready is not None else None
    cpu_from = value_at(samples, idle_from_s, "cpu")
    cpu_end = value_at(samples, end_s, "cpu")
    t_from = next((s["t"] for s in samples if s["t"] >= idle_from_s), None)
    t_end = next((s["t"] for s in samples if s["t"] >= end_s), None)
    idle = None
    if None not in (cpu_from, cpu_end, t_from, t_end) and t_end > t_from:
        idle = 100.0 * (cpu_end - cpu_from) / (t_end - t_from)
    fp_end = value_at(samples, end_s, "footprint")
    rss_end = value_at(samples, end_s, "rss")
    return {
        "window_s": window_s,
        "ready_s": ready,
        "peak_footprint_mib": _mib(max((s["footprint"] for s in samples), default=None)),
        "peak_rss_mib": _mib(max((s["rss"] for s in samples), default=None)),
        "end_footprint_mib": _mib(fp_end),
        "end_rss_mib": _mib(rss_end),
        "cpu_to_ready_s": cpu_ready,
        "idle_cpu_pct": idle,
        "quit_s": quit_s,
        "max_processes": max((s["procs"] for s in samples), default=None),
    }


def aggregate(runs: List[Dict[str, Optional[float]]]) -> Dict[str, dict]:
    """Median, min, max and sample count of every metric over the runs."""
    out = {}
    for key, _label, _unit in METRICS:
        vals = [r.get(key) for r in runs]
        present = [v for v in vals if v is not None]
        out[key] = {
            "median": median(present),
            "min": min(present) if present else None,
            "max": max(present) if present else None,
            "n": len(present),
            "samples": vals,
        }
    return out


def _mib(v: Optional[float]) -> Optional[float]:
    return None if v is None else v / MIB
