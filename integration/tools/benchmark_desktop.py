#!/usr/bin/env python3
"""Measure GTK rendering and managed IBus on one disposable Xvnc desktop."""
import argparse
from contextlib import contextmanager
import json
import os
from pathlib import Path
import secrets
import select
import signal
import struct
import subprocess
import sys
import tempfile
import time

TOOLS = Path(__file__).resolve().parent
PYTHON = [sys.executable, "-B"]


def environment(home, rust):
    # Explicit allowlist so neither bus, the display nor personal data can leak in.
    auth = home / "auth"
    fields = (b"", b"", b"MIT-MAGIC-COOKIE-1", secrets.token_bytes(16))
    auth.write_bytes(struct.pack("!H", 65535) +
                     b"".join(struct.pack("!H", len(v)) + v for v in fields))
    env = dict(PATH="/usr/bin:/bin", LANG="C.UTF-8", HOME=str(home), TMPDIR=str(home),
               XAUTHORITY=str(auth), GSETTINGS_BACKEND="memory", GDK_BACKEND="x11",
               GTK_IM_MODULE="simple", NO_AT_BRIDGE="1", GTK_USE_PORTAL="0",
               XDG_SESSION_TYPE="x11", PYTHONDONTWRITEBYTECODE="1",
               SERVER_IME_ISOLATED="1", SERVER_IME_RUST=rust)
    for key in ("CONFIG_HOME", "CACHE_HOME", "DATA_HOME", "STATE_HOME", "RUNTIME_DIR"):
        path = home / key
        path.mkdir(mode=0o700)
        env["XDG_" + key] = str(path)
    return env


@contextmanager
def owned(command, log, **kwargs):
    """Reap foreground children, including a supervisor still starting up."""
    with log.open("wb") as output:
        proc = subprocess.Popen(command, stdout=output, stderr=subprocess.STDOUT, **kwargs)
        try:
            yield proc
        finally:
            proc.terminate()
            try:
                proc.wait(timeout=25)
            except subprocess.TimeoutExpired:
                proc.kill()
                proc.wait()


def display_number(fd):
    # Xorg can write the number and its newline separately.
    deadline = time.monotonic() + 10
    data = b""
    while select.select([fd], [], [], max(0, deadline - time.monotonic()))[0]:
        chunk = os.read(fd, 32)
        if not chunk:
            break
        data += chunk
        if data.endswith(b"\n") and data.strip().isdigit():
            return ":" + data.decode().strip()
    raise RuntimeError("Xvnc did not report a display")


def isolated_session(home, rust, command):
    env = environment(home, rust)
    read_fd, write_fd = os.pipe()
    cmd = ["Xvnc", "-displayfd", str(write_fd), "-geometry", "1024x768", "-depth", "24",
           "-rfbport", "-1", "-rfbunixpath", home / "vnc", "-localhost", "-nolisten", "tcp",
           "-auth", env["XAUTHORITY"], "-noreset"]
    with os.fdopen(read_fd, "rb") as reader, os.fdopen(write_fd, "wb") as writer:
        with owned(cmd, home / "xvnc.log", env=env, pass_fds=(write_fd,)):
            writer.close()
            env["DISPLAY"] = display_number(reader.fileno())
            subprocess.run(["dbus-run-session", "--", *command], env=env, check=True)


def desktop(home, args):
    pair = ["--pair-dir", args.pair_dir, "--side", str(args.side)] if args.pair_dir else []
    isolated_session(home, args.rust, [*PYTHON, Path(__file__).resolve(), "--session",
                                      "--root", args.root, "--repeats", str(args.repeats),
                                      "--rust", args.rust, *pair])


