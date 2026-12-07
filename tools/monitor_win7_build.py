"""Save compiler progress while the manual Win7 x64 package is building."""

from collections import deque
from pathlib import Path
import subprocess
import sys
import threading
import time


SAMPLE_SECONDS = 30


def write_atomic(path, contents):
    staging = path.with_suffix(".tmp")
    staging.write_text(contents, encoding="utf-8")
    staging.replace(path)


def memory_mib(path, fields):
    memory = {}
    for line in path.read_text().splitlines():
        key, _, value = line.partition(":")
        if key in fields:
            memory[key] = int(value.split()[0]) // 1024
    return memory


def host_snapshot():
    memory = memory_mib(Path("/proc/meminfo"), {"MemAvailable", "SwapFree", "SwapTotal"})
    available = (
        f"RAM available {memory['MemAvailable']} MiB, "
        f"swap free {memory['SwapFree']}/{memory['SwapTotal']} MiB"
    )
    rows = subprocess.run(
        ["ps", "-C", "rustc", "-o", "pid=,rss=,etime=,time=,stat=", "--sort=-rss"],
        capture_output=True,
        text=True,
        check=False,
    ).stdout.splitlines()
    if not rows:
        return f"No active rustc, {available}"
    pid, rss, age, cpu, state = rows[0].split()
    phase = f"rustc pid {pid}"
    swap = ""
    try:
        proc = Path("/proc") / pid
        args = (proc / "cmdline").read_bytes().decode(errors="replace").split("\0")
        crate = args[args.index("--crate-name") + 1]
        crate_type = args[args.index("--crate-type") + 1]
        phase = f"{crate}/{crate_type} pid {pid}"
        swapped = memory_mib(proc / "status", {"VmSwap"})
        if "VmSwap" in swapped:
            swap = f", swapped {swapped['VmSwap']} MiB"
    except (OSError, ValueError, IndexError):
        # rustc can exit between ps and reading its arguments.
        pass
    return (
        f"{phase}, active {age}, CPU time {cpu}, state {state}, "
        f"RSS {int(rss) // 1024} MiB{swap}, {available}"
    )


def monitor(directory, command):
    recent = deque(maxlen=24)
    samples = deque(maxlen=12)
    latest_lto = ""
    latest_timing = ""
    history_lock = threading.Lock()
    started = time.monotonic()

    def capture(log):
        nonlocal latest_lto, latest_timing
        for line in log:
            print(line, end="", flush=True)
            line = line.rstrip()
            entry = f"{time.monotonic() - started:7.1f}s  {line}"
            with history_lock:
                recent.append(entry)
                if "rustc_codegen_llvm::back::lto" in line:
                    latest_lto = entry
                if line.lstrip().startswith("time:"):
                    latest_timing = entry

    def report(detail):
        try:
            snapshot = host_snapshot()
        except (OSError, KeyError, ValueError) as error:
            snapshot = f"Runner sample unavailable: {error}"
        elapsed = int(time.monotonic() - started)
        timestamp = time.strftime("%Y-%m-%d %H:%M:%S UTC", time.gmtime())
        message = f"{timestamp}, elapsed {elapsed // 60}m {elapsed % 60:02d}s: {snapshot}"
        samples.append(message)
        print(f"Win7 x64 ({detail}): {message}", flush=True)
        with history_lock:
            lines = [f"Build {detail}", "", "Runner samples:", *samples]
            if latest_lto:
                lines.extend(("", "Latest LLVM ThinLTO log:", latest_lto))
            if latest_timing:
                lines.extend(("", "Latest rustc pass timing:", latest_timing))
            lines.extend(("", "Compiler log tail (seconds since start):", *recent, ""))
        write_atomic(directory / "checkpoint.txt", "\n".join(lines))

    with subprocess.Popen(
        command,
        stdout=subprocess.PIPE,
        stderr=subprocess.STDOUT,
        text=True,
        encoding="utf-8",
        errors="replace",
        bufsize=1,
    ) as build:
        reader = threading.Thread(target=capture, args=(build.stdout,))
        reader.start()
        report("started")
        while True:
            try:
                status = build.wait(timeout=SAMPLE_SECONDS)
            except subprocess.TimeoutExpired:
                report("running")
            else:
                break
        reader.join()

    status = status if status >= 0 else 128 - status
    report(f"exited with status {status}")
    write_atomic(directory / "exit-status", f"{status}\n")
    return status


if __name__ == "__main__":
    if len(sys.argv) < 3:
        sys.exit("usage: monitor_win7_build.py OUTPUT_DIR BUILD_COMMAND [ARGS ...]")
    sys.exit(monitor(Path(sys.argv[1]), sys.argv[2:]))
