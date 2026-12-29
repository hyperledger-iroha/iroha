#!/usr/bin/env python3
"""Check the direct, non-genesis FASTPQ transfer route in retained iroha_core MIR.

Python 3.11+ needs no extra packages to check --mir FILE. A retained selection
or a full dump works. To emit a fresh input use rustc 1.99.1 on the pinned checkout.

    CARGO_INCREMENTAL=0 python3.12 -B scripts/formal/sumeragi_reducer_mir.py --emit iroha_core /absolute/path/to/core.mir

--lean compares the adapter instructions printed by Lean to the selected MIR.
--gate compares the normal and unwind edges of Initial blocks 295 through 312.
--scope compares all lifecycle origin blocks, including the unwind cleanups.
--extract writes the reviewed compiler items including their signatures, locals,
normal blocks and cleanup blocks. Only absolute checkout and Cargo registry
prefixes are removed. The route uses a typed instruction, no native attachment,
the Initial executor and the ordinary native transfer handler.
This checks a specific compilation. It does not execute the callees or prove
the compiler, the Rust runtime or ledger authorization.
"""
from __future__ import annotations

import argparse
import hashlib
import mmap
from pathlib import Path
import re


def require(ok: bool, reason: str) -> None:
    if not ok:
        raise ValueError(reason)


# Retain the source file and the complete span in each compiler owner.
PREFIX = re.compile(
    r"(?:(?<=<impl at )|(?<=\{closure@))/[^<>\n{}]*/(?=crates/iroha_core/src/)"
    r"|(?<=\{closure@)/[^<>\n{}]*/registry/src/[^/]+/(?=tracing-[\d.]+/src/)"
)
BLOCK = re.compile(r"^    bb(\d+)( \(cleanup\))?: \{\n((?:        [^\n]+;\n)+)    }$", re.M)


def items(data: bytes | mmap.mmap) -> dict[str, str]:
    """Scan function headers without loading the full node MIR into Python objects."""
    result = {}
    start = 0 if data[:3] == b"fn " else data.find(b"\nfn ") + 1
    while data[start:start+3] == b"fn ":
        line_end = data.find(b"\n", start)
        require(line_end >= 0, "truncated function header")
        header = data[start+3:line_end]
        name = header.split(b"(", 1)[0]
        if name.endswith(SUFFIXES):
            owner = PREFIX.sub("", name.decode("utf-8"))
            if owner in OWNERS:
                key = OWNERS[owner]
                require(key not in result, f"duplicate compiler item {key}")
                end = data.find(b"\n}", line_end)
                require(end >= 0 and data[end+2:end+3] in (b"", b"\n"), f"truncated item {key}")
                body = data[start:end+2].decode("utf-8")
                require("\nfn " not in body, f"nested function in {key}")
                result[key] = PREFIX.sub("", body)
        start = data.find(b"\nfn ", line_end)
        if start < 0:
            break
        start += 1
    missing = PINS.keys() - result.keys()
    require(not missing, f"missing compiler items {sorted(missing)}")
    return result


def read(path: Path) -> dict[str, str]:
    with path.open("rb") as f, mmap.mmap(f.fileno(), 0, access=mmap.ACCESS_READ) as data:
        return items(data)


def selection(parts: dict[str, str]) -> bytes:
    return ("\n\n".join(parts[key] for key in PINS) + "\n").encode("utf-8")


def successors(term: str) -> list[int]:
    """Read the ordered normal destinations, excluding unwinding and cleanup."""
    if term in ("return;", "unreachable;"):
        return []
    head, arrow, targets = term.rpartition(" -> ")
    require(bool(head and arrow), f"unsupported terminator {term}")
    # A diverging call can have only a bare unwind successor, even
    # though the same spelling on a goto denotes a normal edge.
    if targets.startswith("unwind ") or (head != "goto" and re.fullmatch(r"bb\d+;", targets)):
        return []
    normal = targets.split(", unwind", 1)[0]
    out = [int(n) for n in re.findall(r"\bbb(\d+)\b", normal)]
    require(bool(out), f"unsupported destination {term}")
    return out


class Function:
    """Check selected MIR operands and graph edges on the ordinary return path."""

    def __init__(self, name: str, body: str):
        self.name = name
        self.nodes = {}
        self.edges = {}
        matches = list(BLOCK.finditer(body))
        require(matches and matches[0].start() == body.find("    bb"), f"{name}: missing entry")
        for i, match in enumerate(matches):
            require(int(match[1]) == i, f"{name}: unexpected bb{match[1]}")
            if i:
                require(body[matches[i-1].end():match.start()] == "\n\n", f"{name}: malformed bb{i}")
            if not match[2]:
                instr = [line.strip() for line in match[3].splitlines()]
                self.nodes[i] = " ".join(instr)
                self.edges[i] = successors(instr[-1])
        require(body[matches[-1].end():] == "\n}" and 0 in self.nodes, f"{name}: bad body")
        for i, targets in self.edges.items():
            require(all(n in self.nodes for n in targets), f"{name}: unknown normal edge in bb{i}")

    def expect(self, i: int, *steps: str) -> None:
        require(i in self.nodes, f"{self.name}: missing bb{i}")
        remaining = self.nodes[i]
        for step in steps:
            require(step in remaining, f"{self.name} bb{i}: expected {step}")
            remaining = remaining.split(step, 1)[1]

    def reaches(self, start: int, stop: int, avoid: int | None = None) -> bool:
        seen = set()
        pending = [start]
        while pending:
            i = pending.pop()
            if i in seen or i == avoid:
                continue
            if i == stop:
                return True
            seen.add(i)
            pending.extend(self.edges[i])
        return False

    def order(self, *sites: int) -> None:
        """Each preceding site must dominate the next site from bb0."""
        for first, second in zip(sites, sites[1:]):
            require(first != second and self.reaches(first, second)
                    and not self.reaches(0, second, avoid=first),
                    f"{self.name}: bb{first} must precede bb{second}")


ADAPTERS = ("execute_instruction", "execute_instruction_with_profile_and_contract_runtime_context")


def adapter_blocks(parts: dict[str, str]) -> dict[str, dict[int, list[str]]]:
    """Expose original instructions by method and block for the Lean replay."""
    out = {}
    for method in ADAPTERS:
        text = parts[method]
        fn = Function(method, text)
        require(fn.edges == {0: [1], 1: []} and fn.nodes[1] == "return;", f"{method}: expected a call followed by return")
        require(hashlib.sha256(text.encode("utf-8")).hexdigest() == PINS[method][1],
                f"unreviewed MIR in {method}")
        out[method] = {int(m[1]): [op[8:] for op in m[3].splitlines()] for m in BLOCK.finditer(text)}
    return out


