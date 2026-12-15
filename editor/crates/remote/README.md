# ferrumeditor-remote

FerrumIDE's `RemoteHost`: files, search, watches, processes and terminals on
another machine, served by `ferrum-remote-server` (`editor/apps/remote-server`)
over SSH, `docker exec` (Dev Containers) or a loopback pipe. See `src/lib.rs`
for the design and `ferrumeditor-remote-proto` for the wire.

## The server builds a release ships

On first connect the editor runs `uname -sm` on the other side, picks the
matching build and uploads it to `~/.ferrum/remote/<version>/` there
(`src/install.rs`). The builds live in one directory (`src/binaries.rs`):
`$FERRUM_REMOTE_SERVER_DIR` when set, else the directory holding the app's
executable, or `Contents/Resources/remote-server` in a macOS `.app`.

| Remote                     | File                                              |
|----------------------------|---------------------------------------------------|
| Linux x86_64               | `ferrum-remote-server-x86_64-unknown-linux-musl`  |
| Linux aarch64              | `ferrum-remote-server-aarch64-unknown-linux-musl` |
| macOS Intel                | `ferrum-remote-server-x86_64-apple-darwin`        |
| macOS Apple Silicon        | `ferrum-remote-server-aarch64-apple-darwin`       |

The Linux builds are static (musl), so they run on any distribution and in
any container, Alpine included. All four are stripped.

Every FerrumIDE release carries all four, whatever platform it is for. In the
`.app` they are not in `Contents/MacOS`: `codesign` signs non-Mach-O files
there through extended attributes, which the release tarballs drop
(`COPYFILE_DISABLE=1`), so the unpacked app would fail its seal.

| Package                         | Where                                   |
|---------------------------------|-----------------------------------------|
| `FerrumIDE.app` (and the .dmg)  | `Contents/Resources/remote-server/`; the macOS builds are signed on their own (hardened runtime, no entitlements), and all four are sealed into the app's signature as resources |
| `editor-<version>-<target>.tar.gz` (macOS, Linux) | the archive root, next to `ferrumeditor` |
| `ferrum-editor_<version>_<arch>.deb` | `/opt/ferrum/editor/` (not on `PATH`) |

They are built once per release, on the release Mac:

```bash
# Linux: in Docker Desktop (amd64 through Rosetta, arm64 natively), with the
# image and cargo volumes of build-linux.sh. macOS: cargo, in target/remote-server.
scripts/build-remote-server.sh dist/remote-server
# or only some: scripts/build-remote-server.sh dist/remote-server x86_64-apple-darwin

export REMOTE_SERVER_DIR=dist/remote-server
scripts/build-linux.sh amd64 dist editor:<version>   # tarball + .deb
scripts/build-linux.sh arm64 dist editor:<version>
scripts/release-local.sh dist editor:<version>       # macOS tarballs, .app, .dmg
```

`release-local.sh` and `build-linux.sh` refuse to build FerrumIDE without
`REMOTE_SERVER_DIR` (or with a build missing from it). `bundle-macos.sh` and
`package-deb.sh` run on their own only warn, so a development package can
leave the servers out; such a build can still reach remote machines of its own
platform through a plain `ferrum-remote-server` next to the app (for example
`cargo build -p ferrumeditor-remote-server` in the same `target/` directory).

To check a Linux build: `docker run --rm -v "$PWD/dist/remote-server:/d:ro"
alpine /d/ferrum-remote-server-x86_64-unknown-linux-musl --version`.
