#!/usr/bin/env python3
"""Run the local PQ experiment on one USB Android handset without installing an app.

Memory limits check observations on physical hardware. No device memory is simulated.
"""

import argparse
import hashlib
import os
from pathlib import Path
import re
import secrets
import shlex
import signal
import stat
import struct
import subprocess
import sys
import tempfile


PUBLIC = tuple(
    f"{name}.bin" for name in (
        "pins", "grant", "request1", "payment1", "credit1",
        "request2", "payment2", "credit2", "exit0", "exit1",
    )
)
MAX_PUBLIC = 2 * 1024 * 1024
MAX_SETUP = 512 * 1024
MAX_COLUMNS = 64 * 1024 * 1024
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


def pinned_blob(path, expected, name, limit, size):
    """Authenticate a bounded snapshot before opening any USB session."""
    if path is None and expected is None:
        return None
    if path is None or expected is None:
        raise ValueError(f"--{name} and --{name}-sha384 must be supplied together")
    if not re.fullmatch(r"[0-9a-f]{96}", expected):
        raise ValueError(f"--{name}-sha384 requires exactly 96 lowercase hexadecimal characters")
    flags = os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK
    with os.fdopen(os.open(path, flags), "rb") as source:
        info = os.fstat(source.fileno())
        if not stat.S_ISREG(info.st_mode):
            raise ValueError(f"Expected a regular public {name} file")
        if not 0 < info.st_size <= limit:
            raise ValueError(f"Public {name} must be nonempty and at most {size}")
        data = source.read(info.st_size + 1)
    if len(data) != info.st_size:
        raise ValueError(f"Public {name} size changed while reading")
    if hashlib.sha384(data).hexdigest() != expected:
        raise ValueError(f"Public {name} SHA-384 mismatch")
    return data


def pinned_setup(path, expected):
    return pinned_blob(path, expected, "setup", MAX_SETUP, "512 KiB")


def pinned_columns(path, expected, setup, *, prover=False):
    if prover and path is None and expected is None:
        raise ValueError("--prover-columns requires --columns and --columns-sha384")
    if setup is None and (path is not None or expected is not None):
        raise ValueError("Public columns require --setup and --setup-sha384")
    return pinned_blob(path, expected, "columns", MAX_COLUMNS, "64 MiB")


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


def push_checked(source, destination, digest):
    adb("push", str(source), destination)
    if shell(f"sha256sum {destination}").split() != [digest, destination]:
        raise ValueError("USB transfer SHA-256 mismatch")


def stream(command, report, rounds=None):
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
                if rounds is not None and line.startswith("stage="):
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


def public_manifest(remote):
    """Fingerprint bounded public files between runs, outside the timed stages."""
    directory = f"{remote}/public"
    shell(f"test -d {directory} && test ! -L {directory}")
    manifest = {}
    for name in PUBLIC:
        src = f"{directory}/{name}"
        size = shell(f"test -f {src} && test ! -L {src} && stat -c %s {src}")
        if not size.isdecimal() or not 0 < int(size) <= MAX_PUBLIC:
            raise ValueError(f"Invalid public file length for {name}")
        checksum = shell(f"sha256sum {src}").split()
        if len(checksum) != 2 or checksum[1] != src or not re.fullmatch(r"[0-9a-f]{64}", checksum[0]):
            raise ValueError(f"Invalid public file checksum for {name}")
        manifest[name] = (int(size), checksum[0])
    return manifest


def pull_public(remote, destination, report, expected=None):
    manifest = public_manifest(remote)
    if expected is not None and expected != manifest:
        raise ValueError("Public records changed during verification")
    destination.mkdir(mode=0o700)
    for name, (size, digest) in manifest.items():
        src = f"{remote}/public/{name}"
        dst = destination / name
        try:
            adb("pull", src, str(dst))
            if (dst.is_symlink() or not dst.is_file() or dst.stat().st_size != size
                    or sha256(dst) != digest):
                raise ValueError(f"Transfer mismatch for {name}")
        except BaseException:
            dst.unlink(missing_ok=True)
            raise
        report(f"verified public/{name} bytes={size} sha256={digest}")