# The complete item fingerprint includes local types, operand order, all
# intermediate blocks and unwind edges in addition to the checked call sites.
PINS = {
    "external": (
        "tx::<impl at crates/iroha_core/src/tx.rs:4898:1: 4898:20>::execute_accepted_transaction_in_overlay",
        "7517d339c3e67805253e7bb33946684635b05941b2be6a6016021e7419638de3",
    ),
    "signed": (
        "tx::<impl at crates/iroha_core/src/tx.rs:4898:1: 4898:20>::execute_signed_transaction_in_overlay",
        "bc611cf248fb1518dd4cd20d5c8c3239707cabf5db410bf59bf0ab2d8e6176c5",
    ),
    "fee_input": (
        "executor::<impl at crates/iroha_core/src/executor.rs:5224:1: 5224:31>::new",
        "606668290c1081d90958e8c5555f8172100fcd096096b98a4508004bc64e78fc",
    ),
    "transaction": (
        "executor::<impl at crates/iroha_core/src/executor.rs:5224:1: 5224:31>::transaction",
        "a2d87fbdeb33fabae91f4c1458d03aedcca9cb7c5d005a22f11ec30615995d79",
    ),
    "validate": (
        "tx::<impl at crates/iroha_core/src/tx.rs:4898:1: 4898:20>::validate_transaction_with_runtime_executor",
        "02bd6d78f643deca989b5ecc10f24686a28b0906829f7ff22bb7021bd89f0070",
    ),
    "execute_fee": (
        "executor::<impl at crates/iroha_core/src/executor.rs:6634:1: 6634:14>::execute_transaction_with_fee_input",
        "b9307571059b4f14b1945228e7b6fb982b02e88a9204323d979c719d706b8fe2",
    ),
    "body": (
        "executor::<impl at crates/iroha_core/src/executor.rs:6634:1: 6634:14>::execute_transaction_body",
        "42ee670294a69bd3c8a144441d4e84e08a313b0e0e412b45eb114bcbebcd1130",
    ),
    "carrier": (
        "runtime::generic_carriers::admission::admit",
        "345cdb9d445bf029b476d8ccef9c94c5035751ff03b45931833001af1a7e9511",
    ),
    "candidate": (
        "original_candidate",
        "8d64972188aebbc942aa9f1dabadfa77ed574dc83be5884c0a64bbf3131f7c70",
    ),
    "actions": (
        "executor::<impl at crates/iroha_core/src/executor.rs:6634:1: 6634:14>::execute_transaction_body::{closure#30}",
        "1d07f645b17abc82039957dc7596bac2deedccf8996e27018117bbca762bfa41",
    ),
    "native_action": (
        "executor::<impl at crates/iroha_core/src/executor.rs:6634:1: 6634:14>::execute_transaction_body::{closure#30}::{closure#0}",
        "9fe4cf5f048cd661eeb6c393635622a95aec8db106a9318604739539b292ee97",
    ),
    "original": (
        "executable_source::<impl at crates/iroha_core/src/executor/executable_source.rs:29:1: 29:28>::original",
        "1fc20e1c824e1cac5ab4f41190de55696d435b7dc9a662457ebff5adc1960e2c",
    ),
    "meter": (
        "executor::<impl at crates/iroha_core/src/executor.rs:6634:1: 6634:14>::execute_metered_instructions",
        "b7a77358dece529d81e2b7d03a05f58815da0c908cb5bb9e122df00d94d84b4c",
    ),
    "choose": (
        "executor::<impl at crates/iroha_core/src/executor.rs:6634:1: 6634:14>::execute_metered_instructions::{closure#2}",
        "83e43d681a0216b4618f09605da53549df77d4a8e28f297543b229a2fabe0fdc",
    ),
    "execute_instruction": (
        "executor::<impl at crates/iroha_core/src/executor.rs:6634:1: 6634:14>::execute_instruction",
        "0ae43d999f81b86b1d584f7840a0e6ea54195ca94d8731ca44e047312e63887d",
    ),
    "execute_instruction_with_profile_and_contract_runtime_context": (
        "executor::<impl at crates/iroha_core/src/executor.rs:6634:1: 6634:14>::execute_instruction_with_profile_and_contract_runtime_context",
        "d8802ec4b3307e80c22ba87759ba3b67d6b438284eadc6d60b51ab34ccf5a7f0",
    ),
    "policy": (
        "executor::<impl at crates/iroha_core/src/executor.rs:6634:1: 6634:14>::execute_instruction_with_policy_context",
        "3f5e4999727c2b4b410d5523a28cb6b50f7a72e52f77ca6d5c5752ecb117b3ae",
    ),
    "origin": (
        "trigger_lifecycle::<impl at crates/iroha_core/src/state/trigger_lifecycle.rs:8:1: 8:30>::with_trigger_lifecycle_origin",
        "f71b07fa3e2825ea6f13fb740991b04e8c1cb99fc65c222a7f1dc0a47d73a13b",
    ),
    "origin_run": (
        "trigger_lifecycle::<impl at crates/iroha_core/src/state/trigger_lifecycle.rs:8:1: 8:30>::with_trigger_lifecycle_origin::{closure#0}",
        "1a35600b798037f26ba56b2eee34a970c24f53b6ac706a31f88d10ee4725f054",
    ),
    "native": (
        "executor::<impl at crates/iroha_core/src/executor.rs:6634:1: 6634:14>::execute_instruction_with_policy_context::{closure#1}",
        "3b2da9031419499135b1e6a36bbfbdcbee7a62a55772987929bc1cced34eb804",
    ),
    "obligation": (
        "with_native_obligation",
        "6ef8233d880f82fc0f7671ef2b2a3f0653b90ba213eed14581436e09e8eb5a89",
    ),
    "perform": (
        "executor::<impl at crates/iroha_core/src/executor.rs:6634:1: 6634:14>::execute_instruction_with_policy_context::{closure#1}::{closure#0}",
        "5b0a7e6ae9c018be8aabcf5dd5afe0f2860d3522cad15bfcb314ede8a895b4f3",
    ),
    "registry": (
        "performing",
        "d60c1c750f5a1f4c839531a6bc1cf78baae525ab9c914d36e2e9ce3bdb93528e",
    ),
    "within": (
        "executor::<impl at crates/iroha_core/src/executor.rs:6634:1: 6634:14>::execute_instruction_with_policy_context::{closure#1}::{closure#0}::{closure#0}",
        "eb861e6b62d166e4ba3df7bd3fba99e8f1bfdc2cf1666ebb27ba47c0328f45ba",
    ),
    "executor": (
        "executor::<impl at crates/iroha_core/src/executor.rs:6634:1: 6634:14>::execute_instruction_within_lifecycle_origin",
        "09d2463d36b44ed497560e795004392d2c3ff820cc887ec8547e85cb27a7a2d4",
    ),
    "initial": (
        "executor::<impl at crates/iroha_core/src/executor.rs:6634:1: 6634:14>::execute_initial_instruction",
        "d385478aa66ac4e0e88c913903c373229a1375b52766178b05e2e29cfb93857b",
    ),
    "genesis": (
        "executor::is_initial_genesis_context",
        "5eaf8237fb1c6b1299f132a8618d8e31255548010419a8c1e304cc89749971c7",
    ),
    "transfer": (
        "extract_transfer_asset",
        "12f70d222f5f288174fc54329b4a2b779de37a4bb84a5d7caec3745457ea72d2",
    ),
    "swap": (
        "executor::<impl at crates/iroha_core/src/executor.rs:6634:1: 6634:14>::execute_initial_instruction::{closure#13}",
        "98f87fbbec5ddc03effee737f2ad971b814ab37e9fe0bf7384621d5f6ec8e571",
    ),
    "authorizes": (
        "swap_output::<impl at crates/iroha_core/src/executor/swap_output.rs:163:1: 163:21>::authorizes",
        "f10c6fd112631427d4a4cc5741ff72e5fc22a27dbf6e03e1a30b7b6f20f5b6ec",
    ),
    "contract": (
        "swap_output::<impl at crates/iroha_core/src/executor/swap_output.rs:163:1: 163:21>::authorizes::{closure#0}",
        "723e8ea4ee136f3534bb9406d980a9515491c4f16661d8d2da179cf39641bb08",
    ),
    "subject": (
        "valid_contract_runtime_subject",
        "5a8b0c05ae371cd09d5e98f67ae8cec8916ea0ee68a9e6a094ebe3bea17de9b8",
    ),
    "admission": (
        "valid_contract_runtime_subject_for_admission",
        "d737b53dcb3cef10cf6aa0b97456125398c7c704768c1727690de7aa9f77b245",
    ),
    "permission": (
        "can_transfer_asset",
        "14deb0a60d6dacb0828166fdd45d72bb62f6ca8367834786099f7e373e7118b9",
    ),
    "grant": (
        "executor::authority_has_permission",
        "3f30465006a9fe543d2c09f2f81f2c032eb9d0c4ecce82e1de20aa0c206ba639",
    ),
    "direct": (
        "authority_has_direct_permission",
        "3b39484d02e324ffec64137b1cc8a8ffc19fe9b26cdc4d2bdf58ec8d29d645ab",
    ),
    "authorized": (
        "apply_authorized_instruction",
        "3451807489048d5ec300d011f1f89867f6dab7606e4ac36ae74269f0ea84a9ee",
    ),
    "borrowed": (
        "execute_borrowed_instruction",
        "c139f1c3ca1ed0d7404c5922cd94de1b1f88116c2d550dc36b7e5967707d5b16",
    ),
    "handler": (
        "execute_borrowed_instruction::{closure#1}",
        "5f40b2d005765cc6bdcf06c778451d9baf360ef08211d392af0009ff77a88085",
    ),
    "native_handler": (
        "native_handler",
        "956233fd95cff135386725c941c7dd2f0ab1f1086c079e62c06ee5cf020294cf",
    ),
    "native_field": (
        "native_handler::{closure#0}",
        "b857bd3586da9b389d246a3c4fd5f1ffe3bbbff6bef4808ee1f23de3e1491df2",
    ),
    "table": (
        "NATIVE_INSTRUCTIONS::{closure#0}",
        "161e96f1f14f6bd485b3137db59207f6229e425d3d01dcee9afddab8a5cf3139",
    ),
    "lookup": (
        "smartcontracts::isi::<impl at crates/iroha_core/src/smartcontracts/isi/mod.rs:263:1: 263:28>::get",
        "afd981963873cff81ae3dd343605fb13844d3879c0dcd8b549b193db01637722",
    ),
    "dispatch": (
        "dispatch_instruction",
        "e4a009aa89246795aa5f77a3fd1a3b422a79efa950fd39f05219e14bbfc8c60b",
    ),
    "execute": (
        "dispatch_instruction::{closure#0}",
        "2e7ffa0b2bca282b1c968f3fcee24489960d5c3f53a80053cedf8852b8c5e21c",
    ),
    "numeric": (
        "smartcontracts::isi::asset::isi::<impl at crates/iroha_core/src/smartcontracts/isi/asset.rs:11046:5: 11046:56>::execute",
        "d30273c2cd213a33be8bbe8cee1dd7d0b646ddce9c55f3a33a0175308c500865",
    ),
    "user": (
        "execute_user_numeric_asset_transfer",
        "1764d768294324c76de316a0c8af3a84194838c6ec7704105a44fd0c2d9f556e",
    ),
    "auth": (
        "smartcontracts::isi::asset::isi::<impl at crates/iroha_core/src/smartcontracts/isi/asset.rs:2724:5: 2724:43>::transaction_user",
        "ca38b9e94cecf7c04dce55735959a3aab8b68d2db83cdb0756d5fcdffad3909c",
    ),
    "movement": (
        "execute_numeric_asset_movement",
        "6824123357b0cbf76a13b14b00fde0ef93d54270c448d2f36ac24f6af1bd1966",
    ),
    "prepare": (
        "smartcontracts::isi::asset::isi::<impl at crates/iroha_core/src/smartcontracts/isi/asset.rs:3647:5: 3647:38>::prepare",
        "b2e8ae7ed98eb97c67888e56d7b8ba66c966b0dd9923216c75df4b25a474be52",
    ),
    "scope": (
        "smartcontracts::isi::asset::isi::<impl at crates/iroha_core/src/smartcontracts/isi/asset.rs:3647:5: 3647:38>::prepare_with_scope",
        "4ebfb98c27749819b00b829565d5d40480b0ef8bc6b40ef6bef62ba8d843eb7a",
    ),
    "authority_policy": (
        "smartcontracts::isi::asset::isi::<impl at crates/iroha_core/src/smartcontracts/isi/asset.rs:2724:5: 2724:43>::authority_policy",
        "b7494ae963a5b0284b560df863b87585e15ec4abdb870cf287e1b6f3fb3284e9",
    ),
    "source": (
        "ensure_user_numeric_asset_source_authority",
        "f9418f1618106a2356c72437ab8290d2568eefe605febe5049960a0f7fbfa12f",
    ),
    "apply": (
        "smartcontracts::isi::asset::isi::<impl at crates/iroha_core/src/smartcontracts/isi/asset.rs:3647:5: 3647:38>::apply",
        "f8748151ead139e27ae035dca2b3721ea8c187f5d1c2596694c706e3576470fb",
    ),
    "observe": (
        "smartcontracts::isi::asset::isi::<impl at crates/iroha_core/src/smartcontracts/isi/asset.rs:3647:5: 3647:38>::apply_with_observability",
        "45a00ef307e7c86a8a54bee7217511584545c58001ec1a092a628b8c82736cde",
    ),
    "capture": (
        "smartcontracts::isi::asset::isi::<impl at crates/iroha_core/src/smartcontracts/isi/asset.rs:3647:5: 3647:38>::apply_with_capture",
        "a346b624e49781e1b41259e556aa1b8b70fa78ecc6d3c9382560b03f1969af10",
    ),
    "transcript": (
        "prepared_transfer_transcript::<impl at crates/iroha_core/src/state/prepared_transfer_transcript.rs:71:1: 71:30>::apply_with_prepared_transfer_transcripts",
        "7b0d3356922f56579d2fc242966b1a654dc9e78fc620686898c72df582470afb",
    ),
    "quantity": (
        "smartcontracts::isi::asset::isi::<impl at crates/iroha_core/src/smartcontracts/isi/asset.rs:3647:5: 3647:38>::apply_with_capture::{closure#0}",
        "33a68295d7dcca98c9ab45d8f90769f4a9984dd260e8f8c2747b24d03e3a022f",
    ),
    "log": (
        "smartcontracts::isi::asset::isi::<impl at crates/iroha_core/src/smartcontracts/isi/asset.rs:2724:5: 2724:43>::apply_with_quantity_candidate",
        "c518059191a5e7de1a8ed786f256355a9e4da28998c68714a188504199fc0112",
    ),
    "quantity_transfer": (
        "state::fastpq_quantity_capture::<impl at crates/iroha_core/src/state/fastpq_quantity_capture.rs:734:1: 734:30>::apply_with_quantity_transfer_candidate",
        "dba899cd7dc926b2ba598a0a769abf2e12ed226663891986e7522d26061c5c02",
    ),
    "candidate_apply": (
        "state::fastpq_quantity_capture::<impl at crates/iroha_core/src/state/fastpq_quantity_capture.rs:734:1: 734:30>::apply_with_quantity_candidate",
        "f044770f15b1bfeaffce3280c794935a041f50eed339b4e958e28a814ecfa483",
    ),
    "delta": (
        "smartcontracts::isi::asset::isi::<impl at crates/iroha_core/src/smartcontracts/isi/asset.rs:3647:5: 3647:38>::apply_with_capture::{closure#0}::{closure#0}",
        "7cdb9e1a25d1f674bd811c65152555c029900c469714ccaea8f24427d206fef5",
    ),
    "in_place": (
        "smartcontracts::isi::asset::isi::<impl at crates/iroha_core/src/smartcontracts/isi/asset.rs:8121:5: 8121:37>::apply_in_place",
        "a04b1a2d62c3ca12fa39154dcf086e2cc6d78f0dcc885b7be0498f6957ad489f",
    ),
}
OWNERS = {owner: key for key, (owner, _) in PINS.items()}
SUFFIXES = tuple(name.rsplit("::", 1)[-1].encode() for name in OWNERS)


