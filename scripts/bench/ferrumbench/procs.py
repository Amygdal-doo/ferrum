"""Processes: the `ps` table, the app's process tree, proc_pid_rusage and `footprint`."""

from __future__ import annotations

import ctypes
import re
import subprocess
from typing import Dict, Iterable, List, NamedTuple, Optional, Set


class Proc(NamedTuple):
    pid: int
    ppid: int
    rss: int  # bytes
    cpu: float  # seconds (from `ps time`, coarse)
    path: str


PS_ARGS = ["ps", "-axo", "pid=,ppid=,rss=,time=,comm="]


def parse_cputime(text: str) -> float:
    """`ps` time column: `0:00.58`, `12:03.10`, `1:02:03.45` or `2-01:02:03`."""
    days = 0
    if "-" in text:
        d, text = text.split("-", 1)
        days = int(d)
    secs = 0.0
    for part in text.split(":"):
        secs = secs * 60 + float(part)
    return days * 86400 + secs


def parse_ps(text: str) -> Dict[int, Proc]:
    """Parse `ps -axo pid=,ppid=,rss=,time=,comm=` (comm may contain spaces)."""
    out = {}
    for line in text.splitlines():
        parts = line.split(None, 4)
        if len(parts) < 5:
            continue
        try:
            pid, ppid, rss_kib = int(parts[0]), int(parts[1]), int(parts[2])
            cpu = parse_cputime(parts[3])
        except ValueError:
            continue
        out[pid] = Proc(pid, ppid, rss_kib * 1024, cpu, parts[4].strip())
    return out


def ps_table() -> Dict[int, Proc]:
    res = subprocess.run(PS_ARGS, capture_output=True, text=True, check=False)
    return parse_ps(res.stdout)


class _BsdInfo(ctypes.Structure):
    # Head of struct proc_bsdinfo; the rest of its 136 bytes is padding here.
    _fields_ = [("flags", ctypes.c_uint32), ("status", ctypes.c_uint32),
                ("xstatus", ctypes.c_uint32), ("pid", ctypes.c_uint32),
                ("ppid", ctypes.c_uint32), ("rest", ctypes.c_uint8 * 116)]


PROC_PIDTBSDINFO = 3
PROC_PIDPATHINFO_MAXSIZE = 4096


class LibprocTable:
    """The same table as `ps`, without forking: proc_listallpids, proc_pidinfo
    (PROC_PIDTBSDINFO, for the parent) and proc_pidpath. About ten times
    cheaper than `ps`, which matters when sampling every 100 ms next to the
    app under test. rss and cpu are left at 0: they come from rusage."""

    def __init__(self) -> None:
        self.lib = ctypes.CDLL("/usr/lib/libSystem.B.dylib", use_errno=True)
        self.path_buf = ctypes.create_string_buffer(PROC_PIDPATHINFO_MAXSIZE)

    def __call__(self) -> Dict[int, Proc]:
        n = self.lib.proc_listallpids(None, 0)
        if n <= 0:
            return {}
        pids = (ctypes.c_int * (n + 64))()
        n = self.lib.proc_listallpids(pids, ctypes.sizeof(pids))
        out = {}
        info = _BsdInfo()
        for pid in pids[:max(n, 0)]:
            if pid <= 0:
                continue
            if self.lib.proc_pidinfo(pid, PROC_PIDTBSDINFO, ctypes.c_uint64(0),
                                     ctypes.byref(info), ctypes.sizeof(info)) <= 0:
                continue
            length = self.lib.proc_pidpath(pid, self.path_buf, PROC_PIDPATHINFO_MAXSIZE)
            path = self.path_buf.raw[:length].decode("utf-8", "replace") if length > 0 else ""
            out[pid] = Proc(pid, info.ppid, 0, 0.0, path)
        return out


def process_table():
    """Fastest available process lister: libproc, else `ps`."""
    try:
        table = LibprocTable()
        if table():
            return table
    except (OSError, AttributeError):
        pass
    return ps_table


def in_dir(path: str, prefixes: Iterable[str]) -> bool:
    return any(path == p or path.startswith(p.rstrip("/") + "/") for p in prefixes)


def find_tree(
    procs: Dict[int, Proc],
    baseline: Set[int],
    prefixes: List[str],
    roots: Iterable[int] = (),
) -> Set[int]:
    """The app's processes: new processes whose executable lies under one of
    `prefixes` (the .app bundle, or the binary itself), the given root pids,
    and every descendant of those."""
    seeds = {p for p in roots if p in procs}
    for pid, pr in procs.items():
        if pid not in baseline and in_dir(pr.path, prefixes):
            seeds.add(pid)
    children: Dict[int, List[int]] = {}
    for pid, pr in procs.items():
        children.setdefault(pr.ppid, []).append(pid)
    tree, stack = set(), list(seeds)
    while stack:
        pid = stack.pop()
        if pid in tree:
            continue
        tree.add(pid)
        stack.extend(c for c in children.get(pid, []) if c not in baseline)
    return tree


