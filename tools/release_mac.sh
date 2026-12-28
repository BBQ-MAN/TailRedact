#!/usr/bin/env bash
# macOS 릴리스 파일 만들기(Apple Silicon + Intel 공용): GUI zip, CLI tar.gz, SHA256SUMS.txt → dist/release/<버전>/
# 올리기는 하지 않는다. 사용: tools/release_mac.sh
set -euo pipefail
export PATH="/opt/homebrew/opt/rustup/bin:$PATH"
cd "$(dirname "$0")/.."
unset PYTHONPATH
VER=$(cargo pkgid -p tailredact-gui | sed 's/.*#//; s/.*@//')
OUT="dist/release/$VER"
APP="dist/꼬리가림.app"
export MACOSX_DEPLOYMENT_TARGET=11.0
# 실행 파일 안에 이 컴퓨터의 폴더 경로가 남지 않게 한다
export RUSTFLAGS="--remap-path-prefix=$PWD=tailredact --remap-path-prefix=$HOME=home"

rustup target add aarch64-apple-darwin x86_64-apple-darwin >/dev/null 2>&1
for t in aarch64-apple-darwin x86_64-apple-darwin; do
  cargo build --release --target "$t" -p tailredact-gui
  cargo build --release --target "$t" -p tailredact --features ner
done
[ -d "$OUT" ] && rm -r "$OUT"
CLI="$OUT/tailredact-cli-$VER-macOS-universal"
mkdir -p "$CLI"
uni() { lipo -create "target/aarch64-apple-darwin/release/$1" "target/x86_64-apple-darwin/release/$1" -output "$2"; }

tools/make_app.sh                                  # 번들 틀(아이콘·Info.plist)
uni tailredact-gui "$APP/Contents/MacOS/tailredact-gui"
cp THIRD_PARTY_LICENSES.txt "$APP/Contents/Resources/"
codesign --force --deep --sign - "$APP"
codesign --verify --deep --strict "$APP"
ditto -c -k --norsrc --noextattr --keepParent "$APP" "$OUT/TailRedact-$VER-macOS-universal.zip"

uni tailredact "$CLI/tailredact"
codesign --force --sign - "$CLI/tailredact"
cp README.md LICENSE NOTICE THIRD_PARTY_LICENSES.txt "$CLI/"
COPYFILE_DISABLE=1 tar -C "$OUT" -czf "$CLI.tar.gz" "$(basename "$CLI")"
rm -r "$CLI"
(cd "$OUT" && shasum -a 256 *.zip *.tar.gz > SHA256SUMS.txt && cat SHA256SUMS.txt)
if strings -a "$APP/Contents/MacOS/tailredact-gui" | grep -q "$HOME"; then echo "경고: 실행 파일에 홈 폴더 경로가 남아 있다"; exit 1; fi
ls -la "$OUT"