def signed_route(g: dict[str, Function]) -> None:
    """Follow the External entry into the runtime executor with the same signed input."""
    f = g["external"]
    f.order(23, 24, 26)
    f.expect(23, "_28 = &_1;", "_27 =", "::entrypoint(move _28)")
    f.expect(24, "discriminant((*_27))", "[0: bb26,")
    f.expect(26, "_32 = &(((*_27) as External).0:",
             "::execute_signed_transaction_in_overlay(copy _32, copy _2, copy _3, copy _4, copy _5, copy _6, const true)")
    f = g["signed"]
    f.order(45, 46, 47, 48, 49, 127)
    f.expect(45, "_56 = executor::ExecutionFeeInput::<'_>::new(copy _1)")
    f.expect(46, "_55 = &_56;", "_59 =", "::validate_stateful_admission(copy _55, copy _2, copy _4, copy _5, copy _6)")
    f.expect(47, "_58 =", "Try>::branch(move _59)")
    f.expect(48, "discriminant(_58)", "[0: bb49, 1: bb50,")
    f.expect(127, "::validate_transaction_with_runtime_executor(copy _55, copy _2, copy _3)")
    g["fee_input"].expect(2, "_0 = executor::ExecutionFeeInput::<'_> { transaction: copy _1,")
    g["transaction"].expect(0, "_0 = copy ((*_1).0: &iroha_data_model::transaction::SignedTransaction);")
    f = g["validate"]
    f.order(0, 1, 3, 4)
    f.expect(0, "_5 = executor::ExecutionFeeInput::<'_>::transaction(copy _1)")
    f.expect(1, "_4 =", "SignedTransaction>::authority(copy _5)")
    f.expect(3, "_8 = <executor::Executor as Clone>::clone(copy _9)")
    f.expect(4, "_7 = &_8;", "::execute_transaction_with_fee_input(move _7, copy _2, copy _4, copy _1, copy _3)")
    g["execute_fee"].expect(7, "::execute_transaction_body(copy _1, copy _2, copy _3, copy _4, copy _5)")

    f = g["body"]
    f.order(0, 14, 15, 16, 17, 18, 19, 41, 42, 43, 46, 327, 328, 329, 337, 338, 339, 340, 349, 351, 352)
    f.expect(0, "_6 = copy ((*_4).0: &iroha_data_model::transaction::SignedTransaction);")
    f.expect(14, "_26 =", "::instructions(copy _6)")
    f.expect(15, "_22 = runtime::generic_carriers::admission::admit", "(copy _23, move _24, copy _26)")
    f.expect(16, "_21 =", "::map_err", "(move _22, move _27)")
    f.expect(17, "_20 =", "Try>::branch(move _21)")
    f.expect(19, "_30 = copy ((_20 as Continue).0: bool); _19 = copy _30;")
    f.expect(41, "_59 =", "::authority(copy _6)")
    f.expect(42, "_58 = &_59; _60 = &_3; _57 =", "::ne(move _58, move _60)")
    f.expect(43, "switchInt(move _57) -> [0: bb46, otherwise: bb44]")
    f.expect(45, "::InternalError(move _62)", "::Err(move _61)")
    require(not f.reaches(44, 352), "authority mismatch reaches metered instructions")

    # Only a singleton opaque instruction can be the original carrier.
    c = g["candidate"]
    c.order(10, 12, 13, 15, 16, 17, 18, 19)
    c.expect(12, "_16 = &(((*_2) as Instructions).0:", "::deref(copy _16)")
    c.expect(13, "PtrMetadata(copy _20)", "Ne(move _19, const 1_usize)", "[0: bb15, otherwise: bb14]")
    c.expect(16, "_26 = const 0_usize;", "success: bb17")
    c.expect(17, "_24 = &(*_25)[_26]; _23 =", "InstructionBox::as_opaque(move _24)")
    c.expect(18, "_22 =", "::map", "(move _23, move _29)")
    c.expect(19, "::Ok(move _22)")
    c = g["carrier"]
    c.order(1, 6, 9)
    c.expect(1, "original_candidate(copy _8, copy _3)")
    c.expect(6, "discriminant(_11)", "[1: bb8, 0: bb9,")
    c.expect(9, "::Ok(const false)")

    # No native attachment selects None. Body::Instructions borrows the input slice.
    f.expect(327, "_482 =", "::attachments(copy _6)")
    f.expect(328, "_481 =", "::is_some_and", "(move _482,")
    g["actions"].expect(0, "_5 = SignedAttachmentsV1::actions(copy _2)")
    g["actions"].expect(1, "::iter(copy _5)")
    g["actions"].expect(2, "Iterator>::any")
    g["native_action"].expect(0, "ActionOperationV1", "[0: bb2, otherwise: bb1]")
    g["native_action"].expect(1, "_0 = const false;")
    g["native_action"].expect(2, "_0 = const true;")
    f.expect(329, "switchInt(copy _481) -> [0: bb336, otherwise: bb330]")
    f.expect(336, "_483 =", "AttachmentCustody<'_>>::None; goto -> bb337;")
    f.expect(337, "_494 =", "::instructions(copy _6)")
    f.expect(338, "_493 = executable_source::Body::<'_>::original(copy _494)")
    g["original"].expect(6, "_3 = &(((*_1) as Instructions).0:", "_4 =", "::as_ref(copy _3)")
    g["original"].expect(7, "_0 = executable_source::Body::<'_>::Instructions(copy _4)")
    f.expect(339, "_492 = (copy _1, move _493);", "discriminant((_492.1:", "[0: bb340,")
    f.expect(340, "[0: bb349, 1: bb349,")
    f.expect(349, "_501 = copy", "as Instructions).0:", "switchInt(copy _19) -> [0: bb351, otherwise: bb350]")
    f.expect(351, "_507 = &mut _483; _506 =", "::as_mut(move _507)")
    f.expect(352, "::execute_metered_instructions(copy _1, copy _2, copy _3, copy _4, copy _501, move _505, move _506)")

    f = g["meter"]
    f.order(39, 40, 41, 42, 43, 44, 45, 86)
    f.expect(39, "_77 =", "::iter(copy _5)")
    f.expect(40, "_76 =", "::enumerate(move _77)")
    f.expect(41, "_75 =", "::into_iter(move _76)")
    f.expect(42, "_78 = move _75;")
    f.expect(43, "_80 = &mut _78; _79 =", "::next(copy _80)")
    f.expect(45, "_83 = copy (((_79 as Some).0:", ".1: &iroha_data_model::isi::InstructionBox)")
    f.expect(86, "_138 = &mut _7;", "_137 =",
             "attachment_custody: move _138, self: copy _1, authority: copy _3, isi: copy _83,",
             "::with_trigger_lifecycle_origin", "(copy _2, copy _134, move _137)")
    f = g["choose"]
    f.order(0, 1, 4)
    f.expect(0, "_7 = no_retag copy (_1.0:", "_4 = &(*_7); _3 =", "::is_some(move _4)")
    f.expect(1, "switchInt(move _3) -> [0: bb4, otherwise: bb2]")
    f.expect(3, "::execute_original_direct_instruction(")
    f.expect(4, "_13 = no_retag copy (_1.1:", "_14 = no_retag copy (_1.2:", "_15 = no_retag copy (_1.3:",
             "_0 = executor::Executor::execute_instruction(copy _13, copy _2, copy _14, copy _15)")


