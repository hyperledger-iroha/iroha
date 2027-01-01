"""A stand-in for `iroha3d_taira`, `iroha` and `kagami` that tests only the rehearsal's own control flow.

It has no consensus, no signatures and no Norito. A run against it says nothing about Iroha.
"""
import fcntl
import hashlib
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
import os
from pathlib import Path
import signal
import sys
import time
import tomllib

LAYOUT, SCRIPTS = 0, ""  # The test writes 1 (former) or 2 (candidate) and the path of `scripts/` here.
sys.path.insert(0, SCRIPTS)
NAME, ARGS = Path(sys.argv[0]).name, sys.argv[1:]


def option(name, default=None):
    return ARGS[ARGS.index(name) + 1] if name in ARGS else default


def edit(root, change):
    """Update the shared ledger of the fake network under a lock."""
    with (root / "ledger.json").open("r+") as held:
        fcntl.flock(held, fcntl.LOCK_EX)
        ledger = json.load(held)
        result = change(ledger)
        held.seek(0)
        held.truncate()
        json.dump(ledger, held)
        return result


def add_block(ledger):
    ledger["blocks"].append(hashlib.sha256(ledger["blocks"][-1].encode()).hexdigest())


def write(path, text, mode=0o600):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(text)
    path.chmod(mode)


def new_identity():
    from taira_constants import network_id_from_genesis_hash
    return network_id_from_genesis_hash(os.urandom(31).hex() + "01") + "\n"


def kagami():
    if ARGS[0] == "keys":
        out = Path(option("--out-dir"))
        write(out / "public.key", "ed0120" + "AB" * 32 + "\n")
        write(out / "private.key", "secret\n")
    elif ARGS[0] == "sora-network":
        root, api = Path(option("--out-dir")), int(option("--base-api-port"))
        root.mkdir()
        write(root / "client.toml", f'torii_url = "http://127.0.0.1:{api}/"\npublic_key = "x"\nprivate_key_file = "y"\n')
        write(root / "genesis.expected_hash", new_identity())
        genesis = os.urandom(32).hex()
        write(root / "ledger.json", json.dumps({"blocks": [genesis], "money": {}, "routes": {}, "operator": None}))
        for peer in range(4):
            state, kura = root / f"state/peer{peer}", root / f"storage/peer{peer}"
            write(root / f"peer{peer}.toml", f'port = {api + peer}\n[kura]\nstore_dir = "{kura}"\n[sumeragi]\n'
                  f'records_dir = "{state}/sumeragi-records"\ninstallation_log = "{state}/sumeragi-installation.log"\n')
            write(state / "sumeragi-first-boot", "")
            write(root / f"runtime/taira-runtime-signers/peer{peer}.private_key", "k" * 71)
    else:
        root = Path(option("--expected-hash-out")).parent
        write(root / "genesis.expected_hash", new_identity())


def iroha():
    config = Path(option("--config"))
    if "seat-parliament" in ARGS:
        root, key = Path(option("--localnet-dir")), option("--sccp-operator-public-key")
        folder = root / "runtime/taira-parliament-citizens"
        rows = [{"account_id": f"citizen{i}", "client_config_file": f"citizen-{i:02}.client.toml"} for i in range(16)]
        write(folder / "citizens.json", json.dumps(
            {"citizenship_asset_id": "xor", "citizens": rows, "sccp_operator": key and "operator"}))
        for i in range(16):
            write(folder / f"citizen-{i:02}.client.toml", f'public_key = "citizen{i}"\nprivate_key_file = "k"\n')

        def found(ledger):
            ledger["money"].update({row["account_id"]: 1000 for row in rows})
            ledger["operator"] = key
            ledger["routes"] = {name: None for name in ("taira_eth_xor", *(("taira_ton_testnet_kusd",) if key else ()))}
        return edit(root, found)
    root = config.parents[2]
    signer = tomllib.loads(config.read_text())["public_key"]
    if "transfer" in ARGS:
        def move(ledger):
            amount = int(option("--quantity"))
            ledger["money"][option("--account")] -= amount
            ledger["money"][option("--to")] = ledger["money"].get(option("--to"), 0) + amount
            add_block(ledger)
        edit(root, move)
    elif "ping" in ARGS:
        for _ in range(int(option("--count", 1))):
            edit(root, add_block)
    elif "get" in ARGS:
        print(json.dumps({"id": "xor#a", "value": str(edit(root, lambda v: v["money"][option("--account")]))}))
    elif "info" in ARGS:
        print(json.dumps({"network_id": [1] * 32, "consensus_instance": [7] * 32, "current_generation": {
            "generation": 1, "committee_root": [9] * 32, "start_height": 1, "deadline_ms": 5}}))
    elif "routes" in ARGS:
        print(json.dumps([{"route_id": name, "network": {"network": name}, "revisions":
                           {"1": {"activation": {"activation": state, "detail": None}}} if state else {}}
                          for name, state in edit(root, lambda v: v["routes"]).items()]))
    elif "propose" in ARGS:
        for action in json.loads(Path(option("--actions")).read_text()):
            def enact(ledger, action=action):
                if signer != ledger["operator"]:
                    return "ParliamentBallotUnavailable"
                if action["action"] == "initialize_light_client":
                    ledger["client"] = True
                elif action["action"] == "activate_revision" and not ledger.get("client"):
                    return "the SCCP light client is not usable"
                else:
                    ledger["routes"]["taira_eth_xor"] = (
                        "staged" if action["action"] == "register_route" else "bidirectional")
                add_block(ledger)
            refusal = edit(root, enact)
            if refusal:
                sys.exit(refusal)


