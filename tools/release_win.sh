#!/usr/bin/env bash
# Windows x64 릴리스 파일 만들기(Git Bash에서 실행): GUI 단일 exe, CLI zip, SHA256SUMS-windows.txt → dist/release/<버전>/
# 올리기는 하지 않는다. 사용: tools/release_win.sh
set -euo pipefail
cd "$(dirname "$0")/.."
VER=$(cargo pkgid -p tailredact-gui | sed 's/.*#//; s/.*@//')
OUT="dist/release/$VER"
T=x86_64-pc-windows-msvc
BIN="target/$T/release"
HOME_W=$(cygpath -w "$HOME")
# crt-static: C 런타임을 exe에 넣어 VC++ 재배포 패키지(VCRUNTIME140.dll) 없이 실행되게 한다.
# remap: 실행 파일 안에 이 컴퓨터의 폴더 경로가 남지 않게 한다.
export RUSTFLAGS="-C target-feature=+crt-static --remap-path-prefix=$(cygpath -w "$PWD")=tailredact --remap-path-prefix=$HOME_W=home"

cargo build --release --target $T -p tailredact-gui
cargo build --release --target $T -p tailredact --features ner

for f in tailredact-gui tailredact; do
  if grep -aqi 'vcruntime140\|api-ms-win-crt' "$BIN/$f.exe"; then echo "오류: $f.exe가 VC++ 런타임 DLL을 요구한다"; exit 1; fi
  if grep -aqiF -e "$HOME_W" -e "$(cygpath -m "$HOME")" "$BIN/$f.exe"; then echo "오류: $f.exe에 홈 폴더 경로가 남아 있다"; exit 1; fi
done

GUI="TailRedact-$VER-windows-x64.exe"
CLI="tailredact-cli-$VER-windows-x64"
mkdir -p "$OUT/$CLI"
cp "$BIN/tailredact-gui.exe" "$OUT/$GUI"
cp "$BIN/tailredact.exe" README.md LICENSE NOTICE THIRD_PARTY_LICENSES.txt "$OUT/$CLI/"
(
  cd "$OUT"
  powershell.exe -NoProfile -Command "Compress-Archive -Force -Path '$CLI' -DestinationPath '$CLI.zip'"
  rm -r "$CLI"
  sha256sum -t "$GUI" "$CLI.zip" | tee SHA256SUMS-windows.txt
  ls -la
)
