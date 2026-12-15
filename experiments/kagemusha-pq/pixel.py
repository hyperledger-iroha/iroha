#!/usr/bin/env python3
"""Run the local PQ experiment on one USB Android handset without installing an app.

Memory limits check observations on physical hardware. No device memory is simulated.
"""

import argparse
import hashlib
from pathlib import Path
import re
import secrets
import shlex
import signal
import struct
import subprocess
import sys


PUBLIC = tuple(
    f"{name}.bin" for name in (
        "pins", "grant", "request1", "payment1", "credit1",
        "request2", "payment2", "credit2", "exit0", "exit1",
    )
)
MAX_PUBLIC = 2 * 1024 * 1024
ADB = ("adb", "-d")


def sha256(path):
    digest = hashlib.sha256()
    with path.open("rb") as source:
        for chunk in iter(lambda: source.read(1024 * 1024), b""):
            digest.update(chunk)
    return digest.hexdigest()


def executable_digest(path):
    """Reject host binaries and unstripped ELF symbol tables before USB access."""
    if not path.is_file():
        raise ValueError("Expected an executable file")
    with path.open("rb") as source:
        header = source.read(64)
        if (len(header) != 64 or header[:7] != b"\x7fELF\x02\x01\x01"
                or struct.unpack_from("<HH", header, 16) not in ((2, 183), (3, 183))):
            raise ValueError("Expected a little-endian arm64 ELF executable")
        offset = struct.unpack_from("<Q", header, 40)[0]
        stride, count = struct.unpack_from("<HH", header, 58)
        if offset or count:
            if (offset < 64 or stride != 64 or not count
                    or offset + count * stride > path.stat().st_size):
                raise ValueError("Invalid ELF section table")
            source.seek(offset)
            for _ in range(count):
                if struct.unpack_from("<I", source.read(stride), 4)[0] == 2:
                    raise ValueError("Strip the ELF symbol table before transfer")
    return sha256(path)


def adb(*args):
    # Never query a device serial or copy adb's device diagnostics to the run log.
    result = subprocess.run(
        [*ADB, *args], stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
        stderr=subprocess.DEVNULL, timeout=120,
    )
    if result.returncode:
        raise RuntimeError(f"USB {args[0]} failed with status {result.returncode}")
    return result.stdout.decode("utf-8", "strict").rstrip("\r\n")


def shell(command):
    return adb("shell", "-T", command)


def stream(command, report, rounds):
    # Merge the program's two streams on the device. Host adb diagnostics stay private.
    peak_kib = 0
    complete_rounds = 0
    valid = True
    with subprocess.Popen(
        [*ADB, "shell", "-T", command + " 2>&1"],
        stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
        text=True, encoding="utf-8", errors="replace", bufsize=1,
    ) as child:
        try:
            for line in child.stdout:
                line = line.rstrip("\n")
                report(line)
                if line.startswith("stage="):
                    # main.rs records /proc/self/status after every timed stage.
                    # A partial run cannot qualify on an early, lower reading.
                    sample = re.fullmatch(
                        r"stage=([a-z0-9_]+) wall_us=[0-9]+ vm_hwm_kib=([1-9][0-9]{0,19})",
                        line,
                    )
                    if sample is None:
                        valid = False
                    else:
                        peak_kib = max(peak_kib, int(sample[2]))
                        if sample[1] == "round":
                            complete_rounds += 1
            return child.wait(), peak_kib if valid and complete_rounds == rounds else None
        except BaseException:
            if child.poll() is None:
                child.terminate()
            raise


def pull_public(remote, destination, report):
    destination.mkdir(mode=0o700)
    directory = f"{remote}/public"
    shell(f"test -d {directory} && test ! -L {directory}")
    for name in PUBLIC:
        src = f"{directory}/{name}"
        dst = destination / name
        size = shell(f"test -f {src} && test ! -L {src} && stat -c %s {src}")
        if not size.isdecimal() or not 0 < int(size) <= MAX_PUBLIC:
            raise ValueError(f"Invalid public file length for {name}")
        checksum = shell(f"sha256sum {src}").split()
        try:
            adb("pull", src, str(dst))
            if (dst.is_symlink() or not dst.is_file() or dst.stat().st_size != int(size)
                    or checksum != [sha256(dst), src]):
                raise ValueError(f"Transfer mismatch for {name}")
        except BaseException:
            dst.unlink(missing_ok=True)
            raise
        report(f"verified public/{name} bytes={size} sha256={checksum[0]}")