def session(root, repeats, pair_dir=None, side=0):
    if os.environ.get("SERVER_IME_ISOLATED") != "1" or not os.environ.get("DBUS_SESSION_BUS_ADDRESS"):
        raise RuntimeError("Expected a private desktop session")
    state = Path.home() / "ime-state"
    state.mkdir(mode=0o700)
    count = ["--repeats", str(repeats)]
    binary = root / "bin/server-ime"
    if (root / "rust/target/release/server-ime").is_file():
        binary = root / "rust/target/release/server-ime"
    native = binary.is_file() and binary.read_bytes()[:4] == b"\x7fELF"
    if native:
        panel = b'null'  # Verified via the actual GTK Geometry endpoint.
        launcher = [binary, "--state-dir", state]
    else:
        panel = subprocess.check_output([*PYTHON, TOOLS / "benchmark_panel.py", "--root", root, *count],
                                        timeout=60 + 10 * repeats)
        launcher = [*PYTHON, root / "integration/bin/server-ime", "--state-dir", state]
    # 'run' keeps the managed supervisor attached so this process can reap it.
    with owned([*launcher, "run", "--managed-ibus"], state / "supervisor.log") as supervisor:
        status = state / "status.json"
        deadline = time.monotonic() + 45
        while not status.exists() or json.loads(status.read_text())["state"] != "running":
            if supervisor.poll() is not None or time.monotonic() >= deadline:
                raise RuntimeError("Managed IBus did not start")
            time.sleep(.05)
        # Only the external measurement client imports the legacy v1 client.
        env = dict(os.environ, PYTHONPATH=str((TOOLS.parents[1] if native else root) / "platform"))
        if native:
            initial = json.loads(status.read_text())
            for pid in (initial["pid"], initial["children"]["service"]):
                process = Path("/proc") / str(pid)
                assert (process / "exe").resolve() == binary.resolve()
                assert "libpython" not in (process / "maps").read_text()
        pair = ["--pair-dir", pair_dir, "--side", str(side)] if pair_dir else []
        ibus = subprocess.check_output([*launcher, "exec", "--", *PYTHON,
                                       TOOLS / "benchmark_ibus.py", *count, *pair],
                                      env=env, timeout=60 + 30 * repeats)
        final = json.loads(subprocess.check_output([*launcher, "status"], timeout=10))
        if final["state"] != "running" or any(final["restarts"].values()):
            raise RuntimeError("Managed IBus stopped or restarted during the benchmark")
    print(json.dumps({"panel": json.loads(panel), "ibus": json.loads(ibus)}, indent=2))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", type=Path, default=TOOLS.parents[1], help="Source or product root")
    parser.add_argument("--repeats", type=int, default=5)
    parser.add_argument("--rust", choices=("auto", "0", "1"), default=os.getenv("SERVER_IME_RUST", "auto"),
                        help="Rust mode (defaults to SERVER_IME_RUST, otherwise auto)")
    parser.add_argument("--session", action="store_true", help=argparse.SUPPRESS)
    parser.add_argument("--pair-dir", type=Path, help=argparse.SUPPRESS)
    parser.add_argument("--side", type=int, choices=(0, 1), default=0, help=argparse.SUPPRESS)
    args = parser.parse_args()
    if args.repeats < 1:
        parser.error("--repeats must be positive")
    args.root = args.root.resolve()
    if not any((args.root / name).is_file() for name in ("integration/bin/server-ime", "bin/server-ime")):
        parser.error("Expected integration/bin/server-ime under --root")
    if args.session:
        return session(args.root, args.repeats, args.pair_dir, args.side)
    os.umask(0o077)
    # Short paths keep the private Unix sockets within the kernel's size limit.
    with tempfile.TemporaryDirectory(prefix="ime-bench-", dir="/tmp") as tmp:
        try:
            desktop(Path(tmp), args)
        except Exception:
            for log in Path(tmp).rglob("*.log"):
                print(log.name, log.read_text(errors="replace")[-1500:], file=sys.stderr)
            raise


if __name__ == "__main__":
    signal.signal(signal.SIGTERM, signal.default_int_handler)
    main()
