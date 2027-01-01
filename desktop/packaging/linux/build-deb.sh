#!/usr/bin/env bash
# Builds the Linux .deb package for Hermes Lite using only standard Debian/Ubuntu tools.
#
# Usage:
#   desktop/packaging/linux/build-deb.sh --version 0.10.1-trial --bin target/release/hermes-desktop --out out.deb
#
# Saved sign-in and settings (~/.config/hermes-lite) are not part of the package and stay after removal.
# The package configures the signed APT repository so apt and the OS software updater can update it.
set -euo pipefail
umask 022

script_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
version=""
bin_path=""
out_path=""
arch="amd64"
icon_ico="$script_dir/../../assets/icon.ico"
desktop_file="$script_dir/io.github.medaka0213.hermes.lite.desktop"
keyring_file="$script_dir/hermes-desktop-archive-keyring.gpg"
apt_repo_url="https://medaka0213.github.io/hermes-android/apt"

while [[ $# -gt 0 ]]; do
  case "$1" in
    --version) version="$2"; shift 2 ;;
    --bin) bin_path="$2"; shift 2 ;;
    --out) out_path="$2"; shift 2 ;;
    --arch) arch="$2"; shift 2 ;;
    --icon) icon_ico="$2"; shift 2 ;;
    --desktop) desktop_file="$2"; shift 2 ;;
    --keyring) keyring_file="$2"; shift 2 ;;
    *)
      echo "Unknown option: $1" >&2
      exit 2
      ;;
  esac
done

if [[ -z "$version" || -z "$bin_path" || -z "$out_path" ]]; then
  echo "Usage: $0 --version VERSION --bin PATH --out PATH [--arch amd64]" >&2
  exit 2
fi
for req in "$bin_path" "$icon_ico" "$desktop_file" "$keyring_file"; do
  if [[ ! -f "$req" ]]; then
    echo "Required file not found: $req" >&2
    exit 1
  fi
done

# In Debian version ordering, ~ sorts before a final release (0.10.1~trial < 0.10.1).
deb_version="$(printf '%s' "$version" | sed -E 's/-trial/~trial/')"
if [[ ! "$deb_version" =~ ^[0-9][A-Za-z0-9.+:~-]*$ ]]; then
  echo "Invalid Debian version: $deb_version (from $version)" >&2
  exit 1
fi

stage="$(mktemp -d)"
trap 'rm -rf "$stage"' EXIT
chmod 0755 "$stage"

install -d -m 0755 \
  "$stage/DEBIAN" \
  "$stage/etc/apt/sources.list.d" \
  "$stage/usr/bin" \
  "$stage/usr/share/applications"

install -m 0755 "$bin_path" "$stage/usr/bin/hermes-desktop"
install -m 0644 "$desktop_file" "$stage/usr/share/applications/io.github.medaka0213.hermes.lite.desktop"

# Embed the public key inline in deb822 format so removing (without purging) the package never
# leaves a broken Signed-By file reference behind during future `apt update` runs.
python3 - "$keyring_file" "$stage/etc/apt/sources.list.d/hermes-desktop.sources" "$apt_repo_url" "$arch" <<'PY'
import base64
import os
import sys

keyring_path, out_path, repo_url, arch = sys.argv[1:]
with open(keyring_path, "rb") as f:
    raw = f.read()

# Build a strict RFC 4880 ASCII-armored PGP PUBLIC KEY BLOCK (pure stdlib, no gpg needed).
def crc24(data: bytes) -> int:
    crc = 0xB704CE
    for b in data:
        crc ^= b << 16
        for _ in range(8):
            crc <<= 1
            if crc & 0x1000000:
                crc ^= 0x1864CFB
    return crc & 0xFFFFFF

b64 = base64.b64encode(raw).decode("ascii")
lines = [b64[i : i + 64] for i in range(0, len(b64), 64)]
csum = base64.b64encode(crc24(raw).to_bytes(3, "big")).decode("ascii")
armored = ["-----BEGIN PGP PUBLIC KEY BLOCK-----", ""] + lines + [f"={csum}", "-----END PGP PUBLIC KEY BLOCK-----"]

# In deb822 fields, blank lines are encoded as " .".
signed_by = "\n".join(f" {line}" if line else " ." for line in armored)

content = f"""Types: deb
URIs: {repo_url}
Suites: stable
Components: main
Architectures: {arch}
Signed-By:
{signed_by}
"""
with open(out_path, "w", encoding="utf-8", newline="\n") as out:
    out.write(content)
os.chmod(out_path, 0o644)
PY

echo "/etc/apt/sources.list.d/hermes-desktop.sources" > "$stage/DEBIAN/conffiles"
chmod 0644 "$stage/DEBIAN/conffiles"

# Extract standard hicolor PNG sizes directly from desktop/assets/icon.ico so the Linux icon stays
# in sync with Windows without duplicating binary files in the repository.
python3 - "$icon_ico" "$stage/usr/share/icons/hicolor" <<'PY'
import os
import struct
import sys

ico_path, out_root = sys.argv[1], sys.argv[2]
allowed = {16, 24, 32, 48, 64, 128, 256, 512}
png_magic = b"\x89PNG\r\n\x1a\n"

with open(ico_path, "rb") as f:
    data = f.read()

if len(data) < 6:
    raise SystemExit("icon.ico is too short")
count = struct.unpack_from("<H", data, 4)[0]
extracted = 0
for i in range(count):
    entry = 6 + i * 16
    w, h, _colors, _res, _planes, _bpp, size, offset = struct.unpack_from("<BBBBHHII", data, entry)
    w = w or 256
    h = h or 256
    if w != h or w not in allowed:
        continue
    blob = data[offset : offset + size]
    if len(blob) != size or not blob.startswith(png_magic):
        continue
    target_dir = os.path.join(out_root, f"{w}x{h}", "apps")
    os.makedirs(target_dir, exist_ok=True)
    target = os.path.join(target_dir, "hermes-lite.png")
    with open(target, "wb") as out:
        out.write(blob)
    os.chmod(target, 0o644)
    extracted += 1

if extracted == 0:
    raise SystemExit("No standard PNG icons extracted from icon.ico")
PY

installed_size="$(du -sk "$stage/etc" "$stage/usr" | awk '{s+=$1} END {print s}')"

cat > "$stage/DEBIAN/control" <<EOF
Package: hermes-desktop
Version: $deb_version
Section: net
Priority: optional
Architecture: $arch
Installed-Size: $installed_size
Maintainer: medaka0213 <36759068+medaka0213@users.noreply.github.com>
Homepage: https://github.com/medaka0213/hermes-android
Depends: libc6 (>= 2.35), libgcc-s1, libx11-6, libx11-xcb1, libxcursor1, libxi6, libxkbcommon0, libxkbcommon-x11-0, libwayland-client0
Recommends: xdg-utils, libnotify-bin, zenity | kdialog, wl-clipboard | xclip, libglib2.0-bin
Suggests: pulseaudio-utils | alsa-utils | ffmpeg, mpv | ffmpeg
Description: Unofficial lightweight client for Hermes Agent
 Hermes Lite is a native Rust client (iced) that connects directly to a
 Hermes Gateway over WebSocket without Chrome, WebView, or a local relay.
EOF
chmod 0644 "$stage/DEBIAN/control"

mkdir -p "$(dirname "$out_path")"
dpkg-deb --root-owner-group -Zxz --build "$stage" "$out_path" > /dev/null
echo "Built $out_path (Package: hermes-desktop, Version: $deb_version, Arch: $arch)"
