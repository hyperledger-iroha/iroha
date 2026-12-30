"""Check the four signed Torii origins from the OVH edge account.

The native dispatcher supplies the admitted inventory via an inherited descriptor.
No forwarding service or public DNS is involved. Bootstrap finality and public
readiness are checked separately by the coordinator.
"""
from __future__ import annotations

import http.client
import json
import re


def check_routes(request: dict) -> list[str]:
    """Require four distinct canonical loopback sockets serving this exact build."""
    if not isinstance(request, dict) or set(request) != {"origins", "commit"}:
        raise ValueError("invalid OVH route request")
    origins = request["origins"]
    commit = request["commit"]
    if (not isinstance(commit, str) or not re.fullmatch("[0-9a-f]{40}", commit)
            or not isinstance(origins, list) or len(origins) != 4):
        raise ValueError("invalid OVH validator cohort")
    ports = []
    for origin in origins:
        match = isinstance(origin, str) and re.fullmatch(r"http://127\.0\.0\.1:([1-9][0-9]{0,4})/", origin)
        if not match or int(match[1]) > 65535 or int(match[1]) in ports:
            raise ValueError("expected distinct loopback Torii origins")
        ports.append(int(match[1]))

    # Validate the whole request before opening any sockets. HTTPConnection
    # never follows redirects or consults HTTP_PROXY. Rust owns the deadline.
    for port in ports:
        connection = http.client.HTTPConnection("127.0.0.1", port, timeout=5)
        try:
            connection.request("GET", "/status", headers={
                "Host": "taira.sora.org", "Accept": "application/json", "Connection": "close",
            })
            response = connection.getresponse()
            if response.status != 200:
                raise ValueError("Torii status unavailable")
            raw = response.read(1048577)
            if len(raw) > 1048576:
                raise ValueError("Torii status exceeds limit")
            status = json.loads(raw)
            build = status.get("build") if isinstance(status, dict) else None
            if (not isinstance(build, dict) or build.get("git_commit_sha") != commit
                    or build.get("target_triple") != "x86_64-unknown-linux-gnu"):
                raise ValueError("Torii build differs from signed OVH deployment")
        finally:
            connection.close()
    return origins
