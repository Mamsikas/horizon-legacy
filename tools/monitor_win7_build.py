"""Save compiler progress while the manual Win7 x64 package is building."""

from collections import deque
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import threading
import time


SAMPLE_SECONDS = 10
STACK_THRESHOLD_MIB = 6144
ISEL_MARKER = "Executing Pass 'X86 DAG->DAG Instruction Selection' on Function '"


def write_atomic(path, contents):
    staging = path.with_suffix(".tmp")
    staging.write_text(contents, encoding="utf-8")
    try:
        staging.replace(path)
    except PermissionError:
        if os.name != "nt":
            raise
        # A checkpoint upload can briefly open the previous copy on Windows.
        time.sleep(0.05)
        staging.replace(path)


def memory_mib(path, fields):
    memory = {}
    for line in path.read_text().splitlines():
        key, _, value = line.partition(":")
        if key in fields:
            memory[key] = int(value.split()[0]) // 1024
    return memory


def host_snapshot():
    if os.name == "nt":
        return windows_host_snapshot(), None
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
        return f"No active rustc, {available}", None
    pid, rss, age, cpu, state = rows[0].split()
    rss_mib = int(rss) // 1024
    phase = f"rustc pid {pid}"
    swap = ""
    final_compiler = None
    try:
        proc = Path("/proc") / pid
        args = (proc / "cmdline").read_bytes().decode(errors="replace").split("\0")
        crate = args[args.index("--crate-name") + 1]
        crate_type = args[args.index("--crate-type") + 1]
        phase = f"{crate}/{crate_type} pid {pid}"
        if crate == "horizon_client" and crate_type == "bin" and rss_mib >= STACK_THRESHOLD_MIB:
            final_compiler = pid
        swapped = memory_mib(proc / "status", {"VmSwap"})
        if "VmSwap" in swapped:
            swap = f", swapped {swapped['VmSwap']} MiB"
    except (OSError, ValueError, IndexError):
        # rustc can exit between ps and reading its arguments.
        pass
    return (
        f"{phase}, active {age}, CPU time {cpu}, state {state}, "
        f"RSS {rss_mib} MiB{swap}, {available}",
        final_compiler,
    )


def windows_host_snapshot():
    rows = subprocess.run(
        [
            "powershell.exe", "-NoProfile", "-NonInteractive", "-Command",
            """Get-CimInstance Win32_Process -Filter "Name = 'rustc.exe'" |
            Sort-Object WorkingSetSize -Descending | Select-Object -First 1 |
            Select-Object ProcessId, WorkingSetSize, PrivatePageCount, UserModeTime, KernelModeTime, CommandLine |
            ConvertTo-Json -Compress""",
        ],
        capture_output=True,
        text=True,
        encoding="utf-8",
        errors="replace",
        timeout=8,
        check=False,
    )
    if rows.returncode:
        return f"Windows process sample exited with status {rows.returncode}"
    if not rows.stdout.strip():
        return "No active rustc"
    process = json.loads(rows.stdout)
    args = process["CommandLine"] or ""
    crate = re.search(r"(?:^|\s)--crate-name\s+([a-zA-Z0-9_]+)", args)
    kind = re.search(r"(?:^|\s)--crate-type\s+([a-z-]+)", args)
    phase = f"{crate[1]}/{kind[1]}" if crate and kind else "rustc"
    rss = int(process["WorkingSetSize"] or 0) // (1024 * 1024)
    private = int(process["PrivatePageCount"] or 0) // (1024 * 1024)
    cpu = (int(process["UserModeTime"] or 0) + int(process["KernelModeTime"] or 0)) / 10_000_000
    return f"{phase} pid {process['ProcessId']}, CPU time {cpu:.1f}s, RSS {rss} MiB, private {private} MiB"


def cgroup_snapshot(group):
    try:
        resident = int((group / "memory.current").read_text()) // (1024 * 1024)
        swap = int((group / "memory.swap.current").read_text()) // (1024 * 1024)
        events = dict(line.split() for line in (group / "memory.events").read_text().splitlines())
    except FileNotFoundError:
        return ""
    return (
        f", build cgroup RAM {resident} MiB, swap {swap} MiB, "
        f"memory-limit hits {events['max']}, OOM kills {events['oom_kill']}"
    )


