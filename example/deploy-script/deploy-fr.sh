#!/usr/bin/env bash
# Fly Rafter 构建并安装脚本（简单布局，不含 Web UI）
#
# 默认安装到 /opt/fr，主程序、沙箱 helper 和全部插件 cdylib 放在同一目录：
#   /opt/fr/fr
#   /opt/fr/fr-landlock-run
#   /opt/fr/fr-windows-acl-run
#   /opt/fr/libfr_*.so
#
# 用法：
#   ./example/deploy-script/deploy-fr.sh              # 构建 release 并安装
#   ./example/deploy-script/deploy-fr.sh --skip-build # 复用已有 release 产物安装
#
# 可选环境变量：
#   FR_DEST_DIR   安装目录，默认 /opt/fr
#   CARGO_TARGET_DIR  自定义 Cargo 构建目录

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/../.." && pwd)"
DEST_DIR="${FR_DEST_DIR:-/opt/fr}"
TARGET_DIR="${CARGO_TARGET_DIR:-$REPO_ROOT/target}"
RELEASE_DIR="$TARGET_DIR/release"
SKIP_BUILD=0

usage() {
    cat <<'EOF'
Usage: deploy-fr.sh [--skip-build]

Build the Fly Rafter workspace in release mode and install the host binary,
sandbox helper binaries and all plugin cdylibs into one directory.

Environment:
  FR_DEST_DIR        install directory (default: /opt/fr)
  CARGO_TARGET_DIR   Cargo target directory (default: <repo>/target)

Options:
  --skip-build       reuse existing target/release artifacts
  -h, --help         show this help
EOF
}

while [ "$#" -gt 0 ]; do
    case "$1" in
        --skip-build)
            SKIP_BUILD=1
            ;;
        -h|--help)
            usage
            exit 0
            ;;
        *)
            echo "deploy-fr.sh: unknown argument: $1" >&2
            usage >&2
            exit 2
            ;;
    esac
    shift
done

if [ ! -f "$REPO_ROOT/Cargo.toml" ] || [ ! -d "$REPO_ROOT/crates/fr" ]; then
    echo "deploy-fr.sh: cannot locate Fly Rafter repository at $REPO_ROOT" >&2
    exit 1
fi

if [ "$SKIP_BUILD" -eq 0 ]; then
    command -v cargo >/dev/null 2>&1 || {
        echo "deploy-fr.sh: cargo not found in PATH" >&2
        exit 1
    }
    echo "==> Building workspace release artifacts"
    (
        cd "$REPO_ROOT"
        cargo build --workspace --release
    )
fi

BINS=(fr fr-landlock-run fr-windows-acl-run)
for bin in "${BINS[@]}"; do
    if [ ! -x "$RELEASE_DIR/$bin" ]; then
        echo "deploy-fr.sh: missing release artifact: $RELEASE_DIR/$bin" >&2
        echo "  run without --skip-build or run: cargo build --workspace --release" >&2
        exit 1
    fi
done

shopt -s nullglob
PLUGINS=("$RELEASE_DIR"/libfr_*.so)
shopt -u nullglob
if [ "${#PLUGINS[@]}" -eq 0 ]; then
    echo "deploy-fr.sh: no plugin cdylibs found in $RELEASE_DIR" >&2
    echo "  run: cargo build --workspace --release" >&2
    exit 1
fi

SUDO=()
if [ "$(id -u)" -ne 0 ]; then
    probe="$DEST_DIR"
    while [ ! -e "$probe" ] && [ "$probe" != "/" ]; do
        probe="$(dirname "$probe")"
    done
    if [ ! -w "$probe" ]; then
        if ! command -v sudo >/dev/null 2>&1; then
            echo "deploy-fr.sh: $DEST_DIR is not writable and sudo is unavailable" >&2
            echo "  set FR_DEST_DIR to a writable directory or run as root" >&2
            exit 1
        fi
        SUDO=(sudo)
    fi
fi

run_privileged() {
    if [ "${#SUDO[@]}" -gt 0 ]; then
        "${SUDO[@]}" "$@"
    else
        "$@"
    fi
}

echo "==> Installing into $DEST_DIR"
run_privileged install -d "$DEST_DIR"

for bin in "${BINS[@]}"; do
    run_privileged install -m 0755 "$RELEASE_DIR/$bin" "$DEST_DIR/$bin"
done

# Replace the plugin set atomically enough for a stopped install: remove stale
# libfr_*.so files from a previous version, then copy the current build's set.
run_privileged find "$DEST_DIR" -maxdepth 1 -type f -name 'libfr_*.so' -delete
for plugin in "${PLUGINS[@]}"; do
    run_privileged install -m 0644 "$plugin" "$DEST_DIR/$(basename "$plugin")"
done

if [ "$("$DEST_DIR/fr" --version)" = "" ]; then
    echo "deploy-fr.sh: installed fr did not answer --version" >&2
    exit 1
fi

echo "==> Installed ${#PLUGINS[@]} plugin cdylibs + ${#BINS[@]} binaries"
echo "    binary: $DEST_DIR/fr"
echo "    plugins are beside the binary; no FR_PLUGIN_PATH needed"
if [ "$DEST_DIR" != "/opt/fr" ]; then
    echo "    note: custom FR_DEST_DIR was used (default is /opt/fr)"
fi
echo
echo "Next:"
echo "  $DEST_DIR/fr --version"
echo "  $DEST_DIR/fr dump-config --profile headless"
echo "  config: ~/.fly-rafter/fr.patch.yml (or \$FR_HOME/fr.patch.yml)"
