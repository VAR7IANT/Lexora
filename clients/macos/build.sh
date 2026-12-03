#!/usr/bin/env bash
set -euo pipefail

if [[ "$(uname -s)" != Darwin || $# -ne 1 ]]; then
  printf '%s\n' 'Run on macOS with a new build directory path.' >&2
  exit 1
fi
repo="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
mkdir "$1"
root="$(cd "$1" && pwd)"
vendor="$root/vendor"
source_data="$root/source"
prepare="$root/prepare"
bundle="$root/Lexora Alpha.app"
frameworks="$bundle/Contents/Frameworks"
data="$bundle/Contents/Resources/rime"
licenses="$bundle/Contents/Resources/licenses"
mkdir -p "$vendor" "$source_data" "$prepare" "$frameworks" "$data" "$licenses" "$bundle/Contents/MacOS" "$root/release"

fetch() {
  local url digest
  read -r url digest <<< "$(python3 - "$repo/dictionaries/rime/sources.json" "$1" <<'PY'
import json, sys
with open(sys.argv[1], encoding='utf-8') as manifest:
    pin = json.load(manifest)[sys.argv[2]]
print(pin['url'], pin['sha256'])
PY
)"
  curl --fail --silent --show-error --location "$url" -o "$2"
  printf '%s  %s\n' "$digest" "$2" | shasum -a 256 -c -
}
fetch macos "$vendor/rime.tar.bz2"
fetch macosDeps "$vendor/rime-deps.tar.bz2"
fetch openccLicense "$licenses/OpenCC.txt"
fetch luna "$vendor/luna.tar.gz"
fetch essay "$vendor/essay.tar.gz"
fetch rimeLicense "$licenses/librime.txt"
tar -xjf "$vendor/rime.tar.bz2" -C "$vendor"
mkdir -p "$vendor/deps" "$data/opencc"
tar -xjf "$vendor/rime-deps.tar.bz2" -C "$vendor/deps" \
  share/opencc/t2s.json share/opencc/TSCharacters.ocd2 share/opencc/TSPhrases.ocd2
cp "$vendor/deps/share/opencc/"* "$data/opencc/"
for name in luna essay; do
  mkdir "$vendor/$name"
  tar -xzf "$vendor/$name.tar.gz" -C "$vendor/$name" --strip-components 1
  cp "$vendor/$name/LICENSE" "$licenses/$name.txt"
done
cp "$vendor/luna/luna_pinyin.dict.yaml" "$vendor/essay/essay.txt" "$repo/dictionaries/rime/"*.yaml "$source_data/"
cp "$repo/LICENSE-MIT" "$repo/LICENSE-APACHE" "$repo/dictionaries/rime/NOTICE.md" "$licenses/"
cp "$vendor/version-info.txt" "$licenses/Rime-build.txt"
DYLD_LIBRARY_PATH="$vendor/dist/lib" "$vendor/dist/bin/rime_deployer" --build "$prepare" "$source_data" "$data"
test -f "$data/lexora_pinyin.table.bin"

export MACOSX_DEPLOYMENT_TARGET=13.0
export LEXORA_RIME_INCLUDE="$vendor/dist/include" LEXORA_RIME_LIB="$vendor/dist/lib"
export CARGO_TARGET_DIR="$root/target"
rustup toolchain install 1.89.0 --profile minimal
cargo +1.89.0 build --manifest-path "$repo/Cargo.toml" -p lexora-desktop --features native --release --locked
core="$frameworks/liblexora_desktop.dylib"
cp "$CARGO_TARGET_DIR/release/liblexora_desktop.dylib" "$core"
cp -L "$vendor/dist/lib/librime.1.dylib" "$frameworks/librime.1.dylib"
dependency="$(otool -L "$core" | awk '/librime.*dylib/{ print $1; exit }')"
test -n "$dependency"
install_name_tool -change "$dependency" @loader_path/librime.1.dylib "$core"
install_name_tool -id @rpath/liblexora_desktop.dylib "$core"
clang -fobjc-arc -framework Cocoa -framework Carbon -framework InputMethodKit \
      -I "$repo/core/desktop/include" -L "$frameworks" -llexora_desktop \
      -Wl,-rpath,@executable_path/../Frameworks \
      "$repo/clients/macos/src/main.m" -o "$bundle/Contents/MacOS/Lexora"
cp "$repo/clients/macos/Info.plist" "$bundle/Contents/Info.plist"
cp "$repo/clients/macos/Resources/Lexora.icns" "$repo/clients/macos/Resources/menu.pdf" "$bundle/Contents/Resources/"
plutil -lint "$bundle/Contents/Info.plist"
codesign --force --sign - "$frameworks/librime.1.dylib"
codesign --force --sign - "$core"
codesign --force --sign - "$bundle"
codesign --verify --deep --strict "$bundle"
ditto -c -k --sequesterRsrc --keepParent "$bundle" "$root/release/Lexora-0.1.0-alpha.1-macos-$(uname -m).zip"
(
  cd "$vendor"
  ditto -c -k --keepParent "$source_data" "$root/release/Lexora-Rime-Sources.zip"
  zip -q -j "$root/release/Lexora-Rime-Sources.zip" luna.tar.gz essay.tar.gz
  cd "$root/release"
  cp "$repo/clients/macos/README.md" macOS-install.md
  shasum -a 256 ./*.zip ./macOS-install.md > SHA256SUMS.txt
)