def capture_compiler_stack(pid, group):
    try:
        expected = f"0::/{group.relative_to('/sys/fs/cgroup').as_posix()}"
        recorded = (Path("/proc") / pid / "cgroup").read_text().splitlines()
        if expected not in recorded:
            return ""
    except (OSError, ValueError):
        return ""
    process = subprocess.run(
        [
            "sudo", "--non-interactive", "/usr/bin/timeout", "--kill-after=3s", "12s",
            "/usr/bin/gdb", "-nx", "-batch", "-iex", "set auto-load off",
            "-ex", "set debuginfod enabled off", "-ex", "set print frame-arguments none",
            "-ex", "thread apply all bt 12", "-ex", "detach", "-p", pid,
        ],
        stdout=subprocess.PIPE,
        stderr=subprocess.STDOUT,
        text=True,
        encoding="utf-8",
        errors="replace",
        check=False,
    )
    return f"GDB exit status {process.returncode}\n{process.stdout.rstrip()}"


def monitor(directory, command):
    label = "Windows MSVC" if os.name == "nt" else "Win7 x64"
    cgroup_path = os.environ.get("WIN7_BUILD_CGROUP")
    cgroup = Path(cgroup_path) if cgroup_path else None
    recent = deque(maxlen=24)
    samples = deque(maxlen=18)
    latest_lto = ""
    latest_timing = ""
    latest_isel = ""
    isel_count = 0
    native_stack = ""
    history_lock = threading.Lock()
    started = time.monotonic()

    def capture(log):
        nonlocal latest_lto, latest_timing, latest_isel, isel_count
        for line in log:
            # LLVM prints many passes per function. Keep only the instruction
            # selection entries, and report those through the sampled checkpoints.
            if ISEL_MARKER in line:
                with history_lock:
                    latest_isel = line.split(ISEL_MARKER, 1)[1].removesuffix("'...\n")
                    isel_count += 1
                continue
            if any(marker in line for marker in ("Executing Pass '", "Made Modification '", "Freeing Pass '")):
                continue
            print(line, end="", flush=True)
            line = line.rstrip()
            entry = f"{time.monotonic() - started:7.1f}s  {line}"
            with history_lock:
                recent.append(entry)
                if "rustc_codegen_llvm::back::lto" in line:
                    latest_lto = entry
                    latest_isel = ""
                if line.lstrip().startswith("time:"):
                    latest_timing = entry

    def report(detail):
        nonlocal native_stack
        with history_lock:
            saved_isel = latest_isel
            saved_lto = latest_lto
            saved_count = isel_count
        pid = None
        try:
            snapshot, pid = host_snapshot()
            if cgroup:
                snapshot += cgroup_snapshot(cgroup)
        except (OSError, KeyError, ValueError, subprocess.TimeoutExpired) as error:
            snapshot = f"Runner sample unavailable: {error}"
        elapsed = int(time.monotonic() - started)
        timestamp = time.strftime("%Y-%m-%d %H:%M:%S UTC", time.gmtime())
        message = f"{timestamp}, elapsed {elapsed // 60}m {elapsed % 60:02d}s: {snapshot}"
        samples.append(message)
        print(f"{label} ({detail}): {message}", flush=True)
        if saved_isel:
            print(f"LLVM X86 instruction selection #{saved_count}: {saved_isel}", flush=True)
        if not native_stack and cgroup and pid:
            try:
                native_stack = capture_compiler_stack(pid, cgroup)
            except OSError as error:
                native_stack = f"Compiler stack unavailable: {error}"
            if native_stack:
                print(f"Native stack at {message}\n{native_stack}", flush=True)
        with history_lock:
            lines = [f"Build {detail}", "", "Runner samples:", *samples]
            if saved_lto:
                lines.extend(("", "Latest LLVM ThinLTO log:", saved_lto))
            if saved_isel:
                lines.extend(("", f"Latest LLVM X86 instruction selection (#{saved_count}):", saved_isel))
            if latest_timing:
                lines.extend(("", "Latest rustc pass timing:", latest_timing))
            if native_stack:
                lines.extend(("", "Compiler stack at the memory threshold:", native_stack))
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
