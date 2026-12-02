"""Sample GitHub's Linux build host while the x64 compiler runs."""

import re
import subprocess
import sys
from pathlib import Path


def largest_rustc():
    processes = subprocess.run(
        ["ps", "-C", "rustc", "-o", "pid=,rss=", "--sort=-rss"],
        capture_output=True,
        text=True,
    ).stdout.splitlines()
    if not processes:
        return "idle", 0
    pid, rss_kib = processes[0].split()
    phase = "rustc"
    try:
        args = Path(f"/proc/{pid}/cmdline").read_bytes().split(b"\0")
        crate = args[args.index(b"--crate-name") + 1]
        crate_type = args[args.index(b"--crate-type") + 1]
    except (OSError, ValueError, IndexError):
        pass
    else:
        if re.fullmatch(rb"[a-zA-Z0-9_]+", crate) and re.fullmatch(rb"[a-z-]+", crate_type):
            phase = f"{crate.decode()}/{crate_type.decode()}"
    return phase, int(rss_kib) // 1024


def snapshot():
    meminfo = {}
    for line in Path("/proc/meminfo").read_text().splitlines():
        key, value = line.split(":", 1)
        if key in ("MemAvailable", "SwapFree", "SwapTotal"):
            meminfo[key] = int(value.split()[0]) // 1024
    swap_pages = {}
    for line in Path("/proc/vmstat").read_text().splitlines():
        key, value = line.split()
        if key in ("pswpin", "pswpout"):
            swap_pages[key] = int(value)
    phase, rss_mib = largest_rustc()
    available = meminfo["MemAvailable"]
    swap_free = meminfo["SwapFree"]
    swap_total = meminfo["SwapTotal"]
    message = (
        f"largest rustc {phase} RSS {rss_mib} MiB, available RAM {available} MiB, "
        f"free swap {swap_free}/{swap_total} MiB, "
        f"swap pages read/written {swap_pages['pswpin']}/{swap_pages['pswpout']}"
    )
    return message, phase, available < 2048 or (swap_total > 0 and swap_free < 1024)


def main():
    notices = set()
    with subprocess.Popen(sys.argv[1:]) as build:
        while True:
            try:
                status = build.wait(timeout=30)
            except subprocess.TimeoutExpired:
                try:
                    message, phase, tight_memory = snapshot()
                except (OSError, KeyError, ValueError) as error:
                    print(f"Win7 x64 build host sample unavailable: {error}", flush=True)
                    continue
                print(f"Win7 x64 build host: {message}", flush=True)
                if phase in ("horizon_game/lib", "horizon_client/bin") and phase not in notices:
                    notices.add(phase)
                    print(f"::notice title=Win7 x64 build phase::{message}", flush=True)
                if tight_memory and "pressure" not in notices:
                    notices.add("pressure")
                    print(f"::notice title=Win7 x64 build memory pressure::{message}", flush=True)
            else:
                return status if status >= 0 else 128 - status


if __name__ == "__main__":
    sys.exit(main())
