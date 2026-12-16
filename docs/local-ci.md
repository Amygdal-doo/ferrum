# Local CI: Ferrum

```bash
scripts/ci-local.sh                 # secret scan, fmt, cargo lint, tests, licences
scripts/ci-pr.sh 1
scripts/release.sh api 0.2.0 -m "notes"; scripts/build-linux.sh arm64 out api:0.2.0; scripts/release-local.sh out api:0.2.0
```

**Must pass:** secret scan, `cargo fmt --check`, `cargo lint`, `cargo test --workspace`,
`scripts/check-licenses.sh`. Releases are built and published from the Mac
(`release-local.sh`); Windows builds need a Windows machine.

## Rule

GitHub Actions are off for this repo (AMY-260, Klis 16. 12. 2026). There is no
"CI green" on GitHub any more. A pull request may be merged only when the
**local check is green** and its output is on the PR:

```bash
scripts/ci-pr.sh <pr-number>   # checks the PR head in a temp clone, comments GREEN/RED on the PR
```

or, for your own branch, `scripts/ci-local.sh` and paste the last lines into the
task comment ("local `ci-local` green").

## Requirements

- macOS with node (see `.nvmrc` / package.json), `gh` logged in.
- Docker only through Colima (`DOCKER_HOST=unix:///Users/<you>/.colima/default/docker.sock`,
  the scripts set it). Never Docker Desktop. Ports are bound to 127.0.0.1 only.
- `scripts/ci-local.sh` refuses to install when package.json has an install hook it
  does not expect (AMY-261: some org repos carried a malicious `preinstall`).