def dispatch_route(g: dict[str, Function]) -> None:
    """Follow the two direct adapters through the three callback captures."""
    g[ADAPTERS[0]].expect(0, "_5 = InstructionExecutionProfile::Runtime;",
                          "_6 = std::option::Option::<&executor::ContractRuntimeExecutionContext>::None;",
                          f"_0 = executor::Executor::{ADAPTERS[1]}(copy _1, copy _2, copy _3, copy _4, move _5, move _6)")
    g[ADAPTERS[1]].expect(0, "_7 = std::option::Option::<AttachmentExecution<'_, '_, '_>>::None;",
                          "_8 = std::option::Option::<SignedSwapDebit>::None;",
                          "_0 = executor::Executor::execute_instruction_with_policy_context("
                          "copy _1, copy _2, copy _3, copy _4, copy _5, copy _6, move _7, move _8)")
    g["policy"].expect(9, "_21 = &_5; _22 = &_6;", "_20 =",
                       "instruction: copy _4, authority: copy _3, self: copy _1, profile: move _21, "
                       "contract_runtime_context: move _22, attachment_invocation: move _7, swap_debit: move _8",
                       "::with_trigger_lifecycle_origin", "(copy _2, move _19, move _20)")
    scope = g["origin"]
    scope.order(0, 26, 1, 2, 27, 4, 5, 28, 6, 8, 29, 10)
    scope.order(6, 9)
    scope.order(1, 3, 30)
    scope.expect(0, "_31 = const false; _28 = const false; _30 = const false; _29 = const false;",
                 "_31 = const true;")
    for i, block in enumerate((0, 2, 5, 8)):
        scope.expect(block, f"_{24+i} = no_retag copy ((*_1).18:", f"_{33+i} = copy (_{24+i}.0:",
                     "(BoxDerefTransmute)", 'misaligned pointer dereference', "unwind unreachable")
        scope.expect(25-i, '"null reference produced"', "unwind unreachable")
    scope.expect(26, "_8 = &((*_33).166:", "_7 =", "::lifecycle_origin(move _8)")
    scope.expect(1, "_9 = discriminant(_7);", "switchInt(move _9) -> [1: bb2, 0: bb3, otherwise: bb7]")
    scope.expect(2, "_6 = copy ((_7 as Some).0:")
    scope.expect(27, "_11 = &mut ((*_34).166:", "::set_lifecycle_origin(move _11, copy _2)")
    scope.expect(3, "_31 = const false; _4 = move _3; _5 = (copy _1,);", "::call_once(move _4, move _5)")
    scope.expect(4, "_31 = const false;", "_14 =", "run: move _3, self: copy _1", "_13 =",
                 "AssertUnwindSafe", "(move _14);", "_12 = std::panic::catch_unwind", "(move _13)")
    scope.expect(5, "_29 = const true; _30 = const true;")
    scope.expect(28, "_16 = &mut ((*_35).166:", "::set_lifecycle_origin(move _16, copy _6)")
    scope.expect(6, "_17 = discriminant(_12);", "switchInt(move _17) -> [0: bb9, 1: bb8, otherwise: bb7]")
    scope.expect(9, "_29 = const false; _18 = move ((_12 as Ok).0: R); _0 = move _18;",
                 "_29 = const false; _30 = const false;")
    scope.expect(8, "_30 = const false; _28 = const true; _19 = move ((_12 as Err).0:")
    scope.expect(29, "_21 = &mut ((*_36).166:",
                 '::refuse_lifecycle(move _21, const "lifecycle execution scope unwound")')
    scope.expect(10, "_28 = const false; _23 = move _19; _22 = resume_unwind(copy _23) -> bb14;")
    g["origin_run"].expect(0, "_2 = move (_1.0:", "_4 = no_retag copy (_1.1:", "_3 = (copy _4,);",
                           "::call_once(move _2, move _3) -> [return: bb1, unwind continue];")
    g["origin_run"].expect(1, "return;")
    for name, slots in (("native", [0, 1, 0, 2, 3, 4]), ("perform", [0, 1, 2, 0, 1, 3, 4])):
        g[name].expect(0, *(f"_{n} = no_retag copy (_1.{s}:" for n, s in enumerate(slots, 4)),
                       "attachment_invocation: move (_1.5:", "swap_debit: move (_1.6:")
    g["native"].expect(0, "authority: copy _5, instruction: copy _6, self: copy _7, profile: copy _8, "
                       "contract_runtime_context: copy _9,", "_0 = with_native_obligation", "(copy _2, copy _4, move _3)")
    g["obligation"].expect(25, "_39 = move _3; _40 = (copy _1,);", "::call_once(move _39, move _40)")
    g["perform"].expect(0, "self: copy _6, authority: copy _7, instruction: copy _8, profile: copy _9, "
                        "contract_runtime_context: copy _10,", "_0 = performing", "(copy _2, copy _4, copy _5, move _3)")
    for i, n in ((2, 7), (6, 9)):
        g["registry"].expect(i, f"_{n} = move _4; _{n+1} = (copy _1,);", f"::call_once(move _{n}, move _{n+1})")
    g["registry"].expect(23, "transaction: copy _1,", "_50 = move _4;", "_71 = no_retag copy (_48.0:",
                         "_51 = (copy _71,);", "::call_once(move _50, move _51)")
    g["within"].expect(0, *(f"_{n+7} = no_retag copy (_1.{n}:" for n in range(4)), "_3 = copy (*_10);",
                       "_11 = no_retag copy (_1.4:", "_4 = copy (*_11);", "_5 = move (_1.5:", "_6 = move (_1.6:",
                       "::execute_instruction_within_lifecycle_origin(copy _7, copy _2, copy _8, copy _9, "
                       "move _3, move _4, move _5, move _6)")
    f = g["executor"]
    f.order(76, 78)
    f.expect(76, "_102 = discriminant((*_1)); switchInt(move _102) -> [0: bb78, 1: bb77,")
    f.expect(77, "as UserProvided", "dispatch_instruction_with_ivm(")
    f.expect(78, "_103 = move _8;", "::execute_initial_instruction(copy _2, copy _3, copy _4, copy _5, "
             "copy _6, copy _7, move _103)")
    require(not f.reaches(77, 78), "user-provided executor reaches Initial dispatch")


