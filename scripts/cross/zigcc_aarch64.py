"""cc-rs wrapper: translate Rust's aarch64-unknown-linux-musl triple to zig's aarch64-linux-musl."""
import subprocess, sys
import os
ZIG = os.environ.get("ZIG", r"D://toolchain//zig-windows-x86_64-0.13.0//zig.exe")
args = []
skip = False
for a in sys.argv[1:]:
    if skip:
        skip = False
        continue
    if a == "--target":
        skip = True
        continue
    if a.startswith("--target="):
        continue
    if a in ("-nostdlibinc", "--fix-cortex-a53-843419"):
        continue
    args.append(a)
sys.exit(subprocess.run([ZIG, "cc", "-target", "aarch64-linux-musl"] + args).returncode)
