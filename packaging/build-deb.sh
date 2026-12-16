#!/bin/sh
set -eu

output_dir=$(realpath -m "$1")
version=$(sed -n 's/^version = "\(.*\)"$/\1/p' Cargo.toml)
arch=$(dpkg --print-architecture)
work_dir=$(mktemp -d)
trap 'rm -rf "$work_dir"' EXIT
mkdir -p "$output_dir"

install -Dm755 target/release/maxshot "$work_dir/pkg/usr/bin/maxshot"
launcher=usr/share/applications/local.maxshot.Maxshot.desktop
install -Dm644 "packaging/${launcher##*/}" "$work_dir/pkg/$launcher"
desktop-file-validate "$work_dir/pkg/$launcher"
strip --strip-unneeded "$work_dir/pkg/usr/bin/maxshot"

cd "$work_dir"
mkdir debian pkg/DEBIAN
cat > debian/control <<'EOF'
Source: maxshot
Section: graphics
Priority: optional
Maintainer: MaxShot maintainers <enstergard@users.noreply.github.com>
Homepage: https://github.com/enstergard/MaxShot

Package: maxshot
Architecture: any
Description: Wayland screenshot editor with multi-monitor selection
 Capture a region across multiple monitors, add arrows or notes, and copy or
 save the result as a PNG.
EOF

shlibs=$(dpkg-shlibdeps -O pkg/usr/bin/maxshot)
installed_size=$(du -sk pkg/usr | cut -f1)
cat > pkg/DEBIAN/control <<EOF
Package: maxshot
Version: $version-1ubuntu26.04
Architecture: $arch
Section: graphics
Priority: optional
Maintainer: MaxShot maintainers <enstergard@users.noreply.github.com>
Homepage: https://github.com/enstergard/MaxShot
Installed-Size: $installed_size
Depends: ${shlibs#shlibs:Depends=}, xdg-desktop-portal, libgtk-4-1 (>= 4.10), pipewire, gstreamer1.0-pipewire, gstreamer1.0-tools, gstreamer1.0-plugins-base, gstreamer1.0-plugins-good
Recommends: xdg-desktop-portal-gnome
Description: Wayland screenshot editor with multi-monitor selection
 Capture a region across multiple monitors, add arrows or notes, and copy or
 save the result as a PNG.
EOF

dpkg-deb --root-owner-group --build pkg "$output_dir/maxshot_${version}-1ubuntu26.04_${arch}.deb"
