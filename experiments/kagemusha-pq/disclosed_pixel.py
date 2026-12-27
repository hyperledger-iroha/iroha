#!/usr/bin/env python3
"""Measure the bounded, publicly disclosed history experiment on one USB phone.

This research profile reveals transaction history. Use only fresh test allocations.
The separate private recursive wallet has its own runner and evidence format.
"""

import argparse
from dataclasses import dataclass
from pathlib import Path
import re
import secrets
import shlex
import signal
import subprocess
import sys
import tempfile

import pixel


@dataclass(frozen=True)
class Profile:
    """Fixed by the entry point. Neither the executable nor its output selects a profile."""

    program: str
    wrapper: str
    native: str


DISCLOSED = Profile("disclosed", "profile=disclosed_history private=false workers=4",
                    "profile=disclosed_v1 workers=4 private_proof=false")


ANCHORS = ("pins.bin", "scope.bin", "grant.bin")
BOUNDS = {
    "pins.bin": (7808, 7808),
    "scope.bin": (32, 32),
    "grant.bin": (1, 36864),
    **{f"{name}.bin": (1, 10033) for name in (
        "request1", "payment1", "credit1", "request2", "payment2", "credit2", "exit0", "exit1"
    )},
}


def manifest(remote):
    """Check fixed filenames and bounds before pulling anything off the phone."""
    directory = f"{remote}/out"
    pixel.shell(f"test -d {directory} && test ! -L {directory}")
    files = {}
    for name, (minimum, maximum) in BOUNDS.items():
        src = f"{directory}/{name}"
        size = pixel.shell(f"test -f {src} && test ! -L {src} && stat -c %s {src}")
        if not re.fullmatch(r"[1-9][0-9]{0,4}", size) or not minimum <= int(size) <= maximum:
            raise ValueError(f"Invalid public file length for {name}")
        checksum = pixel.shell(f"sha256sum {src}").split()
        if len(checksum) != 2 or checksum[1] != src or not re.fullmatch(r"[0-9a-f]{64}", checksum[0]):
            raise ValueError(f"Invalid public file checksum for {name}")
        files[name] = (int(size), checksum[0])
    return files


def pull(remote, directory, files, report):
    """Verify the host copy and derive the three fresh verifier inputs from it."""
    directory.mkdir(mode=0o700)
    digests = {}
    for name, (size, digest) in files.items():
        dst = directory / name
        pixel.adb("pull", f"{remote}/out/{name}", str(dst))
        if (dst.is_symlink() or not dst.is_file() or dst.stat().st_size != size
                or (actual := pixel.sha256(dst)) != digest):
            raise ValueError(f"Transfer mismatch for {name}")
        digests[name] = actual
        report(f"verified public/{name} bytes={size} sha256={actual}")
    return tuple(digests[name] for name in ANCHORS)


def execute(remote, report, operation, *arguments, profile=DISCLOSED):
    """Require the selected native profile, one exact completion marker and a clean exit."""
    markers = []
    profiles = []

    def native(line):
        report(line)
        if line.startswith("profile="):
            profiles.append(line)
        if line.startswith(f"{operation}_ok="):
            markers.append(line)

    report(f"{operation}_begin=true")
    argv = ["env", "RAYON_NUM_THREADS=4", "RUST_MIN_STACK=16777216",
            f"./{profile.program}", operation, *arguments]
    status, _ = pixel.stream(f"cd {remote} && umask 077 && exec {shlex.join(argv)}", native)
    report(f"{operation}_exit_status={status}")
    if status or profiles != [profile.native] or markers != [f"{operation}_ok=true"]:
        raise RuntimeError(f"Unsuccessful or incomplete {operation}")


def run(args, digest, directory, report, *, profile=DISCLOSED):
    if pixel.shell("getprop ro.product.model") != args.model:
        raise ValueError("USB handset does not match the selected model")
    api = pixel.shell("getprop ro.build.version.sdk")
    memory = re.fullmatch(r"MemTotal:\s+([1-9][0-9]*)\s+kB",
                          pixel.shell("grep '^MemTotal:' /proc/meminfo"))
    if not re.fullmatch(r"[1-9][0-9]{1,2}", api) or memory is None:
        raise ValueError("Invalid Android API or MemTotal")
    report(f"{args.model} api={api} MemTotal={memory[1]} kB")
    report(profile.wrapper)
    report(f"executable_sha256={digest}")
    prefix = f"/data/local/tmp/kagemusha-{profile.program}-" + secrets.token_hex(8) + "."
    remote = pixel.shell(f"umask 077 && mktemp -d {prefix}XXXXXXXX")
    if not re.fullmatch(re.escape(prefix) + r"[A-Za-z0-9]{8}", remote):
        raise ValueError("Unexpected temporary directory")
    try:
        exe = f"{remote}/{profile.program}"
        pixel.shell(f"chmod 700 {remote}")
        pixel.push_checked(args.executable.resolve(), exe, digest)
        pixel.shell(f"chmod 700 {exe}")
        execute(remote, report, "run", "out", profile=profile)
        files = manifest(remote)
        anchors = pull(remote, directory, files, report)
        execute(remote, report, "verify", "out", *anchors, profile=profile)
        if manifest(remote) != files:
            raise ValueError("Public records changed during verification")
        execute(remote, report, "stress", profile=profile)
    finally:
        # Never recurse through unexpected files or follow a substituted directory.
        outputs = " ".join(f"out/{name}" for name in BOUNDS)
        pixel.shell(
            f"test ! -L {remote} && cd {remote} && test ! -L out && "
            f"rm -f {profile.program} {outputs} && "
            f"if test -d out; then rmdir out || exit 1; fi && cd / && rmdir {remote}"
        )
        report("Removed temporary handset files.")


def main(argv=None, *, profile=DISCLOSED, description=__doc__):
    parser = argparse.ArgumentParser(description=description)
    parser.add_argument("executable", type=Path, help="Stripped arm64 Android research executable")
    parser.add_argument("output", type=Path, help="New directory for pixel.log and public/")
    parser.add_argument("--model", default="Pixel 6", help="Exact Android model name")
    args = parser.parse_args(argv)
    if not args.model or args.model != args.model.strip() or not args.model.isprintable():
        parser.error("--model requires a nonempty exact model name")
    try:
        digest = pixel.executable_digest(args.executable)
        args.output = args.output.absolute()
        args.output.mkdir(mode=0o700)
    except (ValueError, OSError) as error:
        parser.error(str(error))
    with (args.output / "pixel.log").open("x", encoding="utf-8") as log:
        def report(line):
            print(line, file=log, flush=True)
            print(line, flush=True)

        status = 1
        try:
            # Publish only after the new process verified the original export,
            # the standalone stress run succeeded and phone cleanup completed.
            with tempfile.TemporaryDirectory(dir=args.output) as scratch:
                directory = Path(scratch) / "public"
                run(args, digest, directory, report, profile=profile)
                directory.rename(args.output / "public")
            status = 0
        except KeyboardInterrupt:
            status = 130
            report("Run interrupted.")
        except (OSError, ValueError, RuntimeError, subprocess.TimeoutExpired) as error:
            report(f"Run failed. {error}")
        finally:
            report(f"exit_status={status}")
        return status


if __name__ == "__main__":
    signal.signal(signal.SIGTERM, signal.default_int_handler)
    signal.signal(signal.SIGHUP, signal.default_int_handler)
    sys.exit(main())
