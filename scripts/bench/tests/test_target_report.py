"""App resolution, launch/quit commands, the markdown report and --dry-run."""

import contextlib
import io
import os
import plistlib
import stat
import sys
import tempfile
import unittest

HERE = os.path.dirname(__file__)
sys.path.insert(0, os.path.join(HERE, ".."))

import bench  # noqa: E402
from ferrumbench import report as R  # noqa: E402
from ferrumbench import target as T  # noqa: E402
from ferrumbench.stats import aggregate  # noqa: E402

CATALOG = [
    {"id": "editor", "name": "FerrumIDE", "binary": "ferrumeditor", "bundle_name": "FerrumIDE",
     "former_names": ["Ferrum Editor"]},
    {"id": "term", "name": "FerrumTerm", "binary": "ferrumterm", "bundle_name": "FerrumTerm"},
]


def make_bundle(root, name, bundle_id, exe="main", version="1.2.3"):
    app = os.path.join(root, name + ".app")
    os.makedirs(os.path.join(app, "Contents", "MacOS"))
    with open(os.path.join(app, "Contents", "Info.plist"), "wb") as f:
        plistlib.dump({"CFBundleIdentifier": bundle_id, "CFBundleExecutable": exe,
                       "CFBundleShortVersionString": version}, f)
    path = os.path.join(app, "Contents", "MacOS", exe)
    with open(path, "w") as f:
        f.write("#!/bin/sh\nexit 1\n")  # never run by these tests
    os.chmod(path, os.stat(path).st_mode | stat.S_IEXEC)
    return app