def run(args, digest, report):
    if shell("getprop ro.product.model") != args.model:
        raise ValueError("USB handset does not match the selected model")
    api = shell("getprop ro.build.version.sdk")
    memory = re.fullmatch(r"MemTotal:\s+([1-9][0-9]*)\s+kB", shell("grep '^MemTotal:' /proc/meminfo"))
    if not re.fullmatch(r"[1-9][0-9]{1,2}", api) or memory is None:
        raise ValueError("Invalid Android API or MemTotal")
    report(f"{args.model} api={api} MemTotal={memory[1]} kB")
    if args.max_mem_kib is not None:
        report(f"handset_memtotal_limit_kib={args.max_mem_kib}")
        if int(memory[1]) > args.max_mem_kib:
            raise ValueError("Handset MemTotal exceeds the selected maximum")
    report(f"executable_sha256={digest} rounds={args.rounds}")
    prefix = "/data/local/tmp/kagemusha-pq-" + secrets.token_hex(8) + "."
    remote = shell(f"umask 077 && mktemp -d {prefix}XXXXXXXX")
    if not re.fullmatch(re.escape(prefix) + r"[A-Za-z0-9]{8}", remote):
        raise ValueError("Unexpected temporary directory")
    try:
        shell(f"chmod 700 {remote}")
        exe = f"{remote}/pq"
        adb("push", str(args.executable.resolve()), exe)
        if shell(f"sha256sum {exe}").split() != [digest, exe]:
            raise ValueError("Executable transfer mismatch")
        shell(f"chmod 700 {exe}")
        report("Executable verified. Starting local proof run.")
        command = shlex.join([
            "env", "RAYON_NUM_THREADS=4", "RUST_MIN_STACK=16777216",
            "./pq", "run", args.pin, str(args.rounds), "public",
        ])
        status, peak_kib = stream(f"cd {remote} && umask 077 && exec {command}", report, args.rounds)
        report(f"program_exit_status={status}")
        if status == 0:
            pull_public(remote, args.output / "public", report)
            if args.peak_limit_mib is not None:
                report(f"observed_process_vm_hwm_kib={peak_kib if peak_kib is not None else 'na'} "
                       f"process_peak_limit_mib={args.peak_limit_mib}")
                if peak_kib is None:
                    raise ValueError("Missing or invalid process VmHWM measurement")
                if peak_kib > args.peak_limit_mib * 1024:
                    raise ValueError("Observed process VmHWM exceeds the requested budget")
        return status
    finally:
        # Only the validated, per-invocation mktemp directory belongs to this run.
        # Remove exactly the executable and known public outputs, even after a failed run.
        files = " ".join(f"public/{name}" for name in PUBLIC)
        shell(
            f"test ! -L {remote} && cd {remote} && test ! -L public && "
            f"rm -f pq {files} && "
            f"if test -d public; then rmdir public || exit 1; fi && "
            f"cd / && rmdir {remote}"
        )
        report("Removed temporary handset files.")


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("executable", type=Path, help="Stripped Android arm64 executable")
    parser.add_argument("output", type=Path, help="New host directory for pixel.log and public/")
    parser.add_argument("--pin", required=True, help="Independently supplied circuit pin")
    parser.add_argument("--rounds", type=int, choices=range(1, 11), default=1)
    parser.add_argument("--model", default="Pixel 6",
                        help="Exact ro.product.model required before transfer (default Pixel 6)")
    parser.add_argument("--max-mem-kib", type=int,
                        help="Refuse handsets reporting a higher MemTotal in KiB before transfer")
    parser.add_argument("--peak-limit-mib", type=int,
                        help="Check the observed process VmHWM budget in MiB after retrieval")
    args = parser.parse_args(argv)
    if not re.fullmatch(r"[0-9a-f]{64}", args.pin):
        parser.error("--pin requires exactly 64 lowercase hexadecimal characters")
    if not args.model or args.model != args.model.strip() or not args.model.isprintable():
        parser.error("--model requires a nonempty exact model name")
    for name in ("max_mem_kib", "peak_limit_mib"):
        value = getattr(args, name)
        if value is not None and value <= 0:
            parser.error(f"--{name.replace('_', '-')} must be a positive integer")
    try:
        digest = executable_digest(args.executable)
        args.output = args.output.absolute()
        args.output.mkdir(mode=0o700)
    except (OSError, ValueError) as error:
        parser.error(str(error))
    with (args.output / "pixel.log").open("x", encoding="utf-8") as log:
        def report(line):
            print(line, file=log, flush=True)
            print(line, flush=True)

        status = 1
        try:
            status = run(args, digest, report)
        except KeyboardInterrupt:
            status = 130
            report("Run interrupted.")
        except (OSError, RuntimeError, ValueError, subprocess.TimeoutExpired) as error:
            report(f"Run failed. {error}")
        finally:
            report(f"exit_status={status}")
        return status


if __name__ == "__main__":
    # Ensure ordinary cancellation goes through the same cleanup as Ctrl-C.
    signal.signal(signal.SIGTERM, signal.default_int_handler)
    signal.signal(signal.SIGHUP, signal.default_int_handler)
    sys.exit(main())
