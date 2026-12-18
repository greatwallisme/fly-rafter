#!/usr/bin/env bash
# Fly Rafter 构建并安装脚本（简单布局，不含 Web UI）
#
# 默认按 AGENTS.md 方案 A（动态 musl 全套件）构建并安装到 /opt/fr：主程序、
# 沙箱 helper 和全部插件 cdylib 放在同一目录：
#   /opt/fr/fr
#   /opt/fr/fr-landlock-run
#   /opt/fr/fr-windows-acl-run
#   /opt/fr/libfr_*.so
#
# 宿主与插件均以 --target x86_64-unknown-linux-musl 且关闭 crt-static 构建，
# NEEDED 只依赖 musl libc.so；目标机需有 /lib/ld-musl-x86_64.so.1（Alpine 原生，
# Debian 由 musl 包提供，纯 glibc 主机需随包携带 musl runtime 或使用容器）。
#
# 用法：
#   ./example/deploy-script/deploy-fr.sh              # 构建 musl release 并安装（方案 A）
#   ./example/deploy-script/deploy-fr.sh --gnu        # 构建 host gnu release 并安装
#   ./example/deploy-script/deploy-fr.sh --skip-build # 复用已有对应 target release 产物安装
#
# 可选环境变量：
#   FR_DEST_DIR   安装目录，默认 /opt/fr
#   CARGO_TARGET_DIR  自定义 Cargo 构建目录
#   FR_MUSL_CC    musl 链接器驱动，默认 musl-gcc（传给 scripts/musl-linker.sh）

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/../.." && pwd)"
DEST_DIR="${FR_DEST_DIR:-/opt/fr}"
TARGET_DIR="${CARGO_TARGET_DIR:-$REPO_ROOT/target}"
TARGET_KIND=musl
SKIP_BUILD=0

usage() {
    cat <<'EOF'
Usage: deploy-fr.sh [--musl|--gnu] [--skip-build]

Build the Fly Rafter workspace in release mode and install the host binary,
sandbox helper binaries and all plugin cdylibs into one directory.

Target:
  --musl             dynamic-musl suite for x86_64-unknown-linux-musl
                     (default; host + plugins NEEDED only musl libc.so)
  --gnu              host-gnu release linked against glibc

Environment:
  FR_DEST_DIR        install directory (default: /opt/fr)
  CARGO_TARGET_DIR   Cargo target directory (default: <repo>/target)
  FR_MUSL_CC         musl linker driver (default: musl-gcc)

Options:
  --skip-build       reuse existing release artifacts for the selected target
  -h, --help         show this help
EOF
}

while [ "$#" -gt 0 ]; do
    case "$1" in
        --musl)
            TARGET_KIND=musl
            ;;
        --gnu)
            TARGET_KIND=gnu
            ;;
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

if [ "$TARGET_KIND" = "musl" ]; then
    TARGET_TRIPLE=x86_64-unknown-linux-musl
    RELEASE_DIR="$TARGET_DIR/$TARGET_TRIPLE/release"
    MUSL_LINKER="$REPO_ROOT/scripts/musl-linker.sh"
    BUILD_HINT="RUSTFLAGS=\"-C target-feature=-crt-static -C linker=$MUSL_LINKER\" cargo build --workspace --release --target $TARGET_TRIPLE"
else
    RELEASE_DIR="$TARGET_DIR/release"
    BUILD_HINT="cargo build --workspace --release"
fi

if [ "$SKIP_BUILD" -eq 0 ]; then
    command -v cargo >/dev/null 2>&1 || {
        echo "deploy-fr.sh: cargo not found in PATH" >&2
        exit 1
    }
    if [ "$TARGET_KIND" = "musl" ]; then
        if [ ! -x "$MUSL_LINKER" ]; then
            echo "deploy-fr.sh: missing executable musl linker wrapper: $MUSL_LINKER" >&2
            exit 1
        fi
        echo "==> Building workspace release artifacts ($TARGET_TRIPLE, dynamic musl)"
        (
            cd "$REPO_ROOT"
            RUSTFLAGS="-C target-feature=-crt-static -C linker=$MUSL_LINKER" \
                cargo build --workspace --release --target "$TARGET_TRIPLE"
        )
    else
        echo "==> Building workspace release artifacts (host gnu)"
        (
            cd "$REPO_ROOT"
            cargo build --workspace --release
        )
    fi
fi

BINS=(fr fr-landlock-run fr-windows-acl-run)
for bin in "${BINS[@]}"; do
    if [ ! -x "$RELEASE_DIR/$bin" ]; then
        echo "deploy-fr.sh: missing release artifact: $RELEASE_DIR/$bin" >&2
        echo "  run without --skip-build or run: $BUILD_HINT" >&2
        exit 1
    fi
done

shopt -s nullglob
PLUGINS=("$RELEASE_DIR"/libfr_*.so)
shopt -u nullglob
if [ "${#PLUGINS[@]}" -eq 0 ]; then
    echo "deploy-fr.sh: no plugin cdylibs found in $RELEASE_DIR" >&2
    echo "  run: $BUILD_HINT" >&2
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

if [ "$TARGET_KIND" = "musl" ] && [ ! -e /lib/ld-musl-x86_64.so.1 ]; then
    echo "deploy-fr.sh: warning: /lib/ld-musl-x86_64.so.1 is not present on this host" >&2
    echo "  installed musl binaries need the musl dynamic loader (Alpine/Debian musl or a bundled runtime)" >&2
fi

version=""
if ! version="$("$DEST_DIR/fr" --version 2>/dev/null)"; then
    version=""
fi
if [ -z "$version" ]; then
    echo "deploy-fr.sh: installed fr did not answer --version" >&2
    if [ "$TARGET_KIND" = "musl" ]; then
        echo "  musl host binary needs /lib/ld-musl-x86_64.so.1 on this machine" >&2
    fi
    exit 1
fi

echo "==> Installed ${#PLUGINS[@]} plugin cdylibs + ${#BINS[@]} binaries (target: $TARGET_KIND)"
echo "    binary: $DEST_DIR/fr"
echo "    plugins are beside the binary; no FR_PLUGIN_PATH needed"
if [ "$TARGET_KIND" = "musl" ]; then
    echo "    runtime: musl dynamic loader /lib/ld-musl-x86_64.so.1 + libc.so"
fi
if [ "$DEST_DIR" != "/opt/fr" ]; then
    echo "    note: custom FR_DEST_DIR was used (default is /opt/fr)"
fi
echo
echo "Next:"
echo "  $DEST_DIR/fr --version"
echo "  $DEST_DIR/fr dump-config --profile headless"
echo "  config: ~/.fly-rafter/fr.patch.yml (or \$FR_HOME/fr.patch.yml)"
