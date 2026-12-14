#!/usr/bin/env bash
# Wraps a built Ferrum app in a macOS .app bundle:
#   scripts/bundle-macos.sh <app-id> <version> <target> <binary-dir> <out-dir>
#
# <binary-dir> holds the release binaries (e.g. target/<target>/release).
# Produces <out-dir>/<App Name>.app with Contents/MacOS/<binaries>, an
# Info.plist and Contents/Resources/<app-id>.icns when brand/icons has one.
# Signs with the Developer ID identity in FERRUM_SIGN_IDENTITY (hardened
# runtime, secure timestamp, packaging/macos/ferrum.entitlements) when it is
# set, otherwise ad-hoc. Notarize afterwards with scripts/notarize-macos.sh.
# Prints the bundle path on success.
#
# The files and links the app opens (CFBundleDocumentTypes, imported and
# exported type declarations, CFBundleURLTypes) come from
# packaging/macos/associations/<app-id>.plist, generated from the table in
# shared/defaults (`cargo run -p ferrum-defaults --bin ferrum-assoc`).
#
#   scripts/bundle-macos.sh --print-plist <app-id> <version> <target>
# prints the Info.plist only (no binaries needed); the ferrum-defaults
# tests lint it with plutil for every app.
set -euo pipefail

usage() {
  echo "usage: $0 <editor|vibe|system|api|git|data|term|kit|dock|ports|env|launcher> <semver> <target> <binary-dir> <out-dir>" >&2
  echo "       $0 --print-plist <app-id> <semver> <target>" >&2
  exit 2
}

print_only=no
if [ "${1:-}" = "--print-plist" ]; then
  print_only=yes
  shift
  [ $# -eq 3 ] || usage
  set -- "$1" "$2" "$3" "" ""
fi
[ $# -eq 5 ] || usage
app="$1"
version="$2"
target="$3"
binary_dir="$4"
out_dir="$5"

case "$app" in
  api)     name="FerrumAPI";      binaries="ferrumapi" ;;
  git)     name="FerrumGIT";      binaries="ferrumgit" ;;
  data)    name="FerrumData";     binaries="ferrumdata" ;;
  term)    name="FerrumTerm";     binaries="ferrumterm fterm" ;;
  kit)     name="FerrumKit";      binaries="ferrumkit" ;;
  dock)    name="FerrumContainers"; binaries="ferrumdock ferrumdock-cli" ;;
  editor)  name="FerrumIDE";      binaries="ferrumeditor" ;;
  vibe)    name="FerrumEngineer"; binaries="ferrumvibe" ;;
  system)  name="FerrumSystem";   binaries="ferrumsystem" ;;
  ports)   name="FerrumPorts";    binaries="ferrumports" ;;
  env)     name="FerrumVariables"; binaries="ferrumenv fenv" ;;
  launcher) name="FerrumLauncher"; binaries="ferrum-launcher" ;;
  *) echo "error: unknown app id '$app'" >&2; usage ;;
esac

if ! [[ "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.-]+)?(\+[0-9A-Za-z.-]+)?$ ]]; then
  echo "error: '$version' is not a semver version" >&2
  exit 2
fi
case "$target" in
  *-apple-darwin) ;;
  *) echo "error: '$target' is not a macOS target" >&2; exit 2 ;;
esac

# CFBundle*Version must be numeric; prerelease/build parts go in FerrumVersion.
numeric_version="${version%%[-+]*}"
executable="${binaries%% *}"
root="$(cd "$(dirname "$0")/.." && pwd)"
icon="$root/brand/icons/$app.icns"
associations_file="$root/packaging/macos/associations/$app.plist"
associations=""
[ -f "$associations_file" ] && associations="$(cat "$associations_file")"

# write_plist <icon-entry>: the Info.plist on stdout.
write_plist() {
  cat <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleDevelopmentRegion</key>
  <string>en</string>
  <key>CFBundleDisplayName</key>
  <string>$name</string>
  <key>CFBundleName</key>
  <string>$name</string>
  <key>CFBundleExecutable</key>
  <string>$executable</string>
  <key>CFBundleIdentifier</key>
  <string>dev.ferrum.$app</string>
  <key>CFBundleInfoDictionaryVersion</key>
  <string>6.0</string>
  <key>CFBundlePackageType</key>
  <string>APPL</string>
  <key>CFBundleShortVersionString</key>
  <string>$numeric_version</string>
  <key>CFBundleVersion</key>
  <string>$numeric_version</string>
  <key>FerrumVersion</key>
  <string>$version</string>
  <key>FerrumTarget</key>
  <string>$target</string>
$1
$associations
  <key>LSApplicationCategoryType</key>
  <string>public.app-category.developer-tools</string>
  <key>LSMinimumSystemVersion</key>
  <string>10.15.7</string>
  <key>NSHighResolutionCapable</key>
  <true/>
  <key>NSSupportsAutomaticGraphicsSwitching</key>
  <true/>
</dict>
</plist>
PLIST
}

if [ "$print_only" = yes ]; then
  write_plist "  <key>CFBundleIconFile</key>
  <string>$app</string>"
  exit 0
fi

mkdir -p "$out_dir"
bundle="$out_dir/$name.app"
rm -rf "$bundle"
mkdir -p "$bundle/Contents/MacOS" "$bundle/Contents/Resources"

for binary in $binaries; do
  if [ ! -f "$binary_dir/$binary" ]; then
    echo "error: $binary_dir/$binary not found (build it first)" >&2
    exit 1
  fi
  cp "$binary_dir/$binary" "$bundle/Contents/MacOS/$binary"
  chmod 755 "$bundle/Contents/MacOS/$binary"
done

icon_entry=""
if [ -f "$icon" ]; then
  cp "$icon" "$bundle/Contents/Resources/$app.icns"
  icon_entry="  <key>CFBundleIconFile</key>
  <string>$app</string>"
else
  echo "warning: $icon not found; bundling without an icon" >&2
fi

write_plist "$icon_entry" > "$bundle/Contents/Info.plist"

if command -v plutil >/dev/null; then
  plutil -lint -s "$bundle/Contents/Info.plist"
fi

if [ -n "${FERRUM_SIGN_IDENTITY:-}" ]; then
  # Sign the inner executables first; --deep is deprecated for signing.
  # Helpers before the main executable: codesign checks a bundle's main
  # executable against the other binaries next to it, and x86_64 builds
  # (unlike arm64) come out of the linker without even an ad-hoc signature.
  entitlements="$root/packaging/macos/ferrum.entitlements"
  main=${binaries%% *}
  for binary in ${binaries#"$main"} $main; do
    codesign --force --options runtime --timestamp --entitlements "$entitlements" \
      --sign "$FERRUM_SIGN_IDENTITY" --identifier "dev.ferrum.$app.$binary" \
      "$bundle/Contents/MacOS/$binary"
  done
  codesign --force --options runtime --timestamp --entitlements "$entitlements" \
    --sign "$FERRUM_SIGN_IDENTITY" --identifier "dev.ferrum.$app" "$bundle"
  codesign --verify --strict "$bundle"
elif command -v codesign >/dev/null; then
  codesign --force --deep --sign - --identifier "dev.ferrum.$app" "$bundle" 2>/dev/null
fi

echo "$bundle"
