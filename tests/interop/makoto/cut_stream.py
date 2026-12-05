"""Disconnect a disposable loopback TCP stream after a measured partial delivery."""

import select
import socket
import threading


def binary_frame_size(prefix):
    """Read the advertised length of the first large unmasked server data frame."""
    offset = 0
    while len(prefix) - offset >= 2:
        first, size = prefix[offset:offset + 2]
        offset += 2
        if first in (0x89, 0x8A) and size <= 125:
            offset += size
            continue
        if first == 0x82 and size == 127 and len(prefix) - offset >= 8:
            return int.from_bytes(prefix[offset:offset + 8], "big")
        break
    raise ValueError("the first interrupted data frame lacks a complete 64-bit binary frame header")


class CutStream:
    """Forward one connection until the test has inspected an incomplete block."""

    def __init__(self, upstream, *, websocket_upgrade=False):
        self.upstream = upstream
        self.armed = threading.Event()
        self.partial = threading.Event()
        self.release = threading.Event()
        self.stopped = threading.Event()
        self.bytes_after_arm = 0
        self.prefix = bytearray()
        self.failure = None
        self.upgrade = bytearray() if websocket_upgrade else None

    def payload(self, data):
        """Return the offset past any remaining HTTP/1.1 upgrade headers."""
        if self.upgrade is None:
            return 0
        old_size = len(self.upgrade)
        self.upgrade.extend(data)
        end = self.upgrade.find(b"\r\n\r\n")
        if end < 0:
            if len(self.upgrade) > 16384:
                raise ValueError("stock upgrade headers exceed the fixture bound")
            return len(data)
        if end > 16384 or not self.upgrade.startswith(b"HTTP/1.1 101 "):
            raise ValueError("the stock validator refused the WebSocket upgrade")
        self.upgrade = None
        return end + 4 - old_size

    def __enter__(self):
        self.listener = socket.socket()
        self.listener.bind(("127.0.0.1", 0))
        self.listener.listen(1)
        self.listener.settimeout(0.25)
        self.origin = f"http://127.0.0.1:{self.listener.getsockname()[1]}"
        self.worker = threading.Thread(target=self.forward)
        self.worker.start()
        return self

    def __exit__(self, kind, value, trace):
        self.stopped.set()
        self.release.set()
        self.worker.join(timeout=15)
        self.listener.close()
        if self.worker.is_alive():
            raise RuntimeError("loopback stream did not close")
        if kind is None and self.failure is not None:
            raise self.failure

    def forward(self):
        try:
            while not self.stopped.is_set():
                try:
                    downstream, _ = self.listener.accept()
                    break
                except TimeoutError:
                    continue
            else:
                return
            # Refuse all subsequent connections to this origin. The native
            # reader must use its configured second validator after the cut.
            self.listener.close()
            with downstream, socket.create_connection(self.upstream, timeout=10) as upstream:
                downstream.settimeout(10)
                routes = {upstream: downstream, downstream: upstream}
                while not self.stopped.is_set():
                    ready, _, _ = select.select(list(routes), [], [], 0.25)
                    for source in ready:
                        data = source.recv(65536)
                        if not data:
                            return
                        if source is upstream and self.armed.is_set():
                            start = self.payload(data)
                            data = data[:start + 65536 - self.bytes_after_arm]
                            part = data[start:]
                            self.bytes_after_arm += len(part)
                            self.prefix.extend(part[:512 - len(self.prefix)])
                        routes[source].sendall(data)
                        if self.bytes_after_arm == 65536:
                            self.partial.set()
                            self.release.wait()
                            return
        except (OSError, ValueError) as error:
            if not self.stopped.is_set():
                self.failure = error
        finally:
            self.partial.set()
