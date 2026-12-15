# Per-app metadata shared by the packaging scripts. Source it, then call
#   ferrum_app <app-id>
# which sets: APP_NAME, APP_FILE_NAME (no spaces), APP_BINARIES, DEB_PACKAGE,
# APP_SUMMARY and APP_WINDOWS (yes/no). Returns 1 for unknown ids.
# Keep in sync with scripts/bundle-macos.sh, scripts/package-windows.ps1,
# launcher/crates/core/src/catalog.rs and catalog.json.

ferrum_app() {
  APP_WINDOWS=yes
  case "$1" in
    api)
      APP_NAME="FerrumAPI"; APP_BINARIES="ferrumapi"; DEB_PACKAGE="ferrumapi"
      APP_SUMMARY="Native HTTP/API client: collections, environments and history" ;;
    git)
      APP_NAME="FerrumGIT"; APP_BINARIES="ferrumgit"; DEB_PACKAGE="ferrumgit"
      APP_SUMMARY="Native Git client with commit graph, staging and diffs" ;;
    data)
      APP_NAME="FerrumData"; APP_BINARIES="ferrumdata"; DEB_PACKAGE="ferrumdata"
      APP_SUMMARY="Local-first database IDE: SQL editor and result grid" ;;
    term)
      APP_NAME="FerrumTerm"; APP_BINARIES="ferrumterm fterm"; DEB_PACKAGE="ferrumterm"
      APP_SUMMARY="GPU terminal with persistent server sessions"
      # The server and client talk over Unix sockets; no Windows build yet.
      APP_WINDOWS=no ;;
    kit)
      APP_NAME="FerrumKit"; APP_BINARIES="ferrumkit"; DEB_PACKAGE="ferrumkit"
      APP_SUMMARY="Developer utilities: JSON, Base64, JWT, regex, hashes and more" ;;
    dock)
      APP_NAME="FerrumContainers"; APP_BINARIES="ferrumdock ferrumdock-cli"; DEB_PACKAGE="ferrumdock"
      APP_SUMMARY="Native container manager for Docker-compatible engines" ;;
    editor)
      APP_NAME="FerrumIDE"; APP_BINARIES="ferrumeditor"; DEB_PACKAGE="ferrum-editor"
      APP_SUMMARY="Lightweight, hackable text editor: tree view, tabs, command palette" ;;
    vibe)
      APP_NAME="FerrumEngineer"; APP_BINARIES="ferrumvibe"; DEB_PACKAGE="ferrumvibe"
      APP_SUMMARY="FerrumChat, FerrumGIT and FerrumTerm side by side for agentic engineering"
      # Embeds FerrumTerm, whose server uses Unix sockets; no Windows build yet.
      APP_WINDOWS=no ;;
    system)
      APP_NAME="FerrumSystem"; APP_BINARIES="ferrumsystem"; DEB_PACKAGE="ferrum-system"
      APP_SUMMARY="System architecture diagrams: layers, clouds, data, flows and live pods" ;;
    ports)
      APP_NAME="FerrumPorts"; APP_BINARIES="ferrumports"; DEB_PACKAGE="ferrumports"
      APP_SUMMARY="Listening ports and the processes behind them" ;;
    env)
      APP_NAME="FerrumVariables"; APP_BINARIES="ferrumenv fenv"; DEB_PACKAGE="ferrumenv"
      APP_SUMMARY="Password-locked vault for project environment variables" ;;
    launcher)
      APP_NAME="FerrumLauncher"; APP_BINARIES="ferrum-launcher"; DEB_PACKAGE="ferrum-launcher"
      APP_SUMMARY="Installs, updates and rolls back the Ferrum apps" ;;
    *) return 1 ;;
  esac
  APP_FILE_NAME="${APP_NAME// /}"
}

# FerrumIDE's ferrum-remote-server builds, made once per release with
# scripts/build-remote-server.sh <dir>. They ship where
# editor/crates/remote/src/binaries.rs looks for them: next to `ferrumeditor`
# (the archives' root, /opt/ferrum/editor), and in the .app's
# Contents/Resources/remote-server.
FERRUM_REMOTE_SERVERS="ferrum-remote-server-x86_64-unknown-linux-musl
ferrum-remote-server-aarch64-unknown-linux-musl
ferrum-remote-server-x86_64-apple-darwin
ferrum-remote-server-aarch64-apple-darwin"

# ferrum_remote_servers <app-id> [dest-dir]: copies the server builds from
# $REMOTE_SERVER_DIR into dest-dir (only checks them without one). Does
# nothing for apps other than FerrumIDE. Without REMOTE_SERVER_DIR it warns
# and skips (a development package), or fails when REMOTE_SERVER_REQUIRED=1
# (releases). Fails when a build is missing.
ferrum_remote_servers() {
  [ "$1" = editor ] || return 0
  if [ -z "${REMOTE_SERVER_DIR:-}" ]; then
    if [ "${REMOTE_SERVER_REQUIRED:-0}" = 1 ]; then
      echo "error: FerrumIDE releases ship ferrum-remote-server: run scripts/build-remote-server.sh <dir> and set REMOTE_SERVER_DIR=<dir>" >&2
      return 1
    fi
    echo "warning: REMOTE_SERVER_DIR is not set; FerrumIDE is packaged without ferrum-remote-server (no Remote SSH / Dev Containers)" >&2
    return 0
  fi
  local server
  for server in $FERRUM_REMOTE_SERVERS; do
    if [ ! -f "$REMOTE_SERVER_DIR/$server" ]; then
      echo "error: $REMOTE_SERVER_DIR/$server not found (scripts/build-remote-server.sh)" >&2
      return 1
    fi
    [ -z "${2:-}" ] || install -m 755 "$REMOTE_SERVER_DIR/$server" "$2/$server"
  done
}