class TargetTest(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.dir = self.tmp.name
        self.ide = make_bundle(self.dir, "FerrumIDE", "dev.ferrum.editor", "ferrumeditor")
        self.vsc = make_bundle(self.dir, "Visual Studio Code", "com.microsoft.VSCode", "Electron")

    def tearDown(self):
        self.tmp.cleanup()

    def test_catalog_entry(self):
        self.assertEqual(T.catalog_entry("editor", CATALOG)["id"], "editor")
        self.assertEqual(T.catalog_entry("ferrumide", CATALOG)["id"], "editor")
        self.assertEqual(T.catalog_entry("Ferrum Editor", CATALOG)["id"], "editor")
        self.assertEqual(T.catalog_entry("ferrumterm", CATALOG)["id"], "term")
        self.assertIsNone(T.catalog_entry("zed", CATALOG))

    def test_resolve_catalog_id_to_installed_bundle(self):
        t = T.resolve("editor", apps=CATALOG, dirs=[self.dir], repo=self.dir)
        self.assertEqual((t.label, t.kind, t.catalog_id), ("FerrumIDE", "bundle", "editor"))
        self.assertEqual(t.bundle_id, "dev.ferrum.editor")
        self.assertEqual(t.version, "1.2.3")
        self.assertTrue(t.executable.endswith("Contents/MacOS/ferrumeditor"))

    def test_resolve_catalog_id_falls_back_to_target_release(self):
        os.makedirs(os.path.join(self.dir, "target", "release"))
        exe = os.path.join(self.dir, "target", "release", "ferrumterm")
        with open(exe, "w") as f:
            f.write("")
        os.chmod(exe, 0o755)
        t = T.resolve("term", apps=CATALOG, dirs=[self.dir], repo=self.dir)
        self.assertEqual((t.kind, t.path, t.label), ("binary", exe, "FerrumTerm"))

    def test_resolve_alias_path_and_unknown(self):
        t = T.resolve("vscode", apps=CATALOG, dirs=[self.dir])
        self.assertEqual((t.label, t.slug), ("Visual Studio Code", "visual-studio-code"))
        self.assertEqual(T.resolve(self.vsc + "/", apps=CATALOG).path, self.vsc)
        with self.assertRaises(LookupError):
            T.resolve("NoSuchApp", apps=CATALOG, dirs=[self.dir])
        with self.assertRaises(LookupError):
            T.resolve("term", apps=CATALOG, dirs=[self.dir], repo=self.dir)

    def test_commands(self):
        t = T.from_path(self.vsc)
        self.assertEqual(T.launch_command(t, "/src/x", "args"),
                         ["open", "-F", "-a", self.vsc, "--args", "/src/x"])
        self.assertEqual(T.launch_command(t, "/src/x", "document"),
                         ["open", "-F", "-a", self.vsc, "/src/x"])
        self.assertEqual(T.launch_command(t, None, "args"), ["open", "-F", "-a", self.vsc])
        self.assertEqual(T.quit_command(t),
                         ["osascript", "-e", 'tell application id "com.microsoft.VSCode" to quit'])
        b = T.from_path(t.executable, label="vsc-bin")
        self.assertEqual(T.launch_command(b, "/src/x", "args"), [t.executable, "/src/x"])
        self.assertIsNone(T.quit_command(b))

    def test_dry_run_launches_nothing(self):
        out = io.StringIO()
        with contextlib.redirect_stdout(out):
            rc = bench.main(["run", self.vsc, self.dir, "--runs", "3", "--dry-run",
                             "--out-dir", os.path.join(self.dir, "results")])
        self.assertEqual(rc, 0)
        text = out.getvalue()
        self.assertIn("Dry run: nothing launched.", text)
        self.assertIn("--args", text)
        self.assertIn("com.microsoft.VSCode", text)
        self.assertFalse(os.path.exists(os.path.join(self.dir, "results")))


def fake_result(label, window, footprint):
    runs = [{"window_s": w, "ready_s": w + 0.5, "peak_footprint_mib": footprint,
             "peak_rss_mib": footprint * 1.5, "end_footprint_mib": footprint * 0.8,
             "end_rss_mib": footprint, "cpu_to_ready_s": 0.4, "idle_cpu_pct": 0.1,
             "quit_s": 0.12, "max_processes": 3} for w in window]
    return {
        "date": "2026-12-14",
        "app": {"label": label, "kind": "bundle", "path": f"/Applications/{label}.app",
                "version": "1.0"},
        "settings": {"runs": len(runs), "end_s": 90.0, "idle_from_s": 60.0, "interval_s": 0.1,
                     "settle_pct": 5.0, "settle_window_s": 1.0, "cooldown_s": 5.0,
                     "open_path": "/src/repo"},
        "method": {"launch_command": ["open", "-F", "-a", f"/Applications/{label}.app"],
                   "window_probe": "CGWindowListCopyWindowInfo"},
        "machine": {"model": "Mac16,1", "cpu": "Apple M4", "cores": "10", "memory_gib": 16,
                    "macos": "26.3", "power": "AC Power"},
        "runs": [{"metrics": m, "footprint_tool_at_end": {"total": 50 * 2**20},
                  "ps_rss_at_end": 60 * 2**20} for m in runs],
        "summary": aggregate(runs),
    }


class ReportTest(unittest.TestCase):
    def test_fmt(self):
        self.assertEqual(R.fmt(None, "s"), "–")
        self.assertEqual(R.fmt(0.4321, "s"), "0.43 s")
        self.assertEqual(R.fmt(12.34, "s"), "12.3 s")
        self.assertEqual(R.fmt(1234.4, "mib"), "1,234 MB")
        self.assertEqual(R.fmt(0.25, "pct"), "0.2 %")
        self.assertEqual(R.fmt(7, "n"), "7")

    def test_side_by_side(self):
        a = fake_result("FerrumIDE", [0.2, 0.3, 0.25], 80)
        b = fake_result("Visual Studio Code", [1.1, 0.9, 1.0], 700)
        table = R.comparison_table([a, b])
        lines = table.splitlines()
        self.assertEqual(lines[0], "| Metric (median, lower is better) | FerrumIDE 1.0 | "
                                   "Visual Studio Code 1.0 |")
        self.assertIn("| Window shown | 0.25 s | 1.00 s |", table)
        self.assertIn("| Peak memory (phys_footprint, all processes) | 80 MB | 700 MB |", table)
        self.assertIn("| Memory at 90 s (phys_footprint) | 64 MB | 560 MB |", table)
        self.assertIn("| Idle CPU, 60-90 s | 0.1 % | 0.1 % |", table)
        self.assertIn("| Runs | 3 | 3 |", table)

    def test_markdown_has_method_machine_and_raw_samples(self):
        md = R.markdown([fake_result("FerrumIDE", [0.2, 0.3], 80)], "T")
        self.assertTrue(md.startswith("# T\n"))
        for part in ("## Machine", "Apple M4", "## Method", "## Raw samples",
                     "| Run 1 | Run 2 | Median |", "**0.25 s**", "footprint(1) 50 MB"):
            self.assertIn(part, md)


if __name__ == "__main__":
    unittest.main()