def permission_route(g: dict[str, Function]) -> None:
    """Check the typed, non-genesis transfer branch including both failure edges."""
    g["genesis"].expect(0, "::is_genesis(move _3)")
    g["genesis"].expect(1, "[0: bb3, otherwise: bb2]")
    g["genesis"].expect(2, "::is_empty(move _4)")
    g["genesis"].expect(3, "_0 = const false;")
    t = g["transfer"]
    t.order(0, 1, 2, 3, 4, 5)
    t.expect(0, "_3 =", "::deref(copy _1)")
    t.expect(1, "_2 =", "::as_any(copy _3)")
    t.expect(2, "_4 =", "::downcast_ref::<iroha_data_model::isi::Transfer<iroha_data_model::asset::Asset, "
             "iroha_primitives::Quantity, iroha_data_model::Account>>(copy _2)")
    t.expect(3, "discriminant(_4)", "[1: bb4, 0: bb6,")
    t.expect(4, "_6 = copy ((_4 as Some).0:", "_7 =", "::clone(copy _6)")
    t.expect(5, "_0 =", "::Some(move _7)")
    f = g["initial"]
    f.order(70, 295, 296, 297, 298, 299, 303, 304, 305, 306)
    f.order(296, 310, 311, 312)
    f.expect(70, "_116 = &(*_1); _115 = executor::is_initial_genesis_context(move _116)")
    f.expect(295, "_397 = extract_transfer_asset(copy _3)")
    f.expect(296, "_398 = copy _2; switchInt(copy _115) -> [0: bb297, otherwise: bb310]")
    f.expect(297, "_399 = &_397; _400 = discriminant((*_399));", "[1: bb298, 0: bb310,")
    f.expect(298, "_401 = &(((*_399) as Some).0:", "_403 = move _7; _405 = &_5; _404 =",
             "authority: copy _2, contract_runtime_context: move _405, transfer: copy _401",
             "_402 = std::option::Option::<SignedSwapDebit>::is_some_and", "(move _403, move _404)")
    g["swap"].expect(0, "_4 = no_retag copy (_1.0:", "_5 = no_retag copy (_1.1:", "_3 = copy (*_5);",
                     "_6 = no_retag copy (_1.2:", "_0 = SignedSwapDebit::authorizes(copy _2, copy _4, move _3, copy _6)")
    g["authorizes"].expect(0, "_5 = std::option::Option::<&executor::ContractRuntimeExecutionContext>::is_some_and",
                           "(copy _3, move _6)")
    g["authorizes"].expect(1, "switchInt(move _5) -> [0: bb15, otherwise: bb2]")
    g["authorizes"].expect(15, "_0 = const false;")
    g["contract"].order(0, 1, 2, 3, 4)
    g["contract"].expect(0, "ContractAddress as PartialEq>::eq")
    g["contract"].expect(2, "String as PartialEq>::eq")
    g["contract"].expect(4, "AccountId as PartialEq>::eq")
    f.expect(299, "switchInt(move _402) -> [0: bb303, otherwise: bb300]")
    f.expect(300, "_407 =", "::source(copy _401)")
    f.expect(301, "_406 =", "AssetId::account(copy _407)")
    f.expect(302, "_398 = copy _406; goto -> bb310;")
    f.expect(303, "_410 = &((*_1).18:", "_409 = can_transfer_asset", "(copy _410, copy _2, copy _5, copy _401)")
    f.expect(304, "_408 =", "Try>::branch(move _409)")
    f.expect(305, "discriminant(_408)", "[0: bb306, 1: bb307,")
    f.expect(306, "_413 = copy ((_408 as Continue).0: bool); switchInt(copy _413) -> [0: bb308, otherwise: bb310]")
    f.expect(307, "_0 =", "::from_residual(copy _412)")
    f.expect(309, "_414 =", "::NotPermitted(move _415)", "::Err(move _414)")
    f.expect(312, "_420 = copy _398; _419 = apply_authorized_instruction(copy _3, move _420, copy _1, copy _6)")
    require(not f.reaches(303, 302), "ordinary debit can replace the submitted authority")
    require(f.reaches(303, 312) and not f.reaches(303, 312, avoid=306), "ordinary debit bypasses permission")
    require(not f.reaches(307, 312) and not f.reaches(308, 312), "permission error or denial reaches application")

    # Valid subject, then owner, then grants on the source holding or its definition.
    g["subject"].expect(0, "valid_contract_runtime_subject_for_admission", "(copy _1, copy _2, copy _3)")
    g["subject"].expect(1, "::unwrap_or(move _4, const false)")
    g["admission"].expect(0, "discriminant(_3)", "[1: bb2, 0: bb1,")
    g["admission"].expect(1, "_0 =", "::Ok(const true)")
    f = g["permission"]
    f.order(0, 1, 2, 4, 5, 6, 8, 9, 10, 11, 12, 13, 14, 16, 19, 20, 21, 22)
    f.expect(0, "_5 = valid_contract_runtime_subject", "(copy _1, copy _2, copy _3)")
    f.expect(1, "switchInt(move _5) -> [0: bb3, otherwise: bb2]")
    f.expect(3, "::Ok(const false)")
    f.expect(2, "_9 =", "::source(copy _4)")
    f.expect(4, "_8 =", "AssetId::account(copy _9)")
    f.expect(5, "_7 = &_8; _10 = &_2; _6 =", "::eq(move _7, move _10)")
    f.expect(6, "switchInt(move _6) -> [0: bb8, otherwise: bb7]")
    f.expect(7, "::Ok(const true)")
    f.expect(8, "_12 =", "::source(copy _4)")
    f.expect(9, "_11 =", "::clone(copy _12)")
    f.expect(10, "_16 = &_11; _15 =", "::clone(move _16)")
    f.expect(11, "_14 = CanTransferAsset { asset: move _15 }; _13 =", "::into(move _14)")
    f.expect(12, "_19 = &_13; _18 = executor::authority_has_permission", "(copy _1, copy _2, copy _19)")
    f.expect(13, "_17 =", "Try>::branch(move _18)")
    f.expect(16, "_22 = copy ((_17 as Continue).0: bool);", "[0: bb19, otherwise: bb18]")
    f.expect(18, "::Ok(const true)")
    f.expect(19, "_27 = &_11; _26 =", "AssetId::definition(move _27)")
    f.expect(20, "_25 =", "::clone(copy _26)")
    f.expect(21, "_24 = CanTransferAssetWithDefinition { asset_definition: move _25 }; _23 =", "::into(move _24)")
    f.expect(22, "_28 = &_23; _0 = executor::authority_has_permission", "(copy _1, copy _2, copy _28)")

    f = g["direct"]
    f.order(0, 1, 2, 3, 5, 7)
    f.expect(0, "::account(copy _1, copy _2)")
    f.expect(5, "_10 =", "::account_contains_inherent_permission(copy _1, copy _2, copy _3)")
    f.expect(7, "::Ok(move _10)")
    f = g["grant"]
    f.order(0, 1, 2, 4, 7, 10, 11, 12, 14, 15, 16, 17, 18)
    f.expect(0, "authority_has_direct_permission", "(copy _1, copy _2, copy _3)")
    f.expect(4, "[0: bb7, otherwise: bb6]")
    f.expect(6, "::Ok(const true)")
    f.expect(7, "::account_roles_iter(copy _1, copy _2)")
    f.expect(11, "[0: bb13, 1: bb12,")
    f.expect(12, "_15 = copy ((_12 as Some).0:", "_17 =", "::roles(copy _1)")
    f.expect(14, "_16 =", "::get::<iroha_data_model::RoleId>(copy _17, copy _15)")
    f.expect(16, "_19 = copy ((_16 as Some).0:", "_21 = &((*_19).1:", "_20 =",
             "::contains::<iroha_data_model::Permission>(move _21, copy _3)")
    f.expect(17, "switchInt(move _20) -> [0: bb10, otherwise: bb18]")
    f.expect(18, "::Ok(const true)")
    f.expect(19, "::Ok(const false)")


