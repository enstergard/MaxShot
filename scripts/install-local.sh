#!/bin/sh
set -eu

cd "$(dirname "$0")/.."

fail() {
    printf 'MaxShot: %s\n' "$*" >&2
    exit 1
}

as_root() {
    if [ "$(id -u)" -eq 0 ]; then
        "$@"
    else
        command -v sudo >/dev/null 2>&1 || fail "sudo is required to install system packages."
        sudo "$@"
    fi
}

install_system_packages() {
    [ -r /etc/os-release ] || fail "Cannot detect the Linux distribution."
    . /etc/os-release
    case "${ID:-}" in
        fedora)
            set -- gcc pkgconf-pkg-config gtk4-devel cairo-devel pango-devel xdg-desktop-portal
            case "$desktop" in
                *gnome*|'') set -- "$@" xdg-desktop-portal-gnome pipewire pipewire-gstreamer gstreamer1 gstreamer1-plugins-base gstreamer1-plugins-good ;;
                *sway*|*hyprland*|*river*|*wayfire*|*labwc*|*niri*) set -- "$@" grim ;;
            esac
            command -v curl >/dev/null 2>&1 || set -- "$@" curl
            missing=''
            for package do
                rpm -q "$package" >/dev/null 2>&1 || missing="$missing $package"
            done
            if [ -n "$missing" ]; then
                # Package names above contain no shell metacharacters or whitespace.
                as_root dnf install -y $missing
            fi
            ;;
        ubuntu)
            set -- build-essential ca-certificates pkg-config libgtk-4-dev libcairo2-dev libpango1.0-dev xdg-desktop-portal
            case "$desktop" in
                *gnome*|'') set -- "$@" xdg-desktop-portal-gnome pipewire gstreamer1.0-pipewire gstreamer1.0-tools gstreamer1.0-plugins-base gstreamer1.0-plugins-good ;;
                *sway*|*hyprland*|*river*|*wayfire*|*labwc*|*niri*) set -- "$@" grim ;;
            esac
            command -v curl >/dev/null 2>&1 || set -- "$@" curl
            missing=''
            for package do
                if [ "$(dpkg-query -W -f='${db:Status-Status}' "$package" 2>/dev/null || true)" != installed ]; then
                    missing="$missing $package"
                fi
            done
            if [ -n "$missing" ]; then
                # Package names above contain no shell metacharacters or whitespace.
                as_root apt-get update
                as_root apt-get install -y --no-install-recommends $missing
            fi
            ;;
        *) fail "Automatic dependency installation supports Fedora and Ubuntu. Install the prerequisites and rerun with --skip-system-deps." ;;
    esac
}

rust_is_supported() {
    rust_info=$("$1" --version 2>/dev/null) || return 1
    rust_version=${rust_info#rustc }
    rust_version=${rust_version%% *}
    [ "$(printf '%s\n' "$min_rust" "$rust_version" | sort -V | head -n 1)" = "$min_rust" ]
}

build_maxshot() {
    cargo_dir="${CARGO_HOME:-$HOME/.cargo}/bin"
    if command -v cargo >/dev/null 2>&1 && rust_is_supported rustc; then
        cargo build --locked --release --target-dir "$PWD/target"
        return
    fi
    if [ -x "$cargo_dir/cargo" ] && rust_is_supported "$cargo_dir/rustc"; then
        PATH="$cargo_dir:$PATH" "$cargo_dir/cargo" build --locked --release --target-dir "$PWD/target"
        return
    fi

    if command -v rustup >/dev/null 2>&1; then
        rustup_bin=$(command -v rustup)
    else
        rustup_bin="$cargo_dir/rustup"
        if [ ! -x "$rustup_bin" ]; then
            printf 'Installing Rust %s or newer for the current user...\n' "$min_rust"
            command -v curl >/dev/null 2>&1 || fail "curl is required to download Rustup."
            rustup_installer=$(mktemp)
            trap 'unlink "$rustup_installer" 2>/dev/null || true' 0
            trap 'exit 130' INT
            trap 'exit 143' TERM
            curl --proto '=https' --tlsv1.2 -fsSL https://sh.rustup.rs -o "$rustup_installer"
            sh "$rustup_installer" -y --profile minimal --default-toolchain none --no-modify-path
        fi
    fi
    "$rustup_bin" toolchain install stable --profile minimal
    "$rustup_bin" run stable cargo build --locked --release --target-dir "$PWD/target"
}

case "${1:-}" in
    '')
        desktop=$(printf '%s' "${XDG_CURRENT_DESKTOP:-}" | tr '[:upper:]' '[:lower:]')
        install_system_packages
        ;;
    --skip-system-deps) ;;
    --help|-h)
        printf 'Usage: %s [--skip-system-deps]\nInstalls MaxShot for the current user.\n' "$0"
        exit 0
        ;;
    *) fail "Unknown option: $1" ;;
esac

command -v pkg-config >/dev/null 2>&1 || fail "pkg-config is required."
pkg-config --atleast-version=4.10 gtk4 || fail "GTK 4.10 or later and its development files are required. On Ubuntu, use 24.04 LTS or later."
pkg-config --exists cairo pangocairo || fail "Cairo and Pango development files are required."
min_rust=$(sed -n 's/^rust-version = "\(.*\)"$/\1/p' Cargo.toml)
[ -n "$min_rust" ] || fail "Cannot determine the minimum Rust version from Cargo.toml."
build_maxshot

app_dir="${XDG_DATA_HOME:-$HOME/.local/share}/applications"
mkdir -p "$HOME/.local/bin" "$app_dir"
install -m 755 target/release/maxshot "$HOME/.local/bin/maxshot"

# Desktop Exec has its own quoting rules, independent of the shell.
escaped=$(printf '%s' "$HOME/.local/bin/maxshot" | sed 's/\\/\\\\\\\\/g; s/["`$]/\\\\&/g; s/%/%%/g')
cat > "$app_dir/local.maxshot.Maxshot.desktop" <<DESKTOP
[Desktop Entry]
Type=Application
Name=MaxShot
Comment=Take and annotate screenshots on Wayland
Comment[ru]=Скриншоты и пометки на Wayland
Exec="$escaped"
Icon=applets-screenshooter
Terminal=false
Categories=GTK;Utility;
Keywords=screenshot;capture;скриншот;
DESKTOP
printf 'MaxShot installed at %s. Open MaxShot from your applications menu.\n' "$HOME/.local/bin/maxshot"
