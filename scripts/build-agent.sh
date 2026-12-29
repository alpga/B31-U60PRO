#!/bin/sh
# 交叉编译 zte-agent（aarch64-unknown-linux-musl）。
#
# Linux/WSL 装有 aarch64-linux-musl-gcc 时直接用 .cargo/config.toml 的 linker。
# Windows（MSYS/Git Bash）没有 musl gcc：C 依赖（ring）用 zig cc 编译，
# 链接用 rust-lld。zig 路径可用 ZIG 环境变量覆盖。
set -eu
ROOT=$(cd "$(dirname "$0")/.." && pwd)
cd "$ROOT"

case "$(uname -s)" in
  MINGW*|MSYS*|CYGWIN*)
    ZIG_BIN="${ZIG:-/d/toolchain/zig-windows-x86_64-0.13.0/zig.exe}"
    if [ ! -x "$ZIG_BIN" ]; then
      echo "找不到 zig: $ZIG_BIN（可用 ZIG 环境变量指定）" >&2
      exit 1
    fi
    export CARGO_TARGET_AARCH64_UNKNOWN_LINUX_MUSL_LINKER="${CARGO_TARGET_AARCH64_UNKNOWN_LINUX_MUSL_LINKER:-rust-lld}"
    export CC_aarch64_unknown_linux_musl="${CC_aarch64_unknown_linux_musl:-$ROOT/scripts/cross/zigcc-aarch64.bat}"
    export AR_aarch64_unknown_linux_musl="${AR_aarch64_unknown_linux_musl:-$ROOT/scripts/cross/zigar-aarch64.bat}"
    ;;
esac

cargo build --release --target aarch64-unknown-linux-musl -p zte-agent "$@"
ls -l target/aarch64-unknown-linux-musl/release/zte-agent
