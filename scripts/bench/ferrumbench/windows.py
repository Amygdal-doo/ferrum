"""Detect the app's first window with CGWindowListCopyWindowInfo.

A ten-line Swift program lists on-screen windows (owner pid, layer, size).
It is compiled once with `swiftc` into ~/Library/Caches/ferrum-bench and then
runs in a few milliseconds, so it can be polled every 100 ms. CGWindowList
needs no Accessibility or Screen Recording permission for pids and bounds
(only window titles need the latter, and they are not used).

Fallback when swiftc is missing: System Events through osascript, which needs
the Accessibility permission for the terminal that runs the benchmark.
"""

from __future__ import annotations

import hashlib
import os
import subprocess
from typing import Iterable, List, NamedTuple, Optional, Set

SWIFT_SOURCE = r"""
import CoreGraphics
import Foundation
let opts: CGWindowListOption = [.optionOnScreenOnly, .excludeDesktopElements]
let list = CGWindowListCopyWindowInfo(opts, kCGNullWindowID) as? [[String: Any]] ?? []
for w in list {
    let pid = w[kCGWindowOwnerPID as String] as? Int ?? -1
    let layer = w[kCGWindowLayer as String] as? Int ?? -1
    let alpha = w[kCGWindowAlpha as String] as? Double ?? 1
    let b = w[kCGWindowBounds as String] as? [String: Double] ?? [:]
    print("\(pid)\t\(layer)\t\(Int(b["Width"] ?? 0))\t\(Int(b["Height"] ?? 0))\t\(alpha)")
}
"""

MIN_SIZE = 100  # px; ignores status items, tooltips and 1x1 helper windows


class Window(NamedTuple):
    pid: int
    layer: int
    width: int
    height: int
    alpha: float


def parse_window_list(text: str) -> List[Window]:
    out = []
    for line in text.splitlines():
        parts = line.split("\t")
        if len(parts) != 5:
            continue
        try:
            out.append(Window(int(parts[0]), int(parts[1]), int(parts[2]),
                              int(parts[3]), float(parts[4])))
        except ValueError:
            continue
    return out


def app_windows(windows: Iterable[Window], pids: Set[int]) -> List[Window]:
    """Normal (layer 0), visible, reasonably sized windows owned by `pids`."""
    return [w for w in windows
            if w.pid in pids and w.layer == 0 and w.alpha > 0
            and w.width >= MIN_SIZE and w.height >= MIN_SIZE]


def cache_dir() -> str:
    return os.path.join(os.path.expanduser("~/Library/Caches"), "ferrum-bench")


def helper_path() -> str:
    digest = hashlib.sha256(SWIFT_SOURCE.encode()).hexdigest()[:12]
    return os.path.join(cache_dir(), "winlist-" + digest)


def build_helper() -> Optional[str]:
    """Compile the helper if needed; returns its path or None."""
    exe = helper_path()
    if os.access(exe, os.X_OK):
        return exe
    os.makedirs(cache_dir(), exist_ok=True)
    src = exe + ".swift"
    with open(src, "w") as f:
        f.write(SWIFT_SOURCE)
    try:
        res = subprocess.run(["swiftc", "-O", "-o", exe, src],
                             capture_output=True, text=True, timeout=300, check=False)
    except (OSError, subprocess.TimeoutExpired):
        return None
    return exe if res.returncode == 0 and os.access(exe, os.X_OK) else None


class WindowProbe:
    """`windows_of(pids)` -> pids that own a qualifying window right now."""

    def __init__(self, helper: Optional[str]) -> None:
        self.helper = helper
        self.method = "CGWindowListCopyWindowInfo (compiled Swift helper)" if helper \
            else "System Events via osascript (Accessibility)"

    def windows_of(self, pids: Set[int]) -> Set[int]:
        if not pids:
            return set()
        if self.helper:
            res = subprocess.run([self.helper], capture_output=True, text=True, check=False)
            return {w.pid for w in app_windows(parse_window_list(res.stdout), pids)}
        return self._osascript(pids)

    @staticmethod
    def _osascript(pids: Set[int]) -> Set[int]:
        found = set()
        for pid in pids:
            script = ('tell application "System Events" to count (windows of '
                      f'(first process whose unix id is {pid}))')
            res = subprocess.run(["osascript", "-e", script], capture_output=True,
                                 text=True, check=False)
            try:
                if int(res.stdout.strip() or "0") > 0:
                    found.add(pid)
            except ValueError:
                pass
        return found