def top_level(procs: Dict[int, Proc], tree: Set[int]) -> Set[int]:
    """Tree members whose parent is outside the tree (usually launchd)."""
    return {p for p in tree if p in procs and procs[p].ppid not in tree}


# --- proc_pid_rusage -------------------------------------------------------

RUSAGE_INFO_V4 = 4
# Index of fields in the uint64 array that follows ri_uuid[16] (rusage_info_v4).
RI_USER, RI_SYSTEM, RI_RESIDENT, RI_FOOTPRINT, RI_LIFETIME_MAX_FOOTPRINT = 0, 1, 6, 7, 28


class Usage(NamedTuple):
    cpu: float  # seconds, user + system
    resident: int  # bytes
    footprint: int  # bytes, ri_phys_footprint
    lifetime_max_footprint: int  # bytes


class _RusageV4(ctypes.Structure):
    # 35 uint64 in v4; extra room costs nothing and guards against layout drift.
    _fields_ = [("uuid", ctypes.c_uint8 * 16), ("v", ctypes.c_uint64 * 48)]


class _Timebase(ctypes.Structure):
    _fields_ = [("numer", ctypes.c_uint32), ("denom", ctypes.c_uint32)]


class Rusage:
    """proc_pid_rusage(RUSAGE_INFO_V4) through ctypes. CPU times are in mach
    absolute time units, converted with mach_timebase_info (125/3 on Apple
    silicon, 1/1 on Intel)."""

    def __init__(self) -> None:
        self.lib = ctypes.CDLL("/usr/lib/libSystem.B.dylib", use_errno=True)
        tb = _Timebase()
        self.lib.mach_timebase_info(ctypes.byref(tb))
        self.ns_per_tick = tb.numer / tb.denom

    def get(self, pid: int) -> Optional[Usage]:
        r = _RusageV4()
        if self.lib.proc_pid_rusage(pid, RUSAGE_INFO_V4, ctypes.byref(r)) != 0:
            return None
        v = r.v
        cpu = (v[RI_USER] + v[RI_SYSTEM]) * self.ns_per_tick / 1e9
        return Usage(cpu, v[RI_RESIDENT], v[RI_FOOTPRINT], v[RI_LIFETIME_MAX_FOOTPRINT])


def try_rusage() -> Optional[Rusage]:
    try:
        return Rusage()
    except (OSError, AttributeError):
        return None


# --- footprint(1) ----------------------------------------------------------

_HEADER = re.compile(r"^(.*) \[(\d+)\]:.*Footprint:")
_AUX = re.compile(r"^\s*(phys_footprint|phys_footprint_peak):\s*(\d+)\s*B\s*$")
_SUMMARY = re.compile(r"^Summary Footprint:\s*(\d+)\s*B")


def parse_footprint(text: str) -> dict:
    """Parse `footprint --noCategories -f bytes -p PID ...`.

    Returns {"processes": {pid: {"name", "phys_footprint", "phys_footprint_peak"}},
             "total": sum of phys_footprint, "summary": tool's own total or None}.
    """
    procs: Dict[int, dict] = {}
    current = None
    summary = None
    for line in text.splitlines():
        m = _HEADER.match(line)
        if m:
            current = int(m.group(2))
            procs[current] = {"name": m.group(1).strip(), "phys_footprint": None,
                              "phys_footprint_peak": None}
            continue
        m = _AUX.match(line)
        if m and current is not None:
            procs[current][m.group(1)] = int(m.group(2))
            continue
        m = _SUMMARY.match(line)
        if m:
            summary = int(m.group(1))
    total = sum(p["phys_footprint"] or 0 for p in procs.values())
    return {"processes": procs, "total": total, "summary": summary}


def footprint_tool(pids: Iterable[int]) -> Optional[dict]:
    args = ["footprint", "--noCategories", "-f", "bytes"]
    for p in sorted(pids):
        args += ["-p", str(p)]
    try:
        res = subprocess.run(args, capture_output=True, text=True, timeout=60, check=False)
    except (OSError, subprocess.TimeoutExpired):
        return None
    parsed = parse_footprint(res.stdout)
    return parsed if parsed["processes"] else None