def application_route(g: dict[str, Function]) -> None:
    """Check the ordinary registered handler and the prepared movement call sites."""
    f = g["authorized"]
    f.order(2, 3, 21, 30)
    f.expect(2, "_5 =", "::downcast_ref::<SubmitPrivacyZkX509CertificateV1>(copy _6)")
    f.expect(3, "discriminant(_5)", "[1: bb4, 0: bb21,")
    f.expect(21, "discriminant(_4)", "[0: bb30, 1: bb22,")
    f.expect(30, "_0 = execute_borrowed_instruction(copy _1, copy _2, copy _3)")
    g["borrowed"].expect(35, "_57 = copy _4; _56 = native_handler(move _57, copy _1)")
    g["borrowed"].expect(36, "_58 =", "instruction: copy _1, authority: copy _2, state_transaction: copy _3",
                         "::and_then", "(move _56, move _58)")
    g["handler"].expect(0, "_3 = no_retag copy (_1.0:", "_4 = no_retag copy (_1.1:", "_5 = no_retag copy (_1.2:",
                        "_0 = copy _2(copy _3, copy _4, copy _5)")
    # The root must select the ordinary native handler. A replacement handler
    # returned by an addition is outside this path.
    f = g["native_handler"]
    f.order(14, 15, 16)
    f.expect(14, "LazyLock<NativeInstructionTable>", "::deref(move _26)")
    f.expect(15, "_24 = NativeInstructionTable::get(copy _25, copy _2)")
    f.expect(16, "_0 =", "::map", "(move _24,")
    g["native_field"].expect(0, "_0 = copy ((*_2).0:", "return;")
    g["lookup"].expect(0, "_5 =", "::deref(copy _2)")
    g["lookup"].expect(1, "_4 =", "::as_any(copy _5)")
    g["lookup"].expect(2, "_3 =", "::type_id(copy _4)")
    g["lookup"].expect(3, "_0 = NativeInstructionTable::get_type(copy _1, move _3)")
    ty = ("iroha_data_model::isi::Transfer<iroha_data_model::asset::Asset, "
          "iroha_primitives::Quantity, iroha_data_model::Account>")
    g["table"].order(73, 515)
    g["table"].expect(73, f"_238 = smartcontracts::isi::dispatch_instruction::<{ty}> as ",
                      "_239 = std::option::Option::<InitialNativeInstructionAdmission>::None;",
                      f"_237 = NativeRegistration::of::<{ty}>(move _238, move _239)")
    g["table"].expect(515, "_2 = [", ", move _237,", "NativeInstructionTable::new", "(move _2)")
    g["dispatch"].expect(2, "_4 =", "::downcast_ref::<T>(copy _5)")
    g["dispatch"].expect(3, "_7 =", "authority: copy _2, state_transaction: copy _3", "::map", "(move _4, move _7)")
    g["execute"].expect(0, "_3 = <T as Clone>::clone(copy _2)")
    g["execute"].expect(1, "_4 = no_retag copy (_1.0:", "_5 = no_retag copy (_1.1:",
                        "_0 = <T as smartcontracts::Execute>::execute(move _3, copy _4, copy _5)")
    g["numeric"].expect(0, "_4 = move (_1.0:", "_5 = move (_1.2:", "_6 = move (_1.1:",
                        "_0 = execute_user_numeric_asset_transfer(copy _3, copy _2, move _4, move _5, move _6)")
    f = g["user"]
    f.expect(0, "_9 = &_3; _8 =", "AssetId::definition(move _9)")
    f.expect(1, "_7 =", "::clone(copy _8)")
    f.expect(2, "_6 =", "AssetId>::new(move _7, copy _4)")
    f.expect(3, "_10 = move _5; _11 =", '::transaction_user(copy _2, const "asset transfer")')
    f.expect(4, "_0 = execute_numeric_asset_movement(copy _1, copy _3, copy _6, move _10, move _11)")
    g["auth"].expect(0, "_4 = <iroha_data_model::AccountId as Clone>::clone(copy _1)")
    g["auth"].expect(1, "_3 = NumericMovementDebitAuthorization::ExactUser(move _4);",
                     "_5 = <iroha_data_model::AccountId as Clone>::clone(copy _1)")
    g["auth"].expect(2, "_6 =", "::TransactionRequired(copy _2)", "debit: move _3, transcript_authority: move _5, transcript: move _6")
    g["movement"].order(0, 1, 2, 4)
    g["movement"].expect(0, "_7 = PreparedNumericAssetMovement::prepare(copy _1, copy _2, copy _3, copy _4, copy _5)")
    g["movement"].expect(4, "_10 = move ((_6 as Continue).0:", "::apply(copy _10, copy _1)")
    g["prepare"].expect(0, "::Ambient;", "::prepare_with_scope(copy _1, copy _2, copy _3, copy _4, copy _5, move _6)")
    f = g["scope"]
    f.order(5, 7, 9, 13)
    f.expect(5, "_17 = &_5; _18 = &(*_1); _19 = &_2;", "::authority_policy(move _17, move _18, copy _19)")
    f.expect(9, "_22 = move ((_15 as Continue).0:", "_25 = &(_5.1:", "_26 = move _4;",
             "authority_policy: copy _22,", "PreparedNumericTransferPlan::prepare(copy _1, copy _25, copy _2, copy _3, move _26, move _27)")
    f.expect(13, "_35 = move _5;", "plan: copy _33, authorization: move _35")
    f = g["authority_policy"]
    f.order(20, 4, 7, 8, 9)
    f.expect(20, "::resolve_asset_id_for_current_scope(move _7, copy _3)")
    f.expect(4, "_4 = move _10; _11 = &((*_1).0:", "discriminant((*_11))", "[0: bb7,")
    f.expect(7, "_13 = &(((*_11) as ExactUser).0:", "_16 = &_4;",
             "_15 = ensure_user_numeric_asset_source_authority(copy _2, copy _13, copy _16)")
    f.expect(8, "_14 =", "Try>::branch(move _15)")
    f.expect(9, "discriminant(_14)", "[0: bb17, 1: bb10,")
    f.expect(17, "::AuthorizedSource(copy _4, copy _30)")
    require(not f.reaches(10, 17), "source authorization error reaches AuthorizedSource")
    f = g["source"]
    f.expect(4, "_12 =", "AssetId::account(copy _3)")
    f.expect(6, "_11 = &_12; _13 = &_2;", "::eq(move _11, move _13)")
    f.expect(7, "[0: bb9, otherwise: bb8]")
    f.expect(8, "::Ok(const ())")
    f.expect(10, "CanTransferAsset { asset: move _16 }")
    f.expect(13, "CanTransferAssetWithDefinition { asset_definition: move _19 }")
    f.expect(14, "exact_asset: move _22, exact_definition: move _23", "::account_permissions_iter(move _26, copy _2)")
    f.expect(16, "::account_roles_iter(move _32, copy _2)")
    f.expect(18, "switchInt(copy _24) -> [0: bb19, otherwise: bb20]")
    f.expect(19, "switchInt(copy _29) -> [0: bb21, otherwise: bb20]")
    f.expect(20, "::Ok(const ())")

    # Pass the same transcript authority and the prepared plan into the callback.
    g["apply"].expect(0, "::apply_with_observability(copy _1, copy _2, const true)")
    g["observe"].expect(0, "::None;", "::apply_with_capture(copy _1, copy _2, copy _3, move _4)")
    f = g["capture"]
    f.order(11, 12, 54, 14)
    f.expect(11, "_20 = &((_1.1:", "NumericAssetMovementAuthorization).1: iroha_data_model::AccountId)")
    f.expect(12, "_25 = &((_1.0:", "PreparedNumericTransferPlan).12:", "_24 =", "::clone(move _25)")
    f.expect(54, "= [move _24]", "_21 =", "box_assume_init_into_vec_unsafe")
    f.expect(14, "_27 = &mut (_1.0:", "_26 =", "self: move _27,", "::apply_with_prepared_transfer_transcripts",
             "(copy _2, copy _20, copy _10, move _21, move _26)")
    g["transcript"].expect(11, "_21 = move _5; _22 = (copy _1,);", "::call_once(move _21, move _22)")
    g["quantity"].expect(3, "_22 = no_retag copy (_1.0:", "_14 =", "self: copy _22", "::apply_with_quantity_candidate",
                         "(copy _18, copy _2, move _11, move _12, move _14)")
    g["log"].expect(1, "_7 = move _5; _8 = (copy _2,);", "::call_once(move _7, move _8)")
    g["log"].expect(3, "_12 = &((*_1).1:", "_13 = move _5;", "::apply_with_quantity_transfer_candidate",
                    "(copy _2, copy _12, copy _3, copy _9, copy _4, move _13)")
    g["quantity_transfer"].expect(3, "_13 = move _6;", "::apply_with_quantity_candidate", "(copy _1, copy _7, move _13)")
    g["candidate_apply"].expect(178, "_51 = move _3; _52 = (copy _1,);", "::call_once(move _51, move _52)")
    g["delta"].expect(1, "discriminant(_3)", "[1: bb2, 0: bb7,")
    g["delta"].expect(7, "_15 = no_retag copy (_1.2:", "::apply_in_place(copy _15, copy _2)")
    g["in_place"].expect(56, "_32 = &((*_1).1:", "_33 = &((*_1).2:", "_34 = &((*_1).7:", "_35 = &((*_1).12:",
                         "_36 = copy ((*_1).3:", "::apply_prechecked_numeric_asset_transfer_delta_exact("
                         "move _31, copy _32, copy _33, copy _34, copy _35, move _36)")


