"""What to launch: a catalog.json id, an app name, a .app bundle or a binary."""

from __future__ import annotations

import json
import os
import plistlib
import re
from typing import List, NamedTuple, Optional

REPO = os.path.abspath(os.path.join(os.path.dirname(__file__), "..", "..", ".."))
CATALOG = os.path.join(REPO, "catalog.json")

# Where installed apps live. The Ferrum launcher installs into ~/Applications/Ferrum.
APP_DIRS = [
    "~/Applications/Ferrum", "/Applications/Ferrum",
    "/Applications", "~/Applications", "/Applications/Utilities",
]


class Target(NamedTuple):
    label: str  # column title in the report, e.g. "FerrumIDE" or "Visual Studio Code"
    kind: str  # "bundle" or "binary"
    path: str  # the .app or the executable
    executable: str  # what actually runs
    bundle_id: Optional[str]
    version: Optional[str]
    catalog_id: Optional[str]

    @property
    def prefixes(self) -> List[str]:
        """Executables under these paths belong to the app."""
        return [self.path]

    @property
    def slug(self) -> str:
        return re.sub(r"[^a-z0-9]+", "-", self.label.lower()).strip("-") or "app"


def load_catalog(path: str = CATALOG) -> List[dict]:
    try:
        with open(path) as f:
            return json.load(f).get("apps", [])
    except OSError:
        return []


def catalog_entry(name: str, apps: List[dict]) -> Optional[dict]:
    """Match a catalog id ("editor"), name ("FerrumIDE"), bundle or binary
    name, or a former name, case-insensitively."""
    key = name.lower()
    for app in apps:
        names = [app.get("id"), app.get("name"), app.get("bundle_name"), app.get("binary")]
        names += app.get("former_names") or []
        if key in {n.lower() for n in names if n}:
            return app
    return None


def bundle_info(app_path: str) -> dict:
    with open(os.path.join(app_path, "Contents", "Info.plist"), "rb") as f:
        return plistlib.load(f)


def from_path(path: str, label: Optional[str] = None,
              catalog_id: Optional[str] = None) -> Target:
    path = os.path.abspath(os.path.expanduser(path)).rstrip("/")
    if path.endswith(".app") and os.path.isdir(path):
        info = bundle_info(path)
        exe = os.path.join(path, "Contents", "MacOS", info.get("CFBundleExecutable", ""))
        name = label or os.path.basename(path)[:-4]
        return Target(name, "bundle", path, exe, info.get("CFBundleIdentifier"),
                      info.get("CFBundleShortVersionString"), catalog_id)
    if os.path.isfile(path) and os.access(path, os.X_OK):
        return Target(label or os.path.basename(path), "binary", path, path,
                      None, None, catalog_id)
    raise LookupError(f"not an app bundle or executable: {path}")


# Short names for competitors, so `bench.py run vscode` works.
ALIASES = {
    "vscode": "Visual Studio Code", "code": "Visual Studio Code", "iterm": "iTerm",
    "iterm2": "iTerm", "gitkraken": "GitKraken", "fork": "Fork", "tableplus": "TablePlus",
    "dbeaver": "DBeaver", "warp": "Warp", "ghostty": "Ghostty", "zed": "Zed",
    "postman": "Postman", "insomnia": "Insomnia", "rscode": "RSCode",
}


def find_bundle(name: str, dirs: List[str] = APP_DIRS) -> Optional[str]:
    """<name>.app in `dirs`, matched case-insensitively."""
    want = ALIASES.get(name.lower(), name).lower() + ".app"
    for d in dirs:
        d = os.path.expanduser(d)
        try:
            entries = os.listdir(d)
        except OSError:
            continue
        for entry in sorted(entries):
            if entry.lower() == want and os.path.isdir(os.path.join(d, entry)):
                return os.path.join(d, entry)
    return None


def resolve(arg: str, label: Optional[str] = None, apps: Optional[List[dict]] = None,
            dirs: List[str] = APP_DIRS, repo: str = REPO) -> Target:
    """Resolve the `app` argument of `bench.py run`.

    1. A path (contains "/" or ends in .app): a bundle or an executable.
    2. A Ferrum catalog id or name: the installed bundle, else
       target/release/<binary> of this repository. (Checked before plain
       file names, since `editor` is also a folder of this repository.)
    3. An executable file in the current folder.
    4. Any other app name: <name>.app in /Applications and friends.
    """
    if os.sep in arg or arg.endswith(".app"):
        return from_path(arg, label)
    apps = load_catalog() if apps is None else apps
    entry = catalog_entry(arg, apps)
    if entry:
        bundle = find_bundle(entry.get("bundle_name") or entry["name"], dirs)
        if bundle:
            return from_path(bundle, label or entry["name"], entry["id"])
        built = os.path.join(repo, "target", "release", entry["binary"])
        if os.access(built, os.X_OK):
            return from_path(built, label or entry["name"], entry["id"])
        raise LookupError(f"{entry['name']} is not installed and "
                          f"target/release/{entry['binary']} is not built")
    if os.path.isfile(arg):
        return from_path(arg, label)
    bundle = find_bundle(arg, dirs)
    if bundle:
        return from_path(bundle, label)
    raise LookupError(f"unknown app: {arg} (not a path, catalog id or app in {', '.join(dirs)})")


def launch_command(t: Target, open_path: Optional[str], open_with: str) -> List[str]:
    """Bundles go through LaunchServices (`open -F` = fresh, no restored
    windows), as a user would start them; bare binaries are executed."""
    if t.kind == "binary":
        return [t.executable] + ([open_path] if open_path else [])
    cmd = ["open", "-F", "-a", t.path]
    if open_path and open_with == "document":
        cmd.append(open_path)
    elif open_path:
        cmd += ["--args", open_path]
    return cmd


def quit_command(t: Target) -> Optional[List[str]]:
    """AppleScript `quit` for bundles; binaries get SIGTERM instead (None)."""
    if t.kind != "bundle":
        return None
    who = f'application id "{t.bundle_id}"' if t.bundle_id else f'application "{t.path}"'
    return ["osascript", "-e", f"tell {who} to quit"]