def run(args, digest, setup, columns, report):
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
        push_checked(args.executable.resolve(), exe, digest)
        def stage(name, data, pin):
            # Send the authenticated snapshot even if the original path changes.
            with tempfile.NamedTemporaryFile(dir=args.output) as snapshot:
                snapshot.write(data)
                snapshot.flush()
                push_checked(snapshot.name, f"{remote}/{name}", hashlib.sha256(data).hexdigest())
            report(f"verified {name} bytes={len(data)} sha384={pin}")
            return (name, pin)

        setup_args = stage("setup.bin", setup, args.setup_sha384) if setup is not None else ()
        cache_args = stage("columns.bin", columns, args.columns_sha384) if columns is not None else ()
        if args.prover_columns:
            report("prover_columns=true")
        shell(f"chmod 700 {exe}")
        report("Executable verified. Starting local proof run.")

        def command(*operation, extra=()):
            argv = ["env", "RAYON_NUM_THREADS=4", "RUST_MIN_STACK=16777216",
                    "./pq", *operation, "public", *setup_args, *extra]
            return f"cd {remote} && umask 077 && exec {shlex.join(argv)}"

        prover = command("run", args.pin, str(args.rounds), extra=cache_args if args.prover_columns else ())
        status, peak_kib = stream(prover, report, args.rounds)
        report(f"program_exit_status={status}")
        original = public_manifest(remote) if status == 0 and cache_args else None
        if status == 0 and setup is not None:
            report("verifier_begin=true")
            status, _ = stream(command("verify", args.pin), report)
            report(f"verifier_exit_status={status}")
        if status == 0 and cache_args:
            if public_manifest(remote) != original:
                raise ValueError("Public records changed before cached verification")
            report("cached_verifier_begin=true")
            status, _ = stream(command("verify", args.pin, extra=cache_args), report)
            report(f"cached_verifier_exit_status={status}")
        if status == 0:
            pull_public(remote, args.output / "public", report, original)
            if args.peak_limit_mib is not None:
                report(f"process=prover observed_process_vm_hwm_kib={peak_kib if peak_kib is not None else 'na'} "
                       f"process_peak_limit_mib={args.peak_limit_mib}")
                if peak_kib is None:
                    raise ValueError("Missing or invalid process VmHWM measurement")
                if peak_kib > args.peak_limit_mib * 1024:
                    raise ValueError("Observed process VmHWM exceeds the requested budget")
        return status
    finally:
        # Only the validated, per-invocation mktemp directory belongs to this run.
        # Remove only this invocation's known inputs and public outputs.
        inputs = "pq setup.bin" if setup is not None else "pq"
        if columns is not None:
            inputs += " columns.bin"
        files = " ".join(f"public/{name}" for name in PUBLIC)
        shell(
            f"test ! -L {remote} && cd {remote} && test ! -L public && "
            f"rm -f {inputs} {files} && "
            f"if test -d public; then rmdir public || exit 1; fi && "
            f"cd / && rmdir {remote}"
        )
        report("Removed temporary handset files.")


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("executable", type=Path, help="Stripped Android arm64 executable")
    parser.add_argument("output", type=Path, help="New host directory for pixel.log and public/")
    parser.add_argument("--pin", required=True, help="Independently supplied circuit pin")
    parser.add_argument("--setup", type=Path,
                        help="Public setup file for proving and fresh-process verification")
    parser.add_argument("--setup-sha384", help="Independent SHA-384 pin for --setup")
    parser.add_argument("--columns", type=Path, help="Optional public columns for a second fresh verifier")
    parser.add_argument("--columns-sha384", help="Independent SHA-384 pin for --columns")
    parser.add_argument("--prover-columns", action="store_true",
                        help="Also use the pinned --columns during prover preparation")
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
        setup = pinned_setup(args.setup, args.setup_sha384)
        columns = pinned_columns(args.columns, args.columns_sha384, setup, prover=args.prover_columns)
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
            status = run(args, digest, setup, columns, report)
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