def route(graph: dict[str, Function]) -> None:
    signed_route(graph)
    dispatch_route(graph)
    permission_route(graph)
    application_route(graph)


def check(parts: dict[str, str]) -> int:
    require(parts.keys() == PINS.keys(), "different set of compiler items")
    graph = {k: Function(k, text) for k, text in parts.items()}
    route(graph)
    for key, item in parts.items():
        require(hashlib.sha256(item.encode("utf-8")).hexdigest() == PINS[key][1],
                f"unreviewed MIR in {key}")
    return sum(len(f.nodes) for f in graph.values())


def compare_lean(parts: dict[str, str], path: Path) -> int:
    """Compare instruction order, moves, operands and terminators byte for byte."""
    blocks = adapter_blocks(parts)
    lines = [op for m in ADAPTERS for i in (0, 1) for op in blocks[m][i]]
    expected = ("\n".join(lines) + "\n").encode("utf-8")
    require(path.read_bytes() == expected, "Lean adapter instructions differ from Core MIR")
    return len(lines)


def initial_edges(parts: dict[str, str]) -> bytes:
    """Export normal targets in switch order, then the optional cleanup target."""
    body = parts["initial"]
    gate = Function("initial", body)
    rows = []
    for i in range(295, 313):
        require(i in gate.nodes and gate.edges[i], f"missing Initial gate edge at bb{i}")
        normal = ",".join(map(str, gate.edges[i]))
        target = re.search(r", unwind: bb(\d+)\];$", gate.nodes[i])
        unwind = target[1] if target else "-"
        require(target is not None or "unwind" not in gate.nodes[i], f"unexpected unwind at bb{i}")
        if target:
            require(f"\n    bb{unwind} (cleanup): {{" in body, f"expected cleanup at bb{unwind}")
        rows.append(f"{i} {normal} {unwind}\n")
    return "".join(rows).encode("ascii")


