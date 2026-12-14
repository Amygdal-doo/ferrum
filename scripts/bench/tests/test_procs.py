import os
import sys
import unittest

sys.path.insert(0, os.path.join(os.path.dirname(__file__), ".."))

from ferrumbench import procs as P  # noqa: E402
from ferrumbench.windows import Window, app_windows, parse_window_list  # noqa: E402

PS_TEXT = """\
    1     0  17040   0:41.19 /sbin/launchd
  500     1  20480   0:01.50 /Applications/Visual Studio Code.app/Contents/MacOS/Electron
  501   500  10240   0:00.25 /Applications/Visual Studio Code.app/Contents/Frameworks/Code Helper (Renderer).app/Contents/MacOS/Code Helper (Renderer)
  502   501   2048   0:00.01 /bin/zsh
  600     1   4096 1:02:03.45 /Applications/Visual Studio Code.app2/Contents/MacOS/Other
  700     1   1024   0:00.00 /usr/libexec/old
garbage line
"""

FOOTPRINT_TEXT = """\
======================================================================
Code Helper (Renderer) [501]: 64-bit    Footprint: 17924576 B (16384 bytes per page)
======================================================================

Auxiliary data:
    phys_footprint: 17957344 B
    phys_footprint_peak: 17990112 B

======================================================================
Electron [500]: 64-bit    Footprint: 10912176 B (16384 bytes per page)
======================================================================

Auxiliary data:
    phys_footprint: 10944944 B
    phys_footprint_peak: 15761864 B

======================================================================
Summary Footprint: 28787600 B
======================================================================
"""

VSCODE = "/Applications/Visual Studio Code.app"


class PsTest(unittest.TestCase):
    def test_cputime(self):
        self.assertAlmostEqual(P.parse_cputime("0:00.58"), 0.58)
        self.assertAlmostEqual(P.parse_cputime("12:03.10"), 723.1)
        self.assertAlmostEqual(P.parse_cputime("1:02:03.45"), 3723.45)
        self.assertAlmostEqual(P.parse_cputime("2-01:00:00"), 2 * 86400 + 3600)

    def test_parse_keeps_spaces_in_path(self):
        t = P.parse_ps(PS_TEXT)
        self.assertEqual(len(t), 6)
        self.assertTrue(t[501].path.endswith("MacOS/Code Helper (Renderer)"))
        self.assertEqual(t[501].ppid, 500)
        self.assertEqual(t[500].rss, 20480 * 1024)
        self.assertAlmostEqual(t[600].cpu, 3723.45)


class TreeTest(unittest.TestCase):
    def setUp(self):
        self.t = P.parse_ps(PS_TEXT)

    def test_bundle_processes_and_descendants(self):
        tree = P.find_tree(self.t, baseline={1, 700}, prefixes=[VSCODE])
        self.assertEqual(tree, {500, 501, 502})  # not 600: ".app2" is another bundle

    def test_baseline_processes_are_ignored(self):
        tree = P.find_tree(self.t, baseline={1, 500, 700}, prefixes=[VSCODE])
        self.assertEqual(tree, {501, 502})

    def test_root_pid_for_binaries(self):
        tree = P.find_tree(self.t, baseline={1}, prefixes=["/nowhere"], roots=[501])
        self.assertEqual(tree, {501, 502})

    def test_top_level(self):
        self.assertEqual(P.top_level(self.t, {500, 501, 502}), {500})

    def test_in_dir(self):
        self.assertTrue(P.in_dir(VSCODE + "/Contents/MacOS/Electron", [VSCODE]))
        self.assertTrue(P.in_dir("/usr/bin/x", ["/usr/bin/x"]))
        self.assertFalse(P.in_dir(VSCODE + "2/x", [VSCODE]))


class FootprintTest(unittest.TestCase):
    def test_parse(self):
        f = P.parse_footprint(FOOTPRINT_TEXT)
        self.assertEqual(set(f["processes"]), {500, 501})
        self.assertEqual(f["processes"][501]["name"], "Code Helper (Renderer)")
        self.assertEqual(f["processes"][500]["phys_footprint"], 10944944)
        self.assertEqual(f["processes"][500]["phys_footprint_peak"], 15761864)
        self.assertEqual(f["total"], 17957344 + 10944944)
        self.assertEqual(f["summary"], 28787600)

    def test_parse_empty(self):
        f = P.parse_footprint("footprint: Unable to find any processes")
        self.assertEqual(f["processes"], {})
        self.assertEqual(f["total"], 0)
        self.assertIsNone(f["summary"])


class WindowListTest(unittest.TestCase):
    def test_parse_and_filter(self):
        text = "500\t0\t1440\t900\t1.0\n417\t25\t40\t40\t1.0\n501\t0\t1\t1\t1.0\n" \
               "502\t0\t800\t600\t0.0\nbad\tline\n"
        wins = parse_window_list(text)
        self.assertEqual(len(wins), 4)
        self.assertEqual(wins[0], Window(500, 0, 1440, 900, 1.0))
        got = app_windows(wins, {500, 501, 502})
        self.assertEqual([w.pid for w in got], [500])  # 501 too small, 502 invisible

    def test_other_pids_ignored(self):
        self.assertEqual(app_windows(parse_window_list("9\t0\t900\t900\t1\n"), {1}), [])


class LiveSmokeTest(unittest.TestCase):
    """Reads this process's own usage; launches nothing."""

    @unittest.skipUnless(sys.platform == "darwin", "macOS only")
    def test_rusage_and_libproc_on_self(self):
        ru = P.try_rusage()
        self.assertIsNotNone(ru)
        u = ru.get(os.getpid())
        self.assertGreater(u.footprint, 0)
        self.assertGreater(u.resident, 0)
        self.assertGreater(u.cpu, 0)
        self.assertGreaterEqual(u.lifetime_max_footprint, u.footprint)
        table = P.process_table()()
        self.assertIn(os.getpid(), table)
        self.assertEqual(table[os.getpid()].ppid, os.getppid())


if __name__ == "__main__":
    unittest.main()
