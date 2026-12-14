import os
import sys
import unittest

sys.path.insert(0, os.path.join(os.path.dirname(__file__), ".."))

from ferrumbench.stats import MIB, aggregate, derive_metrics, median, ready_time  # noqa: E402


def series(points):
    """points: list of (t, cpu, footprint_mib, rss_mib, procs)."""
    return [{"t": t, "cpu": c, "footprint": f * MIB, "rss": r * MIB, "procs": n}
            for t, c, f, r, n in points]


class MedianTest(unittest.TestCase):
    def test_odd(self):
        self.assertEqual(median([3, 1, 2]), 2)

    def test_even_averages_middle_pair(self):
        self.assertEqual(median([4, 1, 3, 2]), 2.5)

    def test_ignores_none(self):
        self.assertEqual(median([None, 5, None, 1, 3]), 3)

    def test_empty_and_all_none(self):
        self.assertIsNone(median([]))
        self.assertIsNone(median([None, None]))

    def test_single(self):
        self.assertEqual(median([0.42]), 0.42)


class ReadyTest(unittest.TestCase):
    def test_settles_after_busy_start(self):
        # Busy (1 core) until t=2, then flat. Window at 0.5.
        s = [{"t": t / 10, "cpu": min(t / 10, 2.0)} for t in range(0, 60)]
        self.assertAlmostEqual(ready_time(s, 0.5, 5.0, 1.0), 2.0)

    def test_never_before_window(self):
        s = [{"t": t / 10, "cpu": 0.0} for t in range(0, 60)]
        self.assertAlmostEqual(ready_time(s, 1.3, 5.0, 1.0), 1.3)

    def test_none_without_window_or_quiet(self):
        s = [{"t": t / 10, "cpu": t / 10} for t in range(0, 60)]
        self.assertIsNone(ready_time(s, None, 5.0, 1.0))
        self.assertIsNone(ready_time(s, 0.5, 5.0, 1.0))

    def test_needs_full_settle_window(self):
        s = [{"t": 0.0, "cpu": 0.0}, {"t": 0.5, "cpu": 0.0}]
        self.assertIsNone(ready_time(s, 0.0, 5.0, 1.0))


class DeriveTest(unittest.TestCase):
    def test_all_metrics(self):
        pts = [(0.0, 0.0, 10, 20, 1), (0.5, 0.5, 80, 120, 3), (1.0, 1.0, 100, 150, 4)]
        # quiet from 1.0 on, 1 % of a core from 60 to 90
        for t in range(2, 60):
            pts.append((float(t), 1.0, 90, 140, 4))
        for t in range(60, 91):
            pts.append((float(t), 1.0 + 0.01 * (t - 60), 70, 130, 4))
        m = derive_metrics(series(pts), window_s=0.5, quit_s=0.3, end_s=90, idle_from_s=60,
                           settle_pct=5, settle_window_s=1.0)
        self.assertEqual(m["window_s"], 0.5)
        self.assertEqual(m["ready_s"], 1.0)
        self.assertAlmostEqual(m["cpu_to_ready_s"], 1.0)
        self.assertAlmostEqual(m["peak_footprint_mib"], 100)
        self.assertAlmostEqual(m["peak_rss_mib"], 150)
        self.assertAlmostEqual(m["end_footprint_mib"], 70)
        self.assertAlmostEqual(m["end_rss_mib"], 130)
        self.assertAlmostEqual(m["idle_cpu_pct"], 1.0)
        self.assertEqual(m["quit_s"], 0.3)
        self.assertEqual(m["max_processes"], 4)

    def test_short_run_has_no_end_figures(self):
        m = derive_metrics(series([(0.0, 0.0, 1, 1, 1), (1.0, 0.1, 2, 2, 1)]), None, None,
                           end_s=90, idle_from_s=60, settle_pct=5, settle_window_s=1)
        self.assertIsNone(m["ready_s"])
        self.assertIsNone(m["end_footprint_mib"])
        self.assertIsNone(m["idle_cpu_pct"])
        self.assertAlmostEqual(m["peak_footprint_mib"], 2)


class AggregateTest(unittest.TestCase):
    def test_median_min_max_and_raw_samples(self):
        runs = [{"window_s": 0.3, "quit_s": None}, {"window_s": 0.1, "quit_s": 0.2},
                {"window_s": 0.2, "quit_s": 0.4}]
        agg = aggregate(runs)
        self.assertEqual(agg["window_s"]["median"], 0.2)
        self.assertEqual(agg["window_s"]["min"], 0.1)
        self.assertEqual(agg["window_s"]["max"], 0.3)
        self.assertEqual(agg["window_s"]["samples"], [0.3, 0.1, 0.2])
        self.assertAlmostEqual(agg["quit_s"]["median"], 0.3)
        self.assertEqual(agg["quit_s"]["n"], 2)
        self.assertIsNone(agg["ready_s"]["median"])


if __name__ == "__main__":
    unittest.main()
