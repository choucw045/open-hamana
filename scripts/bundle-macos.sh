#!/usr/bin/env bash
# Builds "Open Hamana.app" into target/bundle/.
#
# A bare `cargo build` gives an executable that runs from a terminal but cannot be
# double-clicked: macOS needs the Info.plist and the directory layout. Universal when
# both Rust targets are installed, host-only otherwise, so it is useful on a laptop
# as well as on a release runner.
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$root"

version="$(sed -n 's/^version = "\(.*\)"$/\1/p' Cargo.toml | head -1)"
app="target/bundle/Open Hamana.app"
rm -rf "target/bundle"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"

installed="$(rustup target list --installed 2>/dev/null || true)"
bins=()
for target in aarch64-apple-darwin x86_64-apple-darwin; do
  if grep -qx "$target" <<<"$installed"; then
    echo "==> cargo build --release --target $target"
    cargo build --release -p oh-app --target "$target"
    bins+=("target/$target/release/oh-app")
  else
    echo "==> skipping $target (not installed)"
  fi
done
if [ ${#bins[@]} -eq 0 ]; then
  echo "==> cargo build --release (host)"
  cargo build --release -p oh-app
  bins+=("target/release/oh-app")
fi

if [ ${#bins[@]} -gt 1 ]; then
  lipo -create "${bins[@]}" -output "$app/Contents/MacOS/oh-app"
else
  cp "${bins[0]}" "$app/Contents/MacOS/oh-app"
fi
echo "==> $(lipo -archs "$app/Contents/MacOS/oh-app")"

# The icon is optional: without a rasteriser the app still runs, it just wears the
# generic placeholder. Don't fail a build over it.
icon_entry=""
if command -v rsvg-convert >/dev/null 2>&1; then
  set="target/bundle/icon.iconset"
  mkdir -p "$set"
  for px in 16 32 128 256 512; do
    rsvg-convert -w "$px" -h "$px" assets/icon.svg -o "$set/icon_${px}x${px}.png"
    rsvg-convert -w $((px * 2)) -h $((px * 2)) assets/icon.svg -o "$set/icon_${px}x${px}@2x.png"
  done
  iconutil -c icns "$set" -o "$app/Contents/Resources/icon.icns"
  rm -rf "$set"
  icon_entry='
    <key>CFBundleIconFile</key>
    <string>icon</string>'
  echo "==> icon.icns built from assets/icon.svg"
else
  echo "==> no rsvg-convert: shipping without an icon (brew install librsvg)"
fi

cat > "$app/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
  <dict>
    <key>CFBundleName</key>
    <string>Open Hamana</string>
    <key>CFBundleDisplayName</key>
    <string>Open Hamana</string>
    <key>CFBundleExecutable</key>
    <string>oh-app</string>
    <key>CFBundleIdentifier</key>
    <string>io.github.choucw045.open-hamana</string>
    <key>CFBundlePackageType</key>
    <string>APPL</string>
    <key>CFBundleShortVersionString</key>
    <string>$version</string>
    <key>CFBundleVersion</key>
    <string>$version</string>$icon_entry
    <key>LSMinimumSystemVersion</key>
    <string>11.0</string>
    <key>NSHighResolutionCapable</key>
    <true/>
    <key>NSSupportsAutomaticGraphicsSwitching</key>
    <true/>
  </dict>
</plist>
PLIST

# lipo strips the linker's ad-hoc signature, and an unsigned arm64 binary is killed on
# launch rather than merely warned about. Ad-hoc sign again: still not notarised, but
# it runs once Gatekeeper is told to allow it.
codesign --force --sign - --timestamp=none "$app" >/dev/null 2>&1 \
  && echo "==> ad-hoc signed" \
  || echo "==> codesign unavailable; skipped"

echo "==> $app"
