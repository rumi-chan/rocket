#!/bin/bash
set -euo pipefail
cd "$(dirname "$0")/.."
export MACOSX_DEPLOYMENT_TARGET=12.0
export CARGO_TARGET_DIR="$PWD/target"
version=$(cargo metadata --no-deps --format-version 1 | jq -er '.packages[] | select(.name=="rocket") | .version')
mkdir -p "$CARGO_TARGET_DIR"
work=$(mktemp -d "$CARGO_TARGET_DIR/rocket.XXXXXXXX")
app="$work/Rocket.app"
bin="$app/Contents/MacOS/rocket"
icons="$work/Rocket.iconset"
mkdir -p "$icons" "$app/Contents/MacOS" "$app/Contents/Resources"
for arch in aarch64 x86_64; do
    cargo build --locked --release -p rocket --bin rocket --target "$arch-apple-darwin" \
        --message-format=json-render-diagnostics > "$work/build.json"
done
lipo -create target/{aarch64,x86_64}-apple-darwin/release/rocket -output "$bin"
lipo "$bin" -verify_arch arm64 x86_64
out=$(jq -ser '.[] | select(.reason=="build-script-executed" and (.package_id | contains("/rocket#"))) | .out_dir' "$work/build.json" | tail -1)
for size in 16 32 128 256 512; do
    sips -z "$size" "$size" "$out/Rocket-1024.png" --out "$icons/icon_${size}x$size.png"
    double=$((size * 2))
    sips -z "$double" "$double" "$out/Rocket-1024.png" --out "$icons/icon_${size}x$size@2x.png"
done
iconutil -c icns "$icons" -o "$app/Contents/Resources/Rocket.icns"
cp LICENSE SOURCE.txt "$app/Contents/Resources/"
cat > "$app/Contents/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
<key>CFBundleName</key><string>Rocket</string>
<key>CFBundleIdentifier</key><string>io.github.rumi-chan.rocket</string>
<key>CFBundleExecutable</key><string>rocket</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>CFBundleIconFile</key><string>Rocket</string>
<key>CFBundleShortVersionString</key><string>$version</string>
<key>CFBundleVersion</key><string>$version</string>
<key>LSMinimumSystemVersion</key><string>$MACOSX_DEPLOYMENT_TARGET</string>
<key>LSUIElement</key><true/>
<key>NSHighResolutionCapable</key><true/>
</dict></plist>
EOF
plutil -lint "$app/Contents/Info.plist"
codesign --force --sign - "$app"
codesign --verify --strict --all-architectures "$app"
if [[ "${GITHUB_ACTIONS:-}" == true ]]; then
    # Exercise the menu-bar startup on the disposable runner without an account.
    "$bin" &
    pid=$!
    sleep 6
    kill -0 "$pid"
    kill "$pid"
    wait "$pid" || [[ $? == 143 ]]
fi
zip="Rocket-$version-macOS-universal.zip"
ditto -c -k --keepParent "$app" "$work/$zip"
unzip -tq "$work/$zip"
mv "$work/$zip" target/
(cd target && shasum -a 256 "$zip" > "$zip.sha256")
echo "$app"
