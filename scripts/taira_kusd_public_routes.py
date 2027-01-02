"""Read-only public identity checks for the five incumbent Taira HTTPS origins."""

import http.client
import json
import ssl
import time

import taira_kusd_capacity as c


HOST = "taira.sora.org"
TARGET = "x86_64-unknown-linux-gnu"
CA_BUNDLE = "/etc/ssl/certs/ca-certificates.crt"
STATUS = "/status"
PUZZLE = "/v1/accounts/faucet/puzzle"
TIMEOUT = 8
# One observation repeats requests without an answer until this many seconds after its start, with a pause in between.
PATIENCE = 120
PAUSE = 5
MAX_BODY = 2 * c.MIB


def _authority(port):
    c.require(port in c.ROUTES, "unknown public endpoint")
    return HOST if port == "443" else f"{HOST}:{port}"


def route_sha256(port, commit):
    """Stable public projection. Does not hash proxy files or attest upstream addresses."""
    c.digest(commit, "incumbent revision", 40)
    return c.canonical_sha256({
        "schema": "tonswap.taira-dual.public-route.v1",
        "origin": "https://" + _authority(port),
        "network_id": c.NETWORKS[c.ROUTES[port]],
        "chain_discriminant": 369,
        "git_commit_sha": commit,
        "target_triple": TARGET,
    })


def expected_routes(routes):
    """Build capacity rows from independently approved running revision pins."""
    c.fields(routes, c.ROUTES, "public revision")
    rows = {port: dict(network_id=c.NETWORKS[group], route_sha256=route_sha256(port, routes[port]))
            for port, group in c.ROUTES.items()}
    c.require(len({routes[p] for p, g in c.ROUTES.items() if g == "catalog8"}) == 1,
              "inconsistent Catalog8 revisions")
    return rows


def _invalid_constant(_):
    raise ValueError("non-finite JSON constant")


def _get(context, port, path):
    authority = _authority(port)
    c.require(path in (STATUS, PUZZLE), "unexpected public path")
    c.require(context.verify_mode == ssl.CERT_REQUIRED and context.check_hostname is True,
              "public TLS verification disabled")
    start = time.monotonic()
    connection = http.client.HTTPSConnection(HOST, int(port), context=context, timeout=TIMEOUT)
    label = authority + path
    try:
        connection.request("GET", path, headers={
            "Host": authority, "Accept": "application/json", "Accept-Encoding": "identity",
            "Connection": "close", "Cache-Control": "no-cache",
        })
        with connection.getresponse() as response:
            if response.status == 429 or 500 <= response.status <= 599:
                raise ConnectionError(f"unexpected HTTP status at {label}")
            c.require(response.status == 200, f"unexpected HTTP status at {label}")
            body = response.read(MAX_BODY + 1)
            c.require(len(body) <= MAX_BODY, f"oversize response at {label}")
            if response.length not in (None, 0):
                raise ConnectionError(f"incomplete response at {label}")
    finally:
        connection.close()
    if time.monotonic() - start >= TIMEOUT:
        raise TimeoutError(f"public probe timed out at {label}")
    obj = json.loads(body.decode("utf-8"), object_pairs_hook=c.unique, parse_constant=_invalid_constant)
    c.require(type(obj) is dict, f"expected JSON object at {label}")
    return obj


def _ask(context, port, path, deadline):
    """Repeat a request only as long as the network gives no answer.

    A lost connection, a timeout and the statuses 429 and 5xx say nothing about the network, and some of these checks
    follow hours of work. Every complete answer counts the first time, and so does a certificate that does not fit.
    """
    while True:
        try:
            return _get(context, port, path)
        except (OSError, http.client.IncompleteRead) as error:
            if (isinstance(error, ssl.SSLError) and not isinstance(error, ssl.SSLEOFError)
                    or time.monotonic() + PAUSE + TIMEOUT > deadline):
                raise
        time.sleep(PAUSE)


def _observe(sample, routes, before):
    expected = expected_routes(routes)
    c.preservation(sample["incumbents"], sample)
    c.require(expected == sample["incumbents"]["routes"], "unapproved public route identity")
    floors = {"443": min(sample["heights"][name] for name, (group, _) in c.INCUMBENTS.items()
                         if group == "native")}
    for i in range(1, 5):
        floors[str(9440 + i)] = sample["heights"][f"taira-public-catalog8-validator-{i}.service"]
    if before is not None:
        c.fields(before, ("routes", "heights"), "prior public observation")
        c.fields(before["heights"], c.ROUTES, "prior public heights")
        c.require(before["routes"] == expected, "prior public routes differ")
        for port in c.ROUTES:
            floors[port] = max(floors[port], c.count(before["heights"][port], "prior public height"))

    # Use a fixed public trust store. No proxy, cookie store, client credentials or TLS key log.
    context = ssl.SSLContext(ssl.PROTOCOL_TLS_CLIENT)
    context.load_verify_locations(cafile=CA_BUNDLE)
    rows, heights = {}, {}
    deadline = time.monotonic() + PATIENCE
    for port, group in c.ROUTES.items():
        status = _ask(context, port, STATUS, deadline)
        build = status.get("build")
        c.require(type(build) is dict and build.get("git_commit_sha") == routes[port]
                  and build.get("target_triple") == TARGET, f"public build mismatch on {port}")
        height = c.count(status.get("blocks"), f"public height on {port}")
        c.require(height >= floors[port], f"public height regressed on {port}")
        puzzle = _ask(context, port, PUZZLE, deadline)
        c.require(puzzle.get("network_id") == c.NETWORKS[group]
                  and c.count(puzzle.get("chain_discriminant"), "discriminant") == 369,
                  f"public network mismatch on {port}")
        rows[port] = dict(network_id=puzzle["network_id"],
                          route_sha256=route_sha256(port, build["git_commit_sha"]))
        heights[port] = height
    c.require(rows == expected, "public identity changed during observation")
    return {"routes": rows, "heights": heights}


def observe(sample, routes):
    """Check approved capacity sample and public revision pins. Raise on any failure."""
    return _observe(sample, routes, None)


def recheck(sample, routes, before):
    """Repeat the entire check with a previous observation as an additional height floor."""
    c.require(before is not None, "missing prior public observation")
    return _observe(sample, routes, before)
