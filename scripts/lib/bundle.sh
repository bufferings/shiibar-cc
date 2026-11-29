# Single source of truth for the app's names and for assembling and signing
# the app bundle ("Shiibar CC.app" for a release, "Shiibar CC(Dev).app" for a
# development install). Sourced (not executed) by the scripts/dev-*.sh
# scripts and scripts/release/build-release-app.sh so local install,
# dev-reload, and the release build share one bundle layout and one signing
# order.
#
# The .app is a LSUIElement menu bar app whose three Rust helpers
# (shiibar-ccd, shiibar-cc, shiibar-cc-hook) live under Contents/Helpers/
# (DESIGN.md §4.5). Signing has to cover EVERY executable in the bundle, not
# just the main app — for notarization the helpers need the hardened runtime
# too, so callers pass their extra codesign flags and this library applies
# them to every codesign invocation.

# Absolute directory of this library, resolved at source time so the icon
# generator (scripts/generate-app-icon.swift) can be found regardless of the
# caller's working directory.
_BUNDLE_LIB_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"

BUNDLE_ID="cc.shiibar.menubar"

# The release's name: the bundle's CFBundleName / CFBundleDisplayName and,
# with ".app", its file name (the two match, DESIGN.md §4.5 "naming").
DISPLAY_NAME="Shiibar CC"
APP_NAME="$DISPLAY_NAME.app"
# A development install (scripts/dev-install.sh) carries its own name, in the
# file name and in the bundle, so it can be told from the Homebrew cask's
# release in Finder, the Dock, the app switcher and the permission dialogs.
# BUNDLE_ID, the executable names and the signing identifiers are the same
# for both, so the notification permission, the settings and the Login Item
# stay shared with a release.
DEV_DISPLAY_NAME="Shiibar CC(Dev)"
# shellcheck disable=SC2034 # used by the scripts that source this file
DEV_APP_NAME="$DEV_DISPLAY_NAME.app"

# legacy_dev_app_path <app_dir>
#
# Prints the path where a development install made before it had its own
# name lives (<app_dir>/$APP_NAME), or nothing when <app_dir> is
# /Applications: there, that name is the Homebrew cask's app, which the
# development scripts never touch.
legacy_dev_app_path() {
  local app_dir="$1" resolved
  resolved="$(cd "$app_dir" 2>/dev/null && pwd -P || true)"
  if [ "$resolved" = "/Applications" ]; then
    return 0
  fi
  printf '%s\n' "$app_dir/$APP_NAME"
}

# Read the workspace version from the root Cargo.toml's [workspace.package]
# section (the single source of truth for the app version). Scoped to that
# section so it never picks up a dependency's `version = ...`.
read_workspace_version() {
  local cargo_toml="$1"
  awk '
    /^\[workspace\.package\]/ { in_section = 1; next }
    /^\[/ { in_section = 0 }
    in_section && /^version[[:space:]]*=/ {
      gsub(/^version[[:space:]]*=[[:space:]]*"/, "")
      gsub(/".*$/, "")
      print
      exit
    }
  ' "$cargo_toml"
}

# assemble_app_bundle <app_path> <app_bin> <ccd_bin> <cc_bin> <hook_bin> <version> <bundle_version> [display_name]
#
# Builds the whole bundle from scratch: fresh Contents/MacOS + Contents/Helpers,
# the four binaries installed 755, the Info.plist (with the two version fields
# and the name parameterized), and the generated app icon under
# Contents/Resources. display_name goes to CFBundleName and
# CFBundleDisplayName; $DISPLAY_NAME (the release's) when left out.
assemble_app_bundle() {
  local app_path="$1" app_bin="$2" ccd_bin="$3" cc_bin="$4" hook_bin="$5"
  local version="$6" bundle_version="$7" display_name="${8:-$DISPLAY_NAME}"

  rm -rf "$app_path"
  mkdir -p "$app_path/Contents/MacOS" "$app_path/Contents/Helpers"

  install -m 755 "$app_bin" "$app_path/Contents/MacOS/ShiibarCcApp"
  install -m 755 "$ccd_bin" "$app_path/Contents/Helpers/shiibar-ccd"
  install -m 755 "$cc_bin" "$app_path/Contents/Helpers/shiibar-cc"
  install -m 755 "$hook_bin" "$app_path/Contents/Helpers/shiibar-cc-hook"

  cat > "$app_path/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>CFBundleExecutable</key>
	<string>ShiibarCcApp</string>
	<key>CFBundleIdentifier</key>
	<string>$BUNDLE_ID</string>
	<key>CFBundleName</key>
	<string>$display_name</string>
	<key>CFBundleDisplayName</key>
	<string>$display_name</string>
	<key>CFBundleShortVersionString</key>
	<string>$version</string>
	<key>CFBundleVersion</key>
	<string>$bundle_version</string>
	<key>CFBundlePackageType</key>
	<string>APPL</string>
	<key>CFBundleIconFile</key>
	<string>AppIcon</string>
	<key>LSMinimumSystemVersion</key>
	<string>14.0</string>
	<key>LSUIElement</key>
	<true/>
	<key>NSAutoFillRequiresTextContentTypeForOneTimeCodeOnMac</key>
	<true/>
	<key>NSHumanReadableCopyright</key>
	<string>© 2026 Mitsuyuki Shiiba — MIT OR Apache-2.0</string>
</dict>
</plist>
PLIST

  # Generate the icon in a self-contained subshell so its EXIT trap for the
  # temp workdir is local and never clobbers a trap the caller may have set.
  # (DESIGN.md §4.5, docs/tasks/M5.md T10.)
  (
    icon_workdir="$(mktemp -d)"
    trap 'rm -rf "$icon_workdir"' EXIT
    swift "$_BUNDLE_LIB_DIR/../generate-app-icon.swift" "$icon_workdir"
    iconutil -c icns "$icon_workdir/AppIcon.iconset" -o "$icon_workdir/AppIcon.icns"
    mkdir -p "$app_path/Contents/Resources"
    install -m 644 "$icon_workdir/AppIcon.icns" "$app_path/Contents/Resources/AppIcon.icns"
  )
}

# sign_app_bundle <identity> <app_path> [extra codesign flags...]
#
# Signs the three Helpers binaries individually, then the bundle itself last
# (inside-out so the enclosing signature seals the already-signed helpers).
# Any extra flags (e.g. --options runtime --timestamp for notarization) are
# applied to EVERY codesign call, since every executable in the bundle must
# satisfy the same requirements.
sign_app_bundle() {
  local identity="$1" app_path="$2"
  shift 2
  codesign --force --sign "$identity" "$@" "$app_path/Contents/Helpers/shiibar-ccd"
  codesign --force --sign "$identity" "$@" "$app_path/Contents/Helpers/shiibar-cc"
  codesign --force --sign "$identity" "$@" "$app_path/Contents/Helpers/shiibar-cc-hook"
  codesign --force --sign "$identity" "$@" --identifier "$BUNDLE_ID" "$app_path"
}