def daemon():
    path = Path(option("--config"))
    config = tomllib.loads(path.read_text())
    if "extends" in config:
        path = Path(config["extends"])
        config = {**tomllib.loads(path.read_text()), **config}
    root = path.parent
    kura = Path(config["kura"]["store_dir"])
    journal = kura / "blocks/canonical/blocks.hashes"
    records = Path(config["sumeragi"]["records_dir"])
    record = records / "aa/bb.record"
    snapshot = Path(config.get("snapshot", {}).get("store_dir", kura / "snapshot")) / "current"

    def readable():
        """The new layout's reader accepts both layouts, and the former one only its own."""
        body = record.read_bytes() if record.exists() else b"1:0:"
        layout, _, _ = body.partition(b":")
        return body.endswith(b":") and layout.isdigit() and int(layout) <= LAYOUT

    def height():
        return len(journal.read_bytes()) // 32

    if "--check-config" in ARGS and "--check-safety-record" not in ARGS:
        name = (root / "genesis.expected_hash").read_text().strip()
        return print(json.dumps({"status": "ready", "node_identity": {"network_id": name}}))
    if "--check-safety-record" in ARGS:
        if "--check-config" not in ARGS:
            sys.exit("missing --check-config")
        if not readable():
            sys.exit("invalid Sumeragi safety record")
        return print(json.dumps({"root_height": height(), "records": 2}))
    if "--check-replay" in ARGS:
        if (journal.parent / "old-format").exists():
            sys.exit("Error: cannot read signed genesis: unknown account layout")
        start = {"source": "snapshot", "height": int(snapshot.read_text())} if snapshot.exists() else {
            "source": "genesis", "height": 0}
        return print(json.dumps({"outcome": "matched", "tip_height": height(), "replayed_to": height(), "start": start,
                                 "divergence": None, "missing_height": None}))
    fresh = "--sumeragi-assert-fresh-key" in ARGS
    if fresh and snapshot.parent.exists():
        sys.exit("pre-created snapshot directory in a fresh Kura store")
    if os.read(198, 100) != b"k" * 71 or fresh == records.exists():
        sys.exit("wrong signer descriptor or first-boot flag")
    os.ftruncate(198, 0)
    signal.signal(signal.SIGTERM, lambda *_: sys.exit(0))
    if not readable():
        print("sumeragi: the instance halted reason=SafetyRecordCorrupt", flush=True)
        while True:
            time.sleep(1)

    def sync():
        blocks = edit(root, lambda ledger: ledger["blocks"])
        journal.parent.mkdir(parents=True, exist_ok=True)
        journal.write_bytes(bytes.fromhex("".join(blocks)))
        write(record, f"{LAYOUT}:{len(blocks)}:")
        write(Path(config["sumeragi"]["installation_log"]), "installed\n")
        return len(blocks)

    class Handler(BaseHTTPRequestHandler):
        def do_GET(self):
            if self.path == "/v1/time/now":
                body = json.dumps({
                    "enforcement_mode": "reject", "fallback": False, "sample_count": 3, "peer_count": 3,
                    "health": {"healthy": True, "min_samples_ok": True, "offset_ok": True, "confidence_ok": True},
                }).encode()
            else:
                body = json.dumps({"blocks": sync(), "view_changes": 1,
                                   "build": {"git_commit_sha": f"fake{LAYOUT}"}}).encode()
            self.send_response(200)
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)

        def log_message(self, *_):
            pass

    server = ThreadingHTTPServer(("127.0.0.1", config["port"]), Handler)
    try:
        server.serve_forever()
    finally:
        write(snapshot, str(sync()))


{"kagami": kagami, "iroha": iroha, "iroha3d_taira": daemon}[NAME]()