def scope_edges(parts: dict[str, str]) -> bytes:
    """Include cleanup branches, destructor targets and the diverging resume call."""
    body = parts["origin"]
    Function("origin", body)  # Require a contiguous, well-formed compiler item.
    blocks = list(BLOCK.finditer(body))
    require(len(blocks) == 31, "expected 31 lifecycle scope blocks")
    rows = []
    flags = {14: 28, 15: 29, 17: 30, 21: 31}
    drops = {
        13: "_19",
        16: "((_12 as Ok).0: R)",
        18: "((_12 as Err).0: std::boxed::Box<dyn std::any::Any + std::marker::Send>)",
        20: "_3",
    }
    terminals = {7: "unreachable;", 11: "return;", 12: "resume;"}
    for i, block in enumerate(blocks):
        cleanup = 12 <= i <= 21
        require(bool(block[2]) == cleanup, f"unexpected lifecycle cleanup classification at bb{i}")
        ops = block[3].strip().splitlines()
        term = ops[-1].strip()
        if i in flags:
            require(term.startswith(f"switchInt(copy _{flags[i]}) -> [0: bb"),
                    f"unexpected lifecycle drop flag at bb{i}")
        if i in drops:
            require(term.startswith(f"drop({drops[i]}) -> [return: bb")
                    and term.endswith(", unwind terminate(cleanup)];"),
                    f"unexpected lifecycle destructor at bb{i}")
        if i == 19:
            require(ops[0] == "_32 = discriminant(_12);" and term.startswith("switchInt(move _32) -> [0: bb"),
                    "unexpected catch variant in lifecycle cleanup")
        if i in terminals or term in terminals.values():
            require(terminals.get(i) == term, f"unexpected lifecycle terminal at bb{i}")
        normal = [] if term == "resume;" else successors(term)
        require(all((12 <= dst <= 21) == cleanup and dst < len(blocks) for dst in normal),
                f"invalid lifecycle successor at bb{i}")
        # rustc prints bb10's sole unwind successor without an unwind label.
        target = re.search(r" -> bb(\d+);$" if i == 10 else r", unwind: bb(\d+)\];$", term)
        require(bool(target) == (i in (3, 4, 10, 26, 27, 28, 29)), f"missing or extra unwind at bb{i}")
        require(not target or 12 <= int(target[1]) <= 21, f"bad lifecycle unwind at bb{i}")
        edges = ",".join(map(str, normal)) or "-"
        rows.append(f"{i} {edges} {target[1] if target else '-'}\n")
    return "".join(rows).encode("ascii")


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--mir", required=True, type=Path, help="full iroha_core MIR or the reviewed selection")
    ap.add_argument("--extract", type=Path, help="write or replace the checked selection")
    ap.add_argument("--lean", type=Path, help="compare the instruction lines printed by FastpqDispatchMir")
    ap.add_argument("--gate", type=Path, help="compare normal and cleanup edges of the Lean Initial gate")
    ap.add_argument("--scope", type=Path, help="compare all edges printed by FastpqDispatchScopeReplay")
    args = ap.parse_args()
    parts = read(args.mir)
    n = check(parts)
    kept = selection(parts)
    if args.lean:
        print(f"Matched {compare_lean(parts, args.lean)} Lean adapter instructions to Core MIR.")
    if args.gate:
        expected = initial_edges(parts)
        require(args.gate.read_bytes() == expected, "Lean Initial gate edges differ from Core MIR")
        print(f"Matched {len(expected.splitlines())} Lean Initial gate blocks to Core MIR.")
    if args.scope:
        expected = scope_edges(parts)
        require(args.scope.read_bytes() == expected, "Lean lifecycle scope edges differ from Core MIR")
        print(f"Matched {len(expected.splitlines())} Lean lifecycle scope blocks to Core MIR.")
    if args.extract:
        for source in (args.mir, args.lean, args.gate, args.scope):
            if source and args.extract.exists():
                require(not args.extract.samefile(source), "do not replace input")
        args.extract.write_bytes(kept)
    print(f"Checked {len(parts)} Core MIR items and {n} normal blocks for the direct transfer route.")
    print("Selection SHA-256", hashlib.sha256(kept).hexdigest())


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError) as error:
        raise SystemExit(f"Core transfer replay failed: {error}") from error
