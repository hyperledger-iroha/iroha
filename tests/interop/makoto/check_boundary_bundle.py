"""Compare the native Torii reader with an original Rust epoch-boundary bundle and preimage."""

import argparse
from contextlib import contextmanager
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path
import os
import shutil
import subprocess
import tempfile
from threading import Thread

ROOT = Path(__file__).resolve().parents[3]
DRIVER = """mod boundary_read;
fn main() -> u8 uses io {
    let code = probe(&mut scratch_bytes(65536), &mut scratch_bytes(65536));
    code
}
fn probe(output: &mut [u8], expected: &mut [u8]) -> u8 uses io {
    let got = boundary_read::fetch(REQUESTED_HEIGHT, &mut output);
    let n = match got { Some(v) => v, None => { return 1; } };
    let name = b"boundary.result";
    let fd = os_open(&name, name.len(), 0);
    if fd < 0 { return 2; }
    let mut i: usize = 0;
    while i < n decreases n - i {
        let read = os_read(fd, &mut expected, i, n - i);
        if read <= 0 { return 2; }
        i += read as usize;
    }
    let mut extra = [0u8; 1];
    let eof = os_read(fd, &mut extra, 0, 1);
    let closed = os_close(fd);
    if eof != 0 || closed != 0 { return 2; }
    i = 0;
    while i < n decreases n - i {
        if output[i] != expected[i] { return 2; }
        i += 1;
    }
    0
}
"""


@contextmanager
def response(bundle, mode, height):
    class Server(BaseHTTPRequestHandler):
        protocol_version = "HTTP/1.1"

        def log_message(self, *args):
            pass

        def do_GET(self):
            if self.path != f"/v1/bridge/finality/bundle/{height}" or self.headers["Accept"] != "application/x-norito":
                self.send_error(400)
                return
            self.send_response(200)
            self.send_header("Content-Type", "application/x-norito")
            self.send_header("Connection", "close")
            if mode == "oversize":
                self.send_header("Content-Length", str(67108865))
                self.end_headers()
                return
            if mode == "fixed" or mode == "corrupt":
                self.send_header("Content-Length", str(len(bundle)))
                self.end_headers()
                self.wfile.write(bundle if mode == "fixed" else bundle[:-1] + bytes([bundle[-1] ^ 1]))
                return
            self.send_header("Transfer-Encoding", "chunked")
            self.end_headers()
            # Keep the small fixture fragmented. A full-size response uses HTTP-sized chunks.
            width = 16385 if len(bundle) > 1024 * 1024 else 129
            for i in range(0, len(bundle), width):
                chunk = bundle[i:i + width]
                self.wfile.write(f"{len(chunk):x}\r\n".encode() + chunk + b"\r\n")
            self.wfile.write(b"0\r\n\r\n" if mode == "chunked" else b"0\r\n")

    with ThreadingHTTPServer(("127.0.0.1", 0), Server) as server:
        thread = Thread(target=server.serve_forever, daemon=True)
        thread.start()
        try:
            yield f"http://127.0.0.1:{server.server_port}"
        finally:
            server.shutdown()
            thread.join()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("history", type=Path, help="directory containing bundle-HEIGHT.nrt and boundary.result")
    parser.add_argument("--height", type=int, default=3, help="height of the Rust Torii bundle (default 3)")
    parser.add_argument("--makoto-root", type=Path, default=ROOT.parent / "makoto")
    parser.add_argument("--kamotsu", type=Path, help="checked-native Kamotsu compiler")
    args = parser.parse_args()
    if not 1 <= args.height <= (1 << 64) - 1:
        parser.error("--height must be a positive u64")
    lib = args.makoto_root.resolve() / "libraries"
    bundle = (args.history / f"bundle-{args.height}.nrt").read_bytes()
    with tempfile.TemporaryDirectory(prefix="makoto-boundary-http-") as tmp:
        work = Path(tmp)
        (work / "src").mkdir()
        for name in ("boundary_read.mkt", "boundary_read.spec.mkt"):
            shutil.copyfile(ROOT.parent / "iroha-makoto/bins/iroha3_peer/src" / name, work / "src" / name)
        (work / "src/main.mkt").write_text(DRIVER.replace("REQUESTED_HEIGHT", str(args.height)))
        (work / "Kamotsu.toml").write_text(
            '[package]\nname = "boundary_probe"\nversion = "0.1.0"\nedition = "2027"\n'
            '[toolchain]\nmakoto = "0.1.0"\n[capabilities]\nio = true\n[dependencies]\n'
            + "".join(f'{name} = {{ path = "{os.path.relpath(lib / name, work.resolve())}" }}\n' for name in ("norito", "iroha")))
        shutil.copyfile(args.history / "boundary.result", work / "boundary.result")
        compiler = args.kamotsu or args.makoto_root / "target/release/kamotsu"
        subprocess.run([compiler, "--package", work, "build"], check=True)
        for mode in ("fixed", "chunked", "corrupt", "truncated", "oversize"):
            with response(bundle, mode, args.height) as origin:
                run = subprocess.run([work / "target/debug/boundary_probe", *(["-"] * 6), origin],
                                     cwd=work, timeout=45)
            expected = 0 if mode in ("fixed", "chunked") else 1
            if run.returncode != expected:
                raise RuntimeError(f"{mode} returned {run.returncode}, expected {expected}")
            print(f"Passed {mode} response.", flush=True)


if __name__ == "__main__":
    main()
