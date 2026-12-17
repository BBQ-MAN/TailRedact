#!/usr/bin/env bash
# macOS 앱 번들 만들기: dist/꼬리가림.app (릴리스 빌드, AI 인식 코드 포함, 임시 단색 아이콘, 임시 서명).
# 사용: tools/make_app.sh            → dist/꼬리가림.app
# 아이콘은 임시 단색이다(결정 대기: 실제 아이콘). 서명은 임시(ad-hoc)라 처음 열 때 "우클릭 → 열기"가 필요할 수 있다.
set -euo pipefail
export PATH="/opt/homebrew/opt/rustup/bin:$PATH"
cd "$(dirname "$0")/.."
APP="dist/꼬리가림.app"
VER=$(cargo pkgid -p tailredact-gui | sed 's/.*#//; s/.*@//')
cargo build --release -p tailredact-gui
# 이전에 만든 같은 이름의 번들만 지운다(dist 밖은 건드리지 않음)
[ -d "$APP" ] && rm -r "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp target/release/tailredact-gui "$APP/Contents/MacOS/tailredact-gui"
cp NOTICE LICENSE "$APP/Contents/Resources/"

# 임시 아이콘: 1024x1024 단색(남색) PNG를 순수 파이썬으로 만들고 iconutil로 icns 변환
ICONSET=$(mktemp -d)/tailredact.iconset
mkdir -p "$ICONSET"
python3 - "$ICONSET/icon_512x512@2x.png" <<'PY'
import struct, sys, zlib
n = 1024
row = b"\x00" + bytes([32, 48, 96]) * n          # 필터 0 + RGB
raw = row * n
def chunk(t, d):
    c = struct.pack(">I", len(d)) + t + d
    return c + struct.pack(">I", zlib.crc32(t + d) & 0xFFFFFFFF)
png = b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", n, n, 8, 2, 0, 0, 0)) \
    + chunk(b"IDAT", zlib.compress(raw, 9)) + chunk(b"IEND", b"")
open(sys.argv[1], "wb").write(png)
PY
for s in 16 32 128 256 512; do
  sips -z $s $s "$ICONSET/icon_512x512@2x.png" --out "$ICONSET/icon_${s}x${s}.png" >/dev/null
  sips -z $((s*2)) $((s*2)) "$ICONSET/icon_512x512@2x.png" --out "$ICONSET/icon_${s}x${s}@2x.png" >/dev/null
done
iconutil -c icns "$ICONSET" -o "$APP/Contents/Resources/tailredact.icns"

cat > "$APP/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>CFBundleName</key><string>꼬리가림</string>
  <key>CFBundleDisplayName</key><string>꼬리가림</string>
  <key>CFBundleIdentifier</key><string>io.tailredact.gui</string>
  <key>CFBundleExecutable</key><string>tailredact-gui</string>
  <key>CFBundleIconFile</key><string>tailredact</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>${VER}</string>
  <key>CFBundleVersion</key><string>${VER}</string>
  <key>LSMinimumSystemVersion</key><string>11.0</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>CFBundleDocumentTypes</key><array><dict>
    <key>CFBundleTypeName</key><string>PDF 문서</string>
    <key>CFBundleTypeRole</key><string>Viewer</string>
    <key>LSItemContentTypes</key><array><string>com.adobe.pdf</string></array>
  </dict></array>
</dict></plist>
PLIST
codesign --force --deep --sign - "$APP" >/dev/null 2>&1 && echo "임시 서명 완료" || echo "(서명 건너뜀)"
echo "만듦: $APP ($(du -sh "$APP" | cut -f1))"
