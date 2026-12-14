"""The sampling loop against a simulated app on a fake clock (nothing launched)."""

import os
import signal
import sys
import unittest

sys.path.insert(0, os.path.join(os.path.dirname(__file__), ".."))

from ferrumbench import procs as P  # noqa: E402
from ferrumbench.measure import Env, Settings, run_once  # noqa: E402
from ferrumbench.stats import MIB  # noqa: E402

APP = "/Applications/Fake.app"


class FakeApp:
    """Main process 500 at launch, helper 501 at 0.3 s, a window at 0.8 s.
    One full core until 2 s, then 2 % of a core. Quits 0.4 s after the
    request; the helper ignores quit and must be killed."""

    def __init__(self):
        self.now = 0.0
        self.launched_at = None
        self.quit_at = None
        self.killed = set()
        self.signals = []

    def clock(self):
        return self.now

    def sleep(self, dt):
        self.now += max(dt, 0.001)

    def t(self):
        return self.now - self.launched_at

    def alive(self):
        if self.launched_at is None:
            return {}
        out = {1: P.Proc(1, 0, 0, 0.0, "/sbin/launchd"),
               42: P.Proc(42, 1, 0, 0.0, "/Applications/Other.app/Contents/MacOS/Other")}
        main_gone = self.quit_at is not None and self.now >= self.quit_at + 0.4
        if not main_gone:
            out[500] = P.Proc(500, 1, 0, 0.0, APP + "/Contents/MacOS/Fake")
        if self.t() >= 0.3 and 501 not in self.killed:
            out[501] = P.Proc(501, 1, 0, 0.0, APP + "/Contents/MacOS/Fake Helper")
        return out

    def ps(self):
        if self.launched_at is None:
            return {1: P.Proc(1, 0, 0, 0.0, "/sbin/launchd"),
                    42: P.Proc(42, 1, 0, 0.0, "/Applications/Other.app/Contents/MacOS/Other")}
        return self.alive()

    def usage(self, pid):
        t = self.t()
        cpu = min(t, 2.0) + 0.02 * max(0.0, t - 2.0)
        fp = (100 if 1.0 <= t < 2.0 else 60) * MIB
        return P.Usage(cpu if pid == 500 else 0.0, fp + MIB, fp, fp)

    def windows_of(self, pids):
        return {500} if self.t() >= 0.8 and 500 in pids else set()

    def launch(self):
        self.launched_at = self.now
        return None

    def quit(self, pids):
        self.quit_pids = pids
        self.quit_at = self.now

    def kill(self, pid, sig):
        self.signals.append((pid, sig))
        self.killed.add(pid)

    def env(self):
        return Env(ps=self.ps, ps_check=self.ps, usage=self.usage, windows_of=self.windows_of,
                   launch=self.launch, quit=self.quit, kill=self.kill, clock=self.clock,
                   sleep=self.sleep, footprint=lambda pids: {"total": 1, "processes": {}})


class RunOnceTest(unittest.TestCase):
    def test_simulated_run(self):
        app = FakeApp()
        s = Settings(end_s=10.0, idle_from_s=6.0, interval_s=0.1, settle_pct=5.0,
                     settle_window_s=1.0)
        out = run_once(app.env(), [APP], s)
        m = out["metrics"]
        self.assertAlmostEqual(m["window_s"], 0.8, delta=0.11)
        self.assertAlmostEqual(m["ready_s"], 2.0, delta=0.11)
        self.assertAlmostEqual(m["cpu_to_ready_s"], 2.0, delta=0.11)
        self.assertAlmostEqual(m["peak_footprint_mib"], 200)  # 2 processes x 100
        self.assertAlmostEqual(m["peak_rss_mib"], 202)
        self.assertAlmostEqual(m["end_footprint_mib"], 120)
        self.assertAlmostEqual(m["idle_cpu_pct"], 2.0, delta=0.11)
        self.assertAlmostEqual(m["quit_s"], 0.4, delta=0.11)
        self.assertEqual(m["max_processes"], 2)
        self.assertEqual(app.quit_pids, {500})  # the window owner
        self.assertFalse(out["killed"])
        self.assertEqual(out["lingering_after_quit"], ["Fake Helper"])
        self.assertEqual(app.signals, [(501, signal.SIGTERM)])  # never pid 42
        self.assertEqual(out["process_names"], ["Fake", "Fake Helper"])


if __name__ == "__main__":
    unittest.main()
