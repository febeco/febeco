#!/usr/bin/env bash
set -euo pipefail
umask 022

fail() {
    printf '%s\n' "$*" >&2
    exit 1
}

version=
out_dir=/tmp/febeco-release
skip_build=false

while (($#)); do
    case "$1" in
        --version|--out-dir)
            [[ $# -ge 2 && -n $2 && $2 != --* ]] || fail "Missing value for $1"
            if [[ $1 == --version ]]; then
                version=$2
            else
                out_dir=$2
            fi
            shift 2
            ;;
        --skip-build) skip_build=true; shift ;;
        -h|--help)
            printf '%s\n' 'Usage: build-linux-release.sh [--version <ver>] [--out-dir <dir>] [--skip-build]'
            exit 0
            ;;
        *) fail "Unknown option: $1" ;;
    esac
done

mkdir -p -- "$out_dir"
out_dir=$(cd -- "$out_dir" && pwd -P)
repo_dir=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd -P)
cd -- "$repo_dir"

if [[ -z $version ]]; then
    version=$(awk -F '"' '
        /^\[workspace\.package\]/ { workspace = 1; next }
        /^\[/ { workspace = 0 }
        workspace && /^[[:space:]]*version[[:space:]]*=/ { print $2; exit }
    ' Cargo.toml)
fi
[[ $version =~ ^[0-9][0-9A-Za-z.+~-]*$ ]] || fail "Invalid release version: $version"
dpkg --validate-version "$version"
[[ $(uname -sm) == 'Linux x86_64' ]] || fail 'Linux x86-64 is required.'

export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$HOME/nvme-builds/cargo-target}"
if ! $skip_build; then
    cargo build --workspace --release --locked
fi

stage=$(mktemp -d /tmp/febeco-linux-release.XXXXXXXX)
trap 'rm -rf -- "$stage"' EXIT
trap 'exit 130' INT
trap 'exit 143' TERM
archive="$stage/archive"
deb="$stage/deb"
dist="$stage/dist"
mkdir -p "$dist"

for binary in febeco febeco-browser; do
    source_binary="$CARGO_TARGET_DIR/release/$binary"
    [[ -f $source_binary && -x $source_binary ]] || fail "Missing release binary: $source_binary"
    install -Dm755 "$source_binary" "$archive/bin/$binary"
    install -Dm755 "$source_binary" "$deb/usr/bin/$binary"
done

mkdir -p "$archive/share/febeco" "$archive/share/applications" "$deb/usr/share/febeco"
cp -R extension "$archive/share/febeco/"
cp -R "$archive/share/febeco/extension" "$deb/usr/share/febeco/"
install -Dm644 site/public/assets/orb_128.png "$archive/share/febeco/febeco.png"
install -Dm644 extension/assets/orb_48.png "$archive/share/febeco/febeco_48.png"
install -Dm644 "$archive/share/febeco/febeco.png" "$deb/usr/share/icons/hicolor/128x128/apps/febeco.png"
install -Dm644 "$archive/share/febeco/febeco_48.png" "$deb/usr/share/icons/hicolor/48x48/apps/febeco.png"

desktop="$archive/share/applications/febeco-browser.desktop"
cat > "$desktop" <<'DESKTOP'
[Desktop Entry]
Type=Application
Name=Febeco Browser
Comment=Febeco Browser — Rust Chrome Runtime, Auto MoE, Dual-Pilot & Action Firewall
Exec=febeco-browser %u
Icon=/usr/share/icons/hicolor/128x128/apps/febeco.png
Terminal=false
StartupNotify=true
StartupWMClass=febeco-browser
Categories=Network;WebBrowser;
MimeType=text/html;text/xml;application/xhtml+xml;x-scheme-handler/http;x-scheme-handler/https;
DESKTOP
install -Dm644 "$desktop" "$deb/usr/share/applications/febeco-browser.desktop"
# Add Path=/usr/share/febeco to the [Desktop Entry] section (the only section).
printf '%s\n' 'Path=/usr/share/febeco' >> "$deb/usr/share/applications/febeco-browser.desktop"

cat > "$archive/install.sh" <<'INSTALL'
#!/usr/bin/env bash
set -euo pipefail

cd -- "$(dirname -- "${BASH_SOURCE[0]}")"
prefix="$HOME/.local"
data_dir="$prefix/share/febeco"
applications_dir="$prefix/share/applications"
binary="$prefix/bin/febeco-browser"

install -Dm755 bin/febeco "$prefix/bin/febeco"
install -Dm755 bin/febeco-browser "$binary"
install -d -m755 "$data_dir" "$applications_dir"
cp -R share/febeco/extension "$data_dir/"
install -Dm644 share/febeco/febeco.png "$data_dir/febeco.png"
install -Dm644 share/febeco/febeco.png "$prefix/share/icons/hicolor/128x128/apps/febeco.png"
install -Dm644 share/febeco/febeco_48.png "$prefix/share/icons/hicolor/48x48/apps/febeco.png"
if [ -f "$data_dir/runtime/chrome" ] && [ ! -f "$data_dir/runtime/febeco-runtime" ]; then
    ln -f "$data_dir/runtime/chrome" "$data_dir/runtime/febeco-runtime" 2>/dev/null || true
fi

escape_desktop_value() {
    local value=$1
    value=${value//\\/\\\\}
    value=${value//$'\n'/\\n}
    value=${value//$'\r'/\\r}
    value=${value//$'\t'/\\t}
    printf '%s' "$value"
}

# Quote the executable for Exec, then escape values for the desktop file.
exec_path=${binary//\\/\\\\}
exec_path=${exec_path//\"/\\\"}
exec_path=${exec_path//\$/\\\$}
exec_path=${exec_path//\`/\\\`}
exec_path=${exec_path//%/%%}
icon_path="$data_dir/febeco.png"
escaped_exec=$(escape_desktop_value "$exec_path")
escaped_icon=$(escape_desktop_value "$icon_path")
escaped_data=$(escape_desktop_value "$data_dir")
cat > "$applications_dir/febeco-browser.desktop" <<EOF
[Desktop Entry]
Type=Application
Name=Febeco Browser
Comment=Febeco Browser — Rust Chrome Runtime, Auto MoE, Dual-Pilot & Action Firewall
Exec="$escaped_exec" %u
Icon=$escaped_icon
Path=$escaped_data
Terminal=false
StartupNotify=true
StartupWMClass=febeco-browser
Categories=Network;WebBrowser;
MimeType=text/html;text/xml;application/xhtml+xml;x-scheme-handler/http;x-scheme-handler/https;
EOF

# One launcher only: drop the separate Pro GPU entry left by 0.8.x installs.
rm -f -- "$applications_dir/febeco-browser-pro.desktop"

update-desktop-database "$applications_dir" 2>/dev/null || true
gtk-update-icon-cache -f -t "$prefix/share/icons/hicolor" 2>/dev/null || true

"$prefix/bin/febeco" --version
INSTALL

cat > "$archive/uninstall.sh" <<'UNINSTALL'
#!/usr/bin/env bash
set -euo pipefail

prefix="$HOME/.local"
rm -f -- "$prefix/bin/febeco" "$prefix/bin/febeco-browser" \
    "$prefix/share/applications/febeco-browser.desktop" \
    "$prefix/share/applications/febeco-browser-pro.desktop" \
    "$prefix/share/icons/hicolor/128x128/apps/febeco.png" \
    "$prefix/share/icons/hicolor/48x48/apps/febeco.png" \
    "$prefix/share/febeco/febeco.png"
rm -rf -- "$prefix/share/febeco/extension"
rmdir -- "$prefix/share/febeco" 2>/dev/null || true
UNINSTALL
chmod 755 "$archive/install.sh" "$archive/uninstall.sh"

mkdir -p "$deb/etc/apparmor.d"
cat > "$deb/etc/apparmor.d/febeco" <<'APPARMOR'
# AppArmor profile for Febeco Browser on Ubuntu 24.04+
# Permits unprivileged user namespaces (userns) for Chromium sandboxing.
abi <abi/4.0>,
include <tunables/global>

profile febeco /{usr/bin/febeco,usr/bin/febeco-browser,usr/share/febeco/runtime/febeco-runtime,usr/share/febeco/runtime/chrome,home/*/.local/share/febeco/runtime/febeco-runtime,home/*/.local/share/febeco/runtime/chrome,root/.local/share/febeco/runtime/febeco-runtime,root/.local/share/febeco/runtime/chrome} flags=(unconfined) {
  userns,

  # Site-specific additions and overrides. See local/README for details.
  include if exists <local/febeco>
}
APPARMOR
chmod 644 "$deb/etc/apparmor.d/febeco"

mkdir -p "$deb/DEBIAN"
cat > "$deb/DEBIAN/control" <<CONTROL
Package: febeco
Version: $version
Architecture: amd64
Maintainer: Febeco <releases@febeco.app>
Description: Febeco Browser (Rust core + Dual-Pilot + Context Vault + Action Firewall)
CONTROL

cat > "$deb/DEBIAN/conffiles" <<'CONFFILES'
/etc/apparmor.d/febeco
CONFFILES
chmod 644 "$deb/DEBIAN/conffiles"

cat > "$deb/DEBIAN/postinst" <<'POSTINST'
#!/bin/sh
set -e

if [ "$1" = "configure" ]; then
    if [ -d /sys/kernel/security/apparmor ] && command -v apparmor_parser >/dev/null 2>&1 && [ -r /etc/apparmor.d/febeco ]; then
        apparmor_parser -r -T -W /etc/apparmor.d/febeco >/dev/null 2>&1 || true
    fi
    if command -v gtk-update-icon-cache >/dev/null 2>&1 && [ -d /usr/share/icons/hicolor ]; then
        gtk-update-icon-cache -f -t /usr/share/icons/hicolor >/dev/null 2>&1 || true
    fi
    if command -v update-desktop-database >/dev/null 2>&1; then
        update-desktop-database /usr/share/applications >/dev/null 2>&1 || true
    fi
fi

exit 0
POSTINST
chmod 755 "$deb/DEBIAN/postinst"

name="febeco-$version-linux-x64"
tar --sort=name --mtime="@${SOURCE_DATE_EPOCH:-0}" --owner=0 --group=0 --numeric-owner \
    -C "$archive" -czf "$dist/$name.tar.gz" bin share install.sh uninstall.sh
SOURCE_DATE_EPOCH="${SOURCE_DATE_EPOCH:-0}" dpkg-deb --build --root-owner-group "$deb" "$dist/$name.deb"
dpkg-deb --info "$dist/$name.deb"
dpkg-deb --contents "$dist/$name.deb"

(
    cd -- "$dist"
    sha256sum "$name.tar.gz" "$name.deb" > SHA256SUMS.txt
)
mv -- "$dist/$name.tar.gz" "$dist/$name.deb" "$dist/SHA256SUMS.txt" "$out_dir/"
(cd -- "$out_dir" && sha256sum -c SHA256SUMS.txt)
