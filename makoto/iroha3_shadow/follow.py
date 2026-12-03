"""Feed read-only Kura file ranges to the checked Makoto header follower."""

import argparse
from contextlib import ExitStack, contextmanager, suppress
import os
from pathlib import Path
import stat
import subprocess
import time

HERE = Path(__file__).resolve().parent
DEFAULT_BINARY = HERE / "target/debug/iroha3_shadow"
ERRORS = {
    2: "missing input or invalid genesis pin",
    3: "invalid durable marker",
    4: "height regression or overflow",
    5: "invalid, evicted or omitted block extent",
    6: "invalid frame, checksum, header or payload commitment",
    7: "genesis, ancestry, height or hash journal mismatch",
    8: "computed tip differs from the durable marker",
}


def open_regular(path):
    """Read only regular files, refusing a substituted symlink or blocking FIFO."""
    fd = os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
    try:
        if not stat.S_ISREG(os.fstat(fd).st_mode):
            raise ValueError(f"expected a regular file at {path}")
        return os.fdopen(fd, "rb", buffering=0)
    except BaseException:
        os.close(fd)
        raise


def chunks(stream, offset, size):
    """Read an exact extent in bounded pieces without touching the writer's cursor."""
    while size:
        part = os.pread(stream.fileno(), min(size, 65536), offset)
        if not part:
            raise ValueError(f"short journal or block read at offset {offset}")
        yield part
        size -= len(part)
        offset += len(part)


def marker_bytes(store):
    with open_regular(store / "blocks.count.norito") as marker:
        data = marker.read(1025)
    if not 0 < len(data) <= 1024:
        raise ValueError("invalid Kura marker size")
    return data


@contextmanager
def process(command, genesis):
    """Keep one Makoto tip in memory across successive marker publications."""
    if len(genesis) != 32 or not genesis[-1] & 1:
        raise ValueError("supply a marked 32-byte genesis header hash")
    with subprocess.Popen(command, stdin=subprocess.PIPE, stdout=subprocess.PIPE) as child:
        interrupted = False
        try:
            child.stdin.write(genesis)
            yield child
        except BrokenPipeError:
            # A refused frame can close the input before the last chunk is sent.
            # Report the decoder's reason below.
            interrupted = True
        finally:
            with suppress(BrokenPipeError):
                child.stdin.close()
        code = child.wait()
        if code:
            raise ValueError(ERRORS.get(code, f"Makoto exited with status {code}"))
        if interrupted:
            raise ValueError("Makoto input closed before observation completed")


def observe(child, store, marker, previous):
    """Serve only the index, hash and data reads requested by the Makoto executable."""
    height, digest = previous
    child.stdin.write(len(marker).to_bytes(2, "little") + marker)
    with ExitStack() as stack:
        files = {}

        def journal(name):
            if name not in files:
                files[name] = stack.enter_context(open_regular(store / name))
            return files[name]

        if height:
            old = b"".join(chunks(journal("blocks.hashes"), (height - 1) * 32, 32))
            if old != digest:
                raise ValueError("previously observed journal tip changed, restart from genesis")
        expecting_data = False
        while True:
            child.stdin.flush()
            line = child.stdout.readline(512)
            if not line:
                code = child.wait()
                raise ValueError(ERRORS.get(code, f"Makoto stopped before reporting a tip ({code})"))
            parts = line.split()
            if parts[:1] == [b"index"] and len(parts) == 2 and not expecting_data:
                if int(parts[1]) != height + 1:
                    raise ValueError("nonsequential index request")
                for name, width in (("blocks.index", 16), ("blocks.hashes", 32)):
                    child.stdin.writelines(chunks(journal(name), height * width, width))
                expecting_data = True
            elif parts[:1] == [b"data"] and len(parts) == 3 and expecting_data:
                start, length = map(int, parts[1:])
                if start < 0 or not 41 < length <= 41 + 64 * 1024**2:
                    raise ValueError("out-of-range block request")
                child.stdin.writelines(chunks(journal("blocks.data"), start, length))
                height += 1
                expecting_data = False
            elif parts[:1] == [b"tip"] and len(parts) == 34 and not expecting_data:
                if int(parts[1]) != height:
                    raise ValueError("inconsistent reported height")
                digest = bytes(map(int, parts[2:]))
                for name, stream in files.items():
                    if not os.path.samestat(os.fstat(stream.fileno()), (store / name).lstat()):
                        raise ValueError(f"{name} replaced during observation, restart from genesis")
                return height, digest
            else:
                raise ValueError(f"unexpected Makoto response {line!r}")


def follow(command, store, genesis, watch):
    """Report only fully processed marker snapshots, leaving unpublished tails unread."""
    tip = (0, bytes(32))
    previous = None
    with process(command, genesis) as child:
        while True:
            marker = marker_bytes(store)
            if marker != previous:
                tip = observe(child, store, marker, tip)
                print(f"observed_header height={tip[0]} hash={tip[1].hex()}", flush=True)
                previous = marker
            if not watch:
                return
            time.sleep(1)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--store", type=Path, required=True, help="directory containing blocks.count.norito")
    parser.add_argument("--genesis", required=True, help="independently pinned genesis header hash in hex")
    parser.add_argument("--binary", type=Path, default=DEFAULT_BINARY)
    parser.add_argument("--follow", action="store_true", help="keep reading newly published markers")
    args = parser.parse_args()
    try:
        follow([args.binary.resolve()], args.store, bytes.fromhex(args.genesis), args.follow)
    except (OSError, ValueError, OverflowError) as exc:
        parser.exit(1, f"shadow stopped: {exc}\n")


if __name__ == "__main__":
    main()
